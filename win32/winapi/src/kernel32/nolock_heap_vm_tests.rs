//! Issue 2978 (Tier 1A): `Heap*`, `Local*`, `Global*`, and `Virtual*` builtins run under
//! `#[dllexport(nolock)]` in parallel mode without touching `WINAPI_GIL`, using only their own
//! ranked subsystem locks (`kernel32::STATE` 40 -> `heap::Shell` 50 -> `MAPPINGS`/`POOL` 60 ->
//! `vprot` 62) while `THESEUS_STRICT_LOCKS=1` remains enforced on GIL-protected subsystems.

use crate::test_util::{STACK, context, in_own_process_with_env, push_call};
use runtime::{Context, Memory};
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

fn call_stdcall(
    ctx: &mut Context,
    stack: u32,
    f: fn(&mut Context) -> runtime::Cont,
    args: &[u32],
) -> u32 {
    ctx.cpu.regs.esp = stack;
    push_call(ctx, args);
    f(ctx);
    assert_eq!(ctx.cpu.regs.esp, stack);
    ctx.cpu.regs.eax
}

fn setup_guest_memory() -> Memory<'static> {
    let mut mem = Memory::leak_new(64 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(64 << 20);
        // Reserve the low 2 MiB for test stacks/scratch buffers.
        m.reserve(runtime::Mapping {
            desc: "test low".into(),
            addr: 0,
            size: 0x20_0000,
            section: false,
        });
    }
    let process_heap = crate::heap::Heap::create("process heap", 0x10_0000, 0x10_0000);
    crate::kernel32::lock().process_heap = process_heap;
    mem
}

/// Every Tier 1A Heap/Local/Global/Virtual stdcall export runs to completion while another
/// thread continuously holds `WINAPI_GIL`, with `THESEUS_STRICT_LOCKS=1` active.
#[test]
fn heap_and_virtual_builtins_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::heap_and_virtual_builtins_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_guest_memory();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let (done_tx, done_rx) = mpsc::channel();
            let worker_mem = mem.unsafe_clone();
            std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = worker_mem;
                ctx.thread_id = 2;
                ctx.cpu.regs.fs_base = 0x1000;
                let sp = STACK;

                use super::*;

                // Process heap + HeapCreate/Alloc/Size/ReAlloc/Validate/Walk/Free/Destroy
                let proc_h = call_stdcall(&mut ctx, sp, GetProcessHeap_stdcall, &[]);
                assert_ne!(proc_h, 0);

                let h = call_stdcall(&mut ctx, sp, HeapCreate_stdcall, &[0, 0x4000, 0]);
                assert_ne!(h, 0);
                let p = call_stdcall(&mut ctx, sp, HeapAlloc_stdcall, &[h, 0x08, 64]);
                assert_ne!(p, 0);
                assert_eq!(call_stdcall(&mut ctx, sp, HeapSize_stdcall, &[h, 0, p]), 64);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, HeapValidate_stdcall, &[h, 0, p]),
                    1
                );
                let p2 = call_stdcall(&mut ctx, sp, HeapReAlloc_stdcall, &[h, 0x08, p, 256]);
                assert_ne!(p2, 0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, HeapSize_stdcall, &[h, 0, p2]),
                    256
                );
                // HeapWalk first entry (lpData = 0)
                let walk_buf = 0x4000u32;
                ctx.memory[walk_buf..][..32].fill(0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, HeapWalk_stdcall, &[h, walk_buf]),
                    1
                );
                assert_eq!(call_stdcall(&mut ctx, sp, HeapFree_stdcall, &[h, 0, p2]), 1);
                assert_eq!(call_stdcall(&mut ctx, sp, HeapDestroy_stdcall, &[h]), 1);

                // LocalAlloc / LocalReAlloc / LocalSize / LocalFree (fixed & moveable)
                let la = call_stdcall(&mut ctx, sp, LocalAlloc_stdcall, &[0x40, 48]);
                assert_ne!(la, 0);
                assert_eq!(call_stdcall(&mut ctx, sp, LocalSize_stdcall, &[la]), 48);
                let la2 = call_stdcall(&mut ctx, sp, LocalReAlloc_stdcall, &[la, 96, 0x02]);
                assert_ne!(la2, 0);
                assert_eq!(call_stdcall(&mut ctx, sp, LocalFree_stdcall, &[la2]), 0);

                // GlobalAlloc / GlobalReAlloc / GlobalSize / GlobalFree (moveable)
                let ga = call_stdcall(&mut ctx, sp, GlobalAlloc_stdcall, &[0x42, 32]);
                assert_ne!(ga, 0);
                let locked_ptr = call_stdcall(&mut ctx, sp, GlobalLock_stdcall, &[ga]);
                assert_ne!(locked_ptr, 0);
                assert_eq!(call_stdcall(&mut ctx, sp, GlobalSize_stdcall, &[ga]), 32);
                assert_eq!(call_stdcall(&mut ctx, sp, GlobalUnlock_stdcall, &[ga]), 0);
                let ga2 = call_stdcall(&mut ctx, sp, GlobalReAlloc_stdcall, &[ga, 128, 0x02]);
                assert_eq!(ga2, ga);
                assert_eq!(call_stdcall(&mut ctx, sp, GlobalSize_stdcall, &[ga2]), 128);
                assert_eq!(call_stdcall(&mut ctx, sp, GlobalFree_stdcall, &[ga2]), 0);

                // VirtualAlloc / VirtualQuery / VirtualProtect / VirtualFree
                let va = call_stdcall(
                    &mut ctx,
                    sp,
                    VirtualAlloc_stdcall,
                    &[0, 0x10000, 0x3000, 0x04],
                );
                assert_ne!(va, 0);
                let mbi = 0x5000u32;
                let qn = call_stdcall(&mut ctx, sp, VirtualQuery_stdcall, &[va, mbi, 28]);
                assert_eq!(qn, 28);
                assert_eq!(ctx.memory.read::<u32>(mbi + 20), 0x04);
                let old_prot = 0x5100u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        VirtualProtect_stdcall,
                        &[va, 0x1000, 0x02, old_prot],
                    ),
                    1
                );
                assert_eq!(ctx.memory.read::<u32>(old_prot), 0x04);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, VirtualFree_stdcall, &[va, 0, 0x8000]),
                    1
                );

                // VirtualAllocEx / VirtualQueryEx / VirtualFreeEx on current process pseudo-handle
                let vae = call_stdcall(
                    &mut ctx,
                    sp,
                    VirtualAllocEx_stdcall,
                    &[0xffff_ffff, 0, 0x10000, 0x3000, 0x04],
                );
                assert_ne!(vae, 0);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        VirtualQueryEx_stdcall,
                        &[0xffff_ffff, vae, mbi, 28],
                    ),
                    28
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        VirtualFreeEx_stdcall,
                        &[0xffff_ffff, vae, 0, 0x8000],
                    ),
                    1
                );

                let _ = done_tx.send(());
            });

            done_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("Tier 1A Heap/Virtual builtins blocked on WINAPI_GIL!");
            release_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}

/// 4 worker threads concurrently allocate/resize/free on 4 separate `HeapCreate` heaps AND the
/// shared process heap (`LocalAlloc`/`GlobalAlloc`) while a 5th thread holds `WINAPI_GIL`.
#[test]
fn four_threads_separate_heaps_and_process_heap_stress() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::four_threads_separate_heaps_and_process_heap_stress"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_guest_memory();
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const THREADS: usize = 4;
            const ITERS: usize = 400;
            let start = Arc::new(Barrier::new(THREADS));
            let mut handles = Vec::new();
            for tid in 0..THREADS {
                let m = mem.unsafe_clone();
                let b = start.clone();
                handles.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = m;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = 0x1000 + (tid as u32) * 0x1000;
                    let sp = 0x1_0000 + (tid as u32) * 0x4000;
                    use super::*;

                    let h = call_stdcall(&mut ctx, sp, HeapCreate_stdcall, &[0, 0, 0]);
                    assert_ne!(h, 0);
                    b.wait();

                    let mut ring = [0u32; 8];
                    let mut sizes = [0u32; 8];
                    let tag = ((tid + 1) as u8).wrapping_mul(0x31);
                    for i in 0..ITERS {
                        let slot = i & 7;
                        let sz = 16u32 << (i % 7); // 16 .. 1024
                        if ring[slot] != 0 {
                            let old = ring[slot];
                            let old_sz = sizes[slot];
                            assert_eq!(ctx.memory.read::<u8>(old), tag);
                            assert_eq!(ctx.memory.read::<u8>(old + old_sz - 1), tag ^ 0x5a);
                            assert_eq!(
                                call_stdcall(&mut ctx, sp, HeapFree_stdcall, &[h, 0, old]),
                                1
                            );
                        }
                        let p = call_stdcall(&mut ctx, sp, HeapAlloc_stdcall, &[h, 0, sz]);
                        assert_ne!(p, 0);
                        assert_eq!(call_stdcall(&mut ctx, sp, HeapSize_stdcall, &[h, 0, p]), sz);
                        ctx.memory.write::<u8>(p, tag);
                        ctx.memory.write::<u8>(p + sz - 1, tag ^ 0x5a);
                        ring[slot] = p;
                        sizes[slot] = sz;

                        if i % 8 == 0 {
                            let g = call_stdcall(&mut ctx, sp, GlobalAlloc_stdcall, &[0x40, 32]);
                            assert_ne!(g, 0);
                            assert_eq!(call_stdcall(&mut ctx, sp, GlobalSize_stdcall, &[g]), 32);
                            assert_eq!(call_stdcall(&mut ctx, sp, GlobalFree_stdcall, &[g]), 0);
                        }
                    }
                    for &p in &ring {
                        if p != 0 {
                            assert_eq!(call_stdcall(&mut ctx, sp, HeapFree_stdcall, &[h, 0, p]), 1);
                        }
                    }
                    assert_eq!(call_stdcall(&mut ctx, sp, HeapDestroy_stdcall, &[h]), 1);
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            release_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}

/// 4 threads concurrently hammer `VirtualAlloc` / `VirtualQuery` / `VirtualProtect` /
/// `VirtualFree` while another thread holds `WINAPI_GIL`, verifying no overlap, no stale
/// protection, and clean `lock_audit` rank ordering (`MAPPINGS` 60 -> `vprot` 62).
#[test]
fn concurrent_virtual_alloc_protect_query_free_stress() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::concurrent_virtual_alloc_protect_query_free_stress"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            assert!(crate::gil::parallel());
            let mut mem = setup_guest_memory();
            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const THREADS: usize = 4;
            const ITERS: usize = 200;
            let start = Arc::new(Barrier::new(THREADS));
            let mut handles = Vec::new();
            for tid in 0..THREADS {
                let m = mem.unsafe_clone();
                let b = start.clone();
                handles.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = m;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = 0x1000 + (tid as u32) * 0x1000;
                    let sp = 0x1_0000 + (tid as u32) * 0x4000;
                    let mbi = 0x5_0000 + (tid as u32) * 0x100;
                    let old_prot = mbi + 0x40;
                    let marker = 0x1111_0000u32 + (tid as u32);
                    use super::*;

                    b.wait();
                    for i in 0..ITERS {
                        let va = call_stdcall(
                            &mut ctx,
                            sp,
                            VirtualAlloc_stdcall,
                            &[0, 0x10000, 0x3000, 0x04],
                        );
                        assert_ne!(va, 0);
                        // Freshly allocated VirtualAlloc memory must read as zero.
                        assert_eq!(ctx.memory.read::<u32>(va), 0);
                        ctx.memory.write::<u32>(va, marker ^ (i as u32));
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, VirtualQuery_stdcall, &[va, mbi, 28]),
                            28
                        );
                        assert_eq!(ctx.memory.read::<u32>(mbi + 20), 0x04);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                VirtualProtect_stdcall,
                                &[va, 0x2000, 0x02, old_prot],
                            ),
                            1
                        );
                        assert_eq!(ctx.memory.read::<u32>(old_prot), 0x04);
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, VirtualQuery_stdcall, &[va, mbi, 28]),
                            28
                        );
                        assert_eq!(ctx.memory.read::<u32>(mbi + 20), 0x02);
                        assert_eq!(ctx.memory.read::<u32>(va), marker ^ (i as u32));
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, VirtualFree_stdcall, &[va, 0, 0x8000]),
                            1
                        );
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            release_tx.send(()).unwrap();
            holder.join().unwrap();
        },
    );
}
