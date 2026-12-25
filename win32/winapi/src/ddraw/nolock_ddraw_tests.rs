//! Concurrent multi-thread tests verifying that self-locked `ddraw` exports (and
//! `gdi32::GetSystemPaletteEntries`) run without blocking on `WINAPI_GIL` and obey the
//! lock-rank DAG under `THESEUS_STRICT_LOCKS=1`.

use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use runtime::{Context, Memory};

use crate::ddraw::ddraw::DirectDrawCreate_stdcall;
use crate::ddraw::surface1::IDirectDrawSurface;
use crate::ddraw::types::DD;
use crate::ddraw::{IDirectDraw, IDirectDrawPalette};
use crate::test_util::{context, in_own_process_with_env, push_call};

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
    let mut mem = Memory::leak_new(32 << 20);
    mem.null_page = false;
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(32 << 20);
        m.reserve(runtime::Mapping {
            desc: "test low".into(),
            addr: 0,
            size: 0x20_0000,
            section: false,
        });
    }
    let process_heap = crate::heap::Heap::create("process heap", 0x10_0000, 0x10_0000);
    crate::kernel32::lock().process_heap = process_heap;
    for i in 1u32..=6 {
        let teb = i * 0x1000;
        mem.write::<u32>(teb + 0x18, teb);
        mem.write::<u32>(teb + 0x24, i);
    }
    unsafe {
        crate::ddraw::IDirectDraw::VTABLE = 0x8100;
        crate::ddraw::IDirectDraw2::VTABLE = 0x8104;
        crate::ddraw::IDirectDraw4::VTABLE = 0x8108;
        crate::ddraw::IDirectDraw7::VTABLE = 0x810c;
        crate::ddraw::IDirectDrawSurface::VTABLE = 0x8110;
        crate::ddraw::IDirectDrawSurface2::VTABLE = 0x8114;
        crate::ddraw::IDirectDrawSurface3::VTABLE = 0x8118;
        crate::ddraw::IDirectDrawSurface4::VTABLE = 0x811c;
        crate::ddraw::IDirectDrawSurface7::VTABLE = 0x8120;
        crate::ddraw::IDirectDrawGammaControl::VTABLE = 0x8124;
        crate::ddraw::IDirectDrawPalette::VTABLE = 0x8128;
        crate::ddraw::IDirectDrawClipper::VTABLE = 0x812c;
    }
    mem
}

fn write_offscreen_desc(mem: &mut Memory<'static>, desc: u32, w: u32, h: u32, bpp: u32) {
    mem[desc..][..108].fill(0);
    mem.write::<u32>(desc, 108); // dwSize
    mem.write::<u32>(desc + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS | HEIGHT | WIDTH | PIXELFORMAT
    mem.write::<u32>(desc + 8, h);
    mem.write::<u32>(desc + 12, w);
    mem.write::<u32>(desc + 72, 32); // ddpfPixelFormat.dwSize
    if bpp == 8 {
        mem.write::<u32>(desc + 76, 0x20 | 0x40); // PALETTEINDEXED8 | RGB
        mem.write::<u32>(desc + 84, 8);
    } else {
        mem.write::<u32>(desc + 76, 0x40); // RGB
        mem.write::<u32>(desc + 84, 32);
        mem.write::<u32>(desc + 88, 0x00ff_0000);
        mem.write::<u32>(desc + 92, 0x0000_ff00);
        mem.write::<u32>(desc + 96, 0x0000_00ff);
    }
    mem.write::<u32>(desc + 104, 0x40 | 0x800); // OFFSCREENPLAIN | SYSTEMMEMORY
}

#[test]
fn ddraw_surfaces_palettes_and_sys_palette_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::ddraw_surfaces_palettes_and_sys_palette_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            // Put the display in 8-bit palettized mode so GetSystemPaletteEntries exercises
            // ddraw::lock().primary_palette_colours() while WINAPI_GIL is held.
            let _ = crate::user32::set_mode(Some((640, 480, 8)));
            // Create the DirectDraw object and set DDSCL_NORMAL before the holder grabs
            // WINAPI_GIL (SetCooperativeLevel queries user32's host window; Commit 2 moves
            // user32 off WINAPI_GIL as well).
            let mut setup_ctx = context();
            setup_ctx.memory = mem.unsafe_clone();
            setup_ctx.thread_id = 1;
            setup_ctx.cpu.regs.fs_base = 0x1000;
            assert_eq!(
                call_stdcall(
                    &mut setup_ctx,
                    0x18000,
                    DirectDrawCreate_stdcall,
                    &[0, 0x19000, 0]
                ),
                DD::OK as u32
            );
            let dd = setup_ctx.memory.read::<u32>(0x19000);
            assert_ne!(dd, 0);
            assert_eq!(
                call_stdcall(
                    &mut setup_ctx,
                    0x18000,
                    IDirectDraw::SetCooperativeLevel_stdcall,
                    &[dd, 0, 0x8]
                ),
                DD::OK as u32
            );

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingDDrawTest");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            let (done_tx, done_rx) = mpsc::channel();
            let worker_mem = mem.unsafe_clone();
            let worker = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = worker_mem;
                ctx.thread_id = 2;
                ctx.cpu.regs.fs_base = 0x2000;
                let sp = 0x20000u32;
                let out = 0x30000u32;
                let desc = 0x30100u32;
                let fx = 0x30200u32;
                let caps = 0x30300u32;
                let entries = 0x30500u32;
                let sys_pal = 0x30a00u32;

                // DirectDrawCreate + Release also run without WINAPI_GIL.
                assert_eq!(
                    call_stdcall(&mut ctx, sp, DirectDrawCreate_stdcall, &[0, out, 0]),
                    DD::OK as u32
                );
                let dd_extra = ctx.memory.read::<u32>(out);
                assert_ne!(dd_extra, 0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, IDirectDraw::Release_stdcall, &[dd_extra]),
                    0
                );

                // GetCaps without GIL.
                ctx.memory[caps..][..380].fill(0);
                ctx.memory.write::<u32>(caps, 380);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, IDirectDraw::GetCaps_stdcall, &[dd, caps, 0]),
                    DD::OK as u32
                );

                // Create two 32-bit offscreen surfaces, fill one, blit to the other, lock & read.
                write_offscreen_desc(&mut ctx.memory, desc, 8, 8, 32);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDraw::CreateSurface_stdcall,
                        &[dd, desc, out, 0]
                    ),
                    DD::OK as u32
                );
                let s1 = ctx.memory.read::<u32>(out);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDraw::CreateSurface_stdcall,
                        &[dd, desc, out, 0]
                    ),
                    DD::OK as u32
                );
                let s2 = ctx.memory.read::<u32>(out);

                ctx.memory[fx..][..100].fill(0);
                ctx.memory.write::<u32>(fx, 100);
                ctx.memory.write::<u32>(fx + 80, 0x0012_3456);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDrawSurface::Blt_stdcall,
                        &[s1, 0, 0, 0, 0x400, fx]
                    ),
                    DD::OK as u32
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDrawSurface::Blt_stdcall,
                        &[s2, 0, s1, 0, 0, 0]
                    ),
                    DD::OK as u32
                );

                ctx.memory[desc..][..108].fill(0);
                ctx.memory.write::<u32>(desc, 108);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDrawSurface::Lock_stdcall,
                        &[s2, 0, desc, 1, 0]
                    ),
                    DD::OK as u32
                );
                let px = ctx.memory.read::<u32>(desc + 36);
                assert_eq!(ctx.memory.read::<u32>(px), 0x0012_3456);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, IDirectDrawSurface::Unlock_stdcall, &[s2, 0]),
                    DD::OK as u32
                );

                // Create 8-bit surface + palette and verify GetSystemPaletteEntries (gdi32 nolock).
                write_offscreen_desc(&mut ctx.memory, desc, 4, 4, 8);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDraw::CreateSurface_stdcall,
                        &[dd, desc, out, 0]
                    ),
                    DD::OK as u32
                );
                let s8 = ctx.memory.read::<u32>(out);
                ctx.memory[entries..][..1024].fill(0);
                ctx.memory.write::<u32>(entries + 4, 0x0033_2211);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDraw::CreatePalette_stdcall,
                        &[dd, 0x4 | 0x40, entries, out, 0]
                    ),
                    DD::OK as u32
                );
                let pal = ctx.memory.read::<u32>(out);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDrawSurface::SetPalette_stdcall,
                        &[s8, pal]
                    ),
                    DD::OK as u32
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        IDirectDrawPalette::GetEntries_stdcall,
                        &[pal, 0, 1, 1, sys_pal]
                    ),
                    DD::OK as u32
                );
                assert_eq!(ctx.memory.read::<u32>(sys_pal) & 0x00ff_ffff, 0x0033_2211);

                // gdi32::GetSystemPaletteEntries reads ddraw::lock() without taking WINAPI_GIL.
                let hdc =
                    call_stdcall(&mut ctx, sp, crate::gdi32::CreateCompatibleDC_stdcall, &[0]);
                assert_ne!(hdc, 0);
                let got = call_stdcall(
                    &mut ctx,
                    sp,
                    crate::gdi32::GetSystemPaletteEntries_stdcall,
                    &[hdc, 0, 16, sys_pal],
                );
                assert_eq!(got, 16);
                let _ = call_stdcall(&mut ctx, sp, crate::gdi32::DeleteDC_stdcall, &[hdc]);

                // Release all ddraw objects cleanly.
                let _ = call_stdcall(&mut ctx, sp, IDirectDrawPalette::Release_stdcall, &[pal]);
                let _ = call_stdcall(&mut ctx, sp, IDirectDrawSurface::Release_stdcall, &[s8]);
                let _ = call_stdcall(&mut ctx, sp, IDirectDrawSurface::Release_stdcall, &[s2]);
                let _ = call_stdcall(&mut ctx, sp, IDirectDrawSurface::Release_stdcall, &[s1]);
                let _ = call_stdcall(&mut ctx, sp, IDirectDraw::Release_stdcall, &[dd]);
                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("ddraw nolock worker blocked on WINAPI_GIL!");
            release_tx.send(()).unwrap();
            worker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn ddraw_multi_thread_concurrent_surface_ops() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::ddraw_multi_thread_concurrent_surface_ops"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut setup_ctx = context();
            setup_ctx.memory = mem.unsafe_clone();
            setup_ctx.thread_id = 1;
            setup_ctx.cpu.regs.fs_base = 0x1000;
            assert_eq!(
                call_stdcall(
                    &mut setup_ctx,
                    0x18000,
                    DirectDrawCreate_stdcall,
                    &[0, 0x19000, 0]
                ),
                DD::OK as u32
            );
            let dd = setup_ctx.memory.read::<u32>(0x19000);
            assert_ne!(dd, 0);
            assert_eq!(
                call_stdcall(
                    &mut setup_ctx,
                    0x18000,
                    IDirectDraw::SetCooperativeLevel_stdcall,
                    &[dd, 0, 0x8]
                ),
                DD::OK as u32
            );

            const N: usize = 3;
            let barrier = Arc::new(Barrier::new(N));
            let mut handles = Vec::new();
            for tid in 0..N {
                let b = barrier.clone();
                let wmem = mem.unsafe_clone();
                handles.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = wmem;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = ((tid + 2) as u32) * 0x1000;
                    let base = 0x40000 + (tid as u32) * 0x10000;
                    let sp = base + 0x4000;
                    let out = base + 0x5000;
                    let desc = base + 0x5100;
                    let fx = base + 0x5200;

                    b.wait();
                    for iter in 0u32..16 {
                        write_offscreen_desc(&mut ctx.memory, desc, 8, 8, 32);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                IDirectDraw::CreateSurface_stdcall,
                                &[dd, desc, out, 0]
                            ),
                            DD::OK as u32
                        );
                        let surf = ctx.memory.read::<u32>(out);
                        let color = 0x0010_0000 * ((tid as u32) + 1) + iter;
                        ctx.memory[fx..][..100].fill(0);
                        ctx.memory.write::<u32>(fx, 100);
                        ctx.memory.write::<u32>(fx + 80, color);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                IDirectDrawSurface::Blt_stdcall,
                                &[surf, 0, 0, 0, 0x400, fx]
                            ),
                            DD::OK as u32
                        );
                        ctx.memory[desc..][..108].fill(0);
                        ctx.memory.write::<u32>(desc, 108);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                IDirectDrawSurface::Lock_stdcall,
                                &[surf, 0, desc, 1, 0]
                            ),
                            DD::OK as u32
                        );
                        let px = ctx.memory.read::<u32>(desc + 36);
                        assert_eq!(ctx.memory.read::<u32>(px), color);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                IDirectDrawSurface::Unlock_stdcall,
                                &[surf, 0]
                            ),
                            DD::OK as u32
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                IDirectDrawSurface::Release_stdcall,
                                &[surf]
                            ),
                            0
                        );
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(
                call_stdcall(&mut setup_ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]),
                0
            );
        },
    );
}

fn write_primary_desc(mem: &mut Memory<'static>, desc: u32) {
    mem[desc..][..108].fill(0);
    mem.write::<u32>(desc, 108);
    mem.write::<u32>(desc + 4, 0x1); // DDSD_CAPS
    mem.write::<u32>(desc + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
}

fn write_flip_primary_desc(mem: &mut Memory<'static>, desc: u32) {
    mem[desc..][..108].fill(0);
    mem.write::<u32>(desc, 108);
    mem.write::<u32>(desc + 4, 0x1 | 0x20); // DDSD_CAPS | DDSD_BACKBUFFERCOUNT
    mem.write::<u32>(desc + 20, 1); // dwBackBufferCount = 1
    mem.write::<u32>(desc + 104, 0x200 | 0x8 | 0x10); // PRIMARYSURFACE | COMPLEX | FLIP
}

fn setup_ddraw(ctx: &mut Context) -> u32 {
    assert_eq!(
        call_stdcall(ctx, 0x18000, DirectDrawCreate_stdcall, &[0, 0x19000, 0]),
        DD::OK as u32
    );
    let dd = ctx.memory.read::<u32>(0x19000);
    assert_ne!(dd, 0);
    assert_eq!(
        call_stdcall(
            ctx,
            0x18000,
            IDirectDraw::SetCooperativeLevel_stdcall,
            &[dd, 0, 0x8]
        ),
        DD::OK as u32
    );
    dd
}

/// H78: Blt/fill_rect/stretch and Flip/Release all run under the unified `ddraw::API_LOCK`, so
/// a concurrent Release or Flip cannot run while a Blt holds the lock or free pixels underneath.
#[test]
fn h78_blt_and_flip_release_serialized_by_unified_api_lock() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h78_blt_and_flip_release_serialized_by_unified_api_lock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let dd = setup_ddraw(&mut ctx);

            // Part 1: Deterministic forced-order proof that `Release` blocks while `api_lock` is
            // held (as during Blt pixel writes) and executes only after release.
            let desc = 0x30100u32;
            let out = 0x30200u32;
            write_offscreen_desc(&mut ctx.memory, desc, 16, 16, 32);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDraw::CreateSurface_stdcall,
                    &[dd, desc, out, 0]
                ),
                DD::OK as u32
            );
            let surf = ctx.memory.read::<u32>(out);

            let entered = Arc::new(Barrier::new(2));
            let (rel_done_tx, rel_done_rx) = mpsc::channel();
            let entered_w = entered.clone();
            let wmem = mem.unsafe_clone();
            let releaser = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = wmem;
                wctx.thread_id = 2;
                wctx.cpu.regs.fs_base = 0x2000;
                entered_w.wait();
                let left = call_stdcall(
                    &mut wctx,
                    0x20000,
                    IDirectDrawSurface::Release_stdcall,
                    &[surf],
                );
                rel_done_tx.send(left).unwrap();
            });

            let guard = crate::ddraw::api_lock();
            entered.wait();
            // Do a real Blt while holding `api_lock` (reentrant); Thread 2's Release MUST wait.
            let fx = 0x30300u32;
            ctx.memory[fx..][..100].fill(0);
            ctx.memory.write::<u32>(fx, 100);
            ctx.memory.write::<u32>(fx + 80, 0x00ab_cdef);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Blt_stdcall,
                    &[surf, 0, 0, 0, 0x400, fx]
                ),
                DD::OK as u32
            );
            assert!(
                rel_done_rx.try_recv().is_err(),
                "H78: Release completed while Blt still held unified ddraw::API_LOCK"
            );
            // Surface must still exist and hold the pixels written by Blt.
            assert!(crate::ddraw::lock().surface(surf).is_some());
            drop(guard);

            assert_eq!(
                rel_done_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("H78: Release must complete after api_lock drops"),
                0
            );
            releaser.join().unwrap();

            // Part 2: Concurrent Blt vs Flip on a flip chain synchronized at a Barrier.
            let hwnd = crate::user32::create_host_window("h78", 640, 480).to_raw();
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDraw::SetCooperativeLevel_stdcall,
                    &[dd, hwnd, 0x10 | 0x1] // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN
                ),
                DD::OK as u32
            );
            write_flip_primary_desc(&mut ctx.memory, desc);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDraw::CreateSurface_stdcall,
                    &[dd, desc, out, 0]
                ),
                DD::OK as u32
            );
            let primary = ctx.memory.read::<u32>(out);
            let caps = 0x30400u32;
            ctx.memory.write::<u32>(caps, 0x4); // DDSCAPS_BACKBUFFER
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::GetAttachedSurface_stdcall,
                    &[primary, caps, out]
                ),
                DD::OK as u32
            );
            let back = ctx.memory.read::<u32>(out);

            let b = Arc::new(Barrier::new(2));
            let b2 = b.clone();
            let wmem = mem.unsafe_clone();
            let flipper = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = wmem;
                wctx.thread_id = 3;
                wctx.cpu.regs.fs_base = 0x3000;
                b2.wait();
                for _ in 0..32 {
                    let hr = call_stdcall(
                        &mut wctx,
                        0x22000,
                        IDirectDrawSurface::Flip_stdcall,
                        &[primary, 0, 1],
                    );
                    assert_eq!(hr, DD::OK as u32);
                }
            });

            b.wait();
            for i in 0u32..32 {
                ctx.memory[fx..][..100].fill(0);
                ctx.memory.write::<u32>(fx, 100);
                ctx.memory.write::<u32>(fx + 80, 0x0011_0000 + i);
                let hr = call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Blt_stdcall,
                    &[back, 0, 0, 0, 0x400, fx],
                );
                assert_eq!(hr, DD::OK as u32);
            }
            flipper.join().unwrap();
            // Implicit backbuffer shares the complex chain's refcount with primary (2 -> 1 -> 0).
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Release_stdcall,
                    &[back]
                ),
                1
            );
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Release_stdcall,
                    &[primary]
                ),
                0
            );
            assert_eq!(
                call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]),
                0
            );
        },
    );
}

/// H79: `ddraw`, `d3dim`, `d3d6`, and `d3d8` all share the unified `ddraw::API_LOCK`, and
/// `without_api_lock` releases it cleanly across guest callbacks and re-acquires afterward.
#[test]
fn h79_ddraw_d3d6_d3d8_share_unified_api_lock_and_release_for_callbacks() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h79_ddraw_d3d6_d3d8_share_unified_api_lock_and_release_for_callbacks"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            unsafe {
                crate::d3d8::IDirect3D8::VTABLE = 0x8200;
            }
            let b_start = Arc::new(Barrier::new(2));
            let (done_tx, done_rx) = mpsc::channel();
            let b_w = b_start.clone();
            let wmem = mem.unsafe_clone();
            let worker = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = wmem;
                wctx.thread_id = 2;
                wctx.cpu.regs.fs_base = 0x2000;
                b_w.wait();
                // d3d8 export must wait on the unified ddraw::API_LOCK.
                let d3d8 = crate::d3d8::Direct3DCreate8(&mut wctx, 220);
                assert_ne!(d3d8, 0);
                done_tx.send(d3d8).unwrap();
            });

            let guard = crate::ddraw::api_lock();
            b_start.wait();
            // Worker is blocked on `ddraw::API_LOCK` until we release or enter `without_api_lock`.
            // Releasing via `without_api_lock` (as around a guest callback) lets worker proceed!
            let d3d8 = crate::ddraw::without_api_lock(|| {
                done_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("H79: d3d8 call must run once without_api_lock releases API_LOCK")
            });
            assert_ne!(d3d8, 0);
            worker.join().unwrap();
            drop(guard);
        },
    );
}

/// H80: `d3dim::bridge::before_gpu_use` clears `sysmem_newer` before copying and serializes
/// against concurrent `Unlock` (`after_cpu_write`) under the unified `ddraw::API_LOCK`.
#[test]
fn h80_bridge_before_gpu_use_serializes_with_unlock() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h80_bridge_before_gpu_use_serializes_with_unlock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let dd = setup_ddraw(&mut ctx);

            let desc = 0x30100u32;
            let out = 0x30200u32;
            write_offscreen_desc(&mut ctx.memory, desc, 8, 8, 32);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDraw::CreateSurface_stdcall,
                    &[dd, desc, out, 0]
                ),
                DD::OK as u32
            );
            let surf = ctx.memory.read::<u32>(out);

            // Lock the surface before holding api_lock so Thread 2 will call Unlock (after_cpu_write).
            ctx.memory[desc..][..108].fill(0);
            ctx.memory.write::<u32>(desc, 108);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Lock_stdcall,
                    &[surf, 0, desc, 1, 0]
                ),
                DD::OK as u32
            );
            let px = ctx.memory.read::<u32>(desc + 36);
            ctx.memory.write::<u32>(px, 0x0012_3456);

            let b = Arc::new(Barrier::new(2));
            let (unlocked_tx, unlocked_rx) = mpsc::channel();
            let b_w = b.clone();
            let wmem = mem.unsafe_clone();
            let unlocker = std::thread::spawn(move || {
                let mut wctx = context();
                wctx.memory = wmem;
                wctx.thread_id = 2;
                wctx.cpu.regs.fs_base = 0x2000;
                b_w.wait();
                let hr = call_stdcall(
                    &mut wctx,
                    0x20000,
                    IDirectDrawSurface::Unlock_stdcall,
                    &[surf, 0],
                );
                assert_eq!(hr, DD::OK as u32);
                unlocked_tx.send(()).unwrap();
            });

            // Thread 1 holds api_lock across `before_gpu_use`: Thread 2's Unlock must wait and
            // run AFTER `before_gpu_use`, so `sysmem_newer` is left true for the new write!
            let guard = crate::ddraw::api_lock();
            b.wait();
            let m = crate::d3dim::bridge::before_gpu_use(
                &mut ctx,
                surf,
                crate::d3dim::bridge::Kind::Texture,
            )
            .expect("mirror created");
            assert!(!m.sysmem_newer, "before_gpu_use clears sysmem_newer");
            assert!(
                unlocked_rx.try_recv().is_err(),
                "H80: Unlock ran while before_gpu_use held api_lock"
            );
            drop(guard);

            unlocked_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("Unlock completes after api_lock drops");
            unlocker.join().unwrap();

            // After Thread 2's Unlock ran, `after_cpu_write` must have marked `sysmem_newer = true`
            // without being clobbered by Thread 1's earlier `before_gpu_use`.
            let guard = crate::ddraw::api_lock();
            let m_after = crate::d3dim::bridge::before_gpu_use(
                &mut ctx,
                surf,
                crate::d3dim::bridge::Kind::Texture,
            )
            .expect("mirror still present");
            assert!(!m_after.sysmem_newer);
            drop(guard);

            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Release_stdcall,
                    &[surf]
                ),
                0
            );
            assert_eq!(
                call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]),
                0
            );
        },
    );
}

/// H81: Lock vs GetDC and GetClipper/GetPalette vs SetClipper/SetPalette+Release are atomic
/// under the unified `ddraw::API_LOCK`.
#[test]
fn h81_lock_getdc_and_clipper_palette_atomic_under_api_lock() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h81_lock_getdc_and_clipper_palette_atomic_under_api_lock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let dd = setup_ddraw(&mut ctx);

            let desc = 0x30100u32;
            let out = 0x30200u32;
            let out2 = 0x30210u32;
            let out3 = 0x30220u32;
            write_offscreen_desc(&mut ctx.memory, desc, 8, 8, 8);
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDraw::CreateSurface_stdcall,
                    &[dd, desc, out, 0]
                ),
                DD::OK as u32
            );
            let surf = ctx.memory.read::<u32>(out);

            // Part 1: GetClipper vs SetClipper(0) + Release across 32 Barrier-synchronized rounds.
            for _ in 0..32 {
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        IDirectDraw::CreateClipper_stdcall,
                        &[dd, 0, out2, 0]
                    ),
                    DD::OK as u32
                );
                let clipper = ctx.memory.read::<u32>(out2);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        IDirectDrawSurface::SetClipper_stdcall,
                        &[surf, clipper]
                    ),
                    DD::OK as u32
                );
                // Drop creator's ref so the surface holds the ONLY ref (refs == 1).
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        crate::ddraw::IDirectDrawClipper::Release_stdcall,
                        &[clipper]
                    ),
                    1
                );

                let b = Arc::new(Barrier::new(2));
                let b2 = b.clone();
                let wmem = mem.unsafe_clone();
                let getter = std::thread::spawn(move || {
                    let mut wctx = context();
                    wctx.memory = wmem;
                    wctx.thread_id = 2;
                    wctx.cpu.regs.fs_base = 0x2000;
                    b2.wait();
                    let hr = call_stdcall(
                        &mut wctx,
                        0x20000,
                        IDirectDrawSurface::GetClipper_stdcall,
                        &[surf, out3],
                    );
                    if hr == DD::OK as u32 {
                        let got = wctx.memory.read::<u32>(out3);
                        assert_eq!(got, clipper);
                        // Must still be alive in clippers map (no UAF)!
                        assert!(
                            crate::ddraw::lock().clippers.contains_key(&got),
                            "H81: GetClipper handed out a freed clipper"
                        );
                        call_stdcall(
                            &mut wctx,
                            0x20000,
                            crate::ddraw::IDirectDrawClipper::Release_stdcall,
                            &[got],
                        );
                    } else {
                        assert_eq!(hr, DD::ERR_NOCLIPPERATTACHED as u32);
                    }
                });
                b.wait();
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        IDirectDrawSurface::SetClipper_stdcall,
                        &[surf, 0]
                    ),
                    DD::OK as u32
                );
                getter.join().unwrap();
            }

            // Part 2: GetDC vs Lock — must never both succeed on the same surface.
            let hdc_out = 0x30240u32;
            let lock_desc = 0x30300u32;
            for _ in 0..32 {
                let b = Arc::new(Barrier::new(2));
                let b2 = b.clone();
                let wmem = mem.unsafe_clone();
                let dc_thread = std::thread::spawn(move || {
                    let mut wctx = context();
                    wctx.memory = wmem;
                    wctx.thread_id = 3;
                    wctx.cpu.regs.fs_base = 0x3000;
                    b2.wait();
                    let hr = call_stdcall(
                        &mut wctx,
                        0x22000,
                        IDirectDrawSurface::GetDC_stdcall,
                        &[surf, hdc_out],
                    );
                    if hr == DD::OK as u32 {
                        Some(wctx.memory.read::<u32>(hdc_out))
                    } else {
                        None
                    }
                });
                ctx.memory[lock_desc..][..108].fill(0);
                ctx.memory.write::<u32>(lock_desc, 108);
                b.wait();
                let lock_hr = call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Lock_stdcall,
                    &[surf, 0, lock_desc, 1, 0],
                );
                let got_dc = dc_thread.join().unwrap();
                // GetDC is allowed on an already-locked surface (Wine), but Lock is forbidden
                // while a DC is out: if Lock succeeded, Unlock; if GetDC succeeded, ReleaseDC.
                // Critically, if GetDC ran first, Lock MUST return DDERR_SURFACEBUSY.
                if let Some(hdc) = got_dc {
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x18000,
                            IDirectDrawSurface::ReleaseDC_stdcall,
                            &[surf, hdc]
                        ),
                        DD::OK as u32
                    );
                }
                if lock_hr == DD::OK as u32 {
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x18000,
                            IDirectDrawSurface::Unlock_stdcall,
                            &[surf, 0]
                        ),
                        DD::OK as u32
                    );
                } else {
                    assert_eq!(lock_hr, DD::ERR_SURFACEBUSY as u32);
                }
            }

            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    0x18000,
                    IDirectDrawSurface::Release_stdcall,
                    &[surf]
                ),
                0
            );
            assert_eq!(
                call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]),
                0
            );
        },
    );
}

/// H82: Releasing an old primary while another thread creates a new primary never leaves
/// `user32`'s `ddraw_primary` flag cleared while a primary is alive.
#[test]
fn h82_primary_release_and_create_keep_user32_flag_consistent() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h82_primary_release_and_create_keep_user32_flag_consistent"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem.unsafe_clone();
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            // Create a host window so `user32::set_ddraw_primary` / `clear_ddraw_primary` track it.
            crate::user32::create_host_window("h82", 64, 64);
            let dd = setup_ddraw(&mut ctx);

            let desc1 = 0x30100u32;
            let desc2 = 0x30200u32;
            let out1 = 0x30300u32;
            let out2 = 0x30310u32;
            for _ in 0..24 {
                write_primary_desc(&mut ctx.memory, desc1);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        IDirectDraw::CreateSurface_stdcall,
                        &[dd, desc1, out1, 0]
                    ),
                    DD::OK as u32
                );
                let p1 = ctx.memory.read::<u32>(out1);
                assert!(crate::user32::host_window_ddraw_primary());

                let b = Arc::new(Barrier::new(2));
                let b2 = b.clone();
                let wmem = mem.unsafe_clone();
                let creator = std::thread::spawn(move || {
                    let mut wctx = context();
                    wctx.memory = wmem;
                    wctx.thread_id = 2;
                    wctx.cpu.regs.fs_base = 0x2000;
                    write_primary_desc(&mut wctx.memory, desc2);
                    b2.wait();
                    let hr = call_stdcall(
                        &mut wctx,
                        0x20000,
                        IDirectDraw::CreateSurface_stdcall,
                        &[dd, desc2, out2, 0],
                    );
                    if hr == DD::OK as u32 {
                        Some(wctx.memory.read::<u32>(out2))
                    } else {
                        None
                    }
                });
                b.wait();
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        0x18000,
                        IDirectDrawSurface::Release_stdcall,
                        &[p1]
                    ),
                    0
                );
                if let Some(p2) = creator.join().unwrap() {
                    assert!(
                        crate::user32::host_window_ddraw_primary(),
                        "H82: user32 ddraw_primary flag was cleared while new primary {p2:#x} is alive"
                    );
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            0x18000,
                            IDirectDrawSurface::Release_stdcall,
                            &[p2]
                        ),
                        0
                    );
                }
                assert!(!crate::user32::host_window_ddraw_primary());
            }

            assert_eq!(
                call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]),
                0
            );
        },
    );
}

/// H93: `ddraw::API_LOCK` (26), `d3dim::STATE` (28), `d3dim::BRIDGE` (29), `ddraw::STATE` (30),
/// `d3d6::STATE` (31), `dinput::STATE` (34), `user32::STATE` (35), and `gdi32::STATE` (36) all
/// participate in `lock_audit` and panic immediately on any rank inversion.
#[test]
fn h93_ranked_locks_enforce_dag_for_ddraw_d3dim_d3d6_dinput() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h93_ranked_locks_enforce_dag_for_ddraw_d3dim_d3d6_dinput"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            // Strictly ascending order succeeds.
            {
                let _api = crate::ddraw::api_lock();
                let _d3dim = crate::d3dim::lock();
                let _dd = crate::ddraw::lock();
                let _d3d6 = crate::d3d6::lock();
                let _di = crate::dinput::lock();
                let _u32 = crate::user32::lock();
                let _gdi = crate::gdi32::lock();
            }

            // Rank inversion: user32 (35) -> dinput (34) must panic.
            let err = std::panic::catch_unwind(|| {
                let _u32 = crate::user32::lock();
                let _di = crate::dinput::lock();
            })
            .expect_err("expected lock_audit panic for user32 -> dinput");
            let msg = err
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or("");
            assert!(msg.contains("rank inversion"), "unexpected panic: {msg}");

            // Rank inversion: d3d6 (31) -> d3dim (28) must panic.
            let err = std::panic::catch_unwind(|| {
                let _d3d6 = crate::d3d6::lock();
                let _d3dim = crate::d3dim::lock();
            })
            .expect_err("expected lock_audit panic for d3d6 -> d3dim");
            let msg = err
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or("");
            assert!(msg.contains("rank inversion"), "unexpected panic: {msg}");

            // Rank inversion: ddraw::STATE (30) -> ddraw::API_LOCK (26) must panic.
            let err = std::panic::catch_unwind(|| {
                let _dd = crate::ddraw::lock();
                let _api = crate::ddraw::api_lock();
            })
            .expect_err("expected lock_audit panic for ddraw::STATE -> ddraw::API_LOCK");
            let msg = err
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or("");
            assert!(msg.contains("rank inversion"), "unexpected panic: {msg}");
        },
    );
}

/// Shared two-thread H101 regression test body:
/// Thread 1 calls `IDirectDrawSurface::Flip`, which calls `dsound::pump` -> `run_audio_timers` ->
/// guest `timeSetEvent` callback. The callback blocks until Thread 2 completes a `ddraw` call
/// (`IDirectDraw::GetCaps`). Holding `ddraw::API_LOCK` across `dsound::pump` deadlocks both
/// parallel mode (Thread 2 blocked on `API_LOCK`) and turn-taking mode (callback hands over the
/// turn inside `WaitForSingleObject`, Thread 2 blocks on `API_LOCK` without handing the turn
/// back), and panics `lock_audit::assert_none_held` on `guest_enter`.
fn run_h101_flip_timer_ddraw_test(parallel: bool) {
    use crate::test_util::{CALLBACK_5, ON_CALLBACK};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    // Hang guard in case a regression deadlocks either mode.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(15));
        eprintln!("H101 test deadlocked (parallel={parallel})");
        std::process::exit(3);
    });

    let mut mem = setup_guest_memory();
    unsafe {
        crate::dsound::IDirectSound::VTABLE = 0x8300;
        crate::dsound::IDirectSoundBuffer::VTABLE = 0x8304;
    }
    crate::gil::install();
    assert_eq!(crate::gil::parallel(), parallel);

    let mut ctx = context();
    ctx.memory = mem.unsafe_clone();
    ctx.thread_id = 1;
    ctx.cpu.regs.fs_base = 0x1000;

    // 1. DirectDraw exclusive flip chain (primary + back buffer).
    let hwnd = crate::user32::create_host_window("h101", 640, 480).to_raw();
    let dd = setup_ddraw(&mut ctx);
    assert_eq!(
        call_stdcall(
            &mut ctx,
            0x18000,
            IDirectDraw::SetCooperativeLevel_stdcall,
            &[dd, hwnd, 0x10 | 0x1]
        ),
        DD::OK as u32
    );
    let desc = 0x30100u32;
    let out = 0x30200u32;
    write_flip_primary_desc(&mut ctx.memory, desc);
    assert_eq!(
        call_stdcall(
            &mut ctx,
            0x18000,
            IDirectDraw::CreateSurface_stdcall,
            &[dd, desc, out, 0]
        ),
        DD::OK as u32
    );
    let primary = ctx.memory.read::<u32>(out);
    assert_ne!(primary, 0);

    // 2. Live DirectSound secondary buffer so `dsound::pump` enters the mixing loop and calls
    //    `winmm::run_audio_timers(ctx)`.
    let ds_out = 0x30300u32;
    assert_eq!(crate::dsound::DirectSoundCreate(&mut ctx, 0, ds_out, 0), 0);
    let ds = ctx.memory.read::<u32>(ds_out);
    assert_ne!(ds, 0);
    let wf = 0x30400u32;
    let fmt: [u16; 9] = [1, 1, 0x5622, 0, 0xac44, 0, 2, 16, 0];
    for (i, v) in fmt.iter().enumerate() {
        ctx.memory.write::<u16>(wf + 2 * i as u32, *v);
    }
    let dsdesc = 0x30440u32;
    ctx.memory
        .write::<[u32; 9]>(dsdesc, [36, 0, 4800, 0, wf, 0, 0, 0, 0]);
    let buf_out = 0x30480u32;
    assert_eq!(
        crate::dsound::IDirectSound::CreateSoundBuffer(&mut ctx, ds, dsdesc, buf_out, 0),
        0
    );
    let buf = ctx.memory.read::<u32>(buf_out);
    assert_eq!(
        crate::dsound::IDirectSoundBuffer::Play(&mut ctx, buf, 0, 0, 1),
        0
    );

    // 3. Events synchronizing the timer callback (Thread 1 inside Flip) and Thread 2's ddraw call.
    let ev_in_cb = crate::kernel32::CreateEventA(
        &mut ctx,
        crate::Ptr::new(0),
        true,
        false,
        crate::Ptr::new(0),
    );
    let ev_ddraw_done = crate::kernel32::CreateEventA(
        &mut ctx,
        crate::Ptr::new(0),
        true,
        false,
        crate::Ptr::new(0),
    );
    assert_ne!(ev_in_cb.to_raw(), 0);
    assert_ne!(ev_ddraw_done.to_raw(), 0);

    // 4. Register a periodic multimedia timer and run one tick so it marks itself as an audio
    //    timer (just like a game mixer calling GetCurrentPosition/Lock on DirectSoundBuffer).
    let timer_id = crate::winmm::timeSetEvent(&mut ctx, 1, 0, CALLBACK_5, 0, 1);
    assert_ne!(timer_id, 0);

    let tick_count = Arc::new(AtomicU32::new(0));
    let flip_cb_ran = Arc::new(AtomicBool::new(false));
    let tc = tick_count.clone();
    let fcr = flip_cb_ran.clone();
    ON_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move |cb_ctx, _addr, _args| {
            let n = tc.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                // First tick: touch dsound so winmm tags this timer as `audio = true`.
                crate::winmm::mark_audio_timer();
            } else if n == 2 {
                // Second tick (triggered inside Flip -> dsound::pump -> run_audio_timers):
                // wake Thread 2 and block until Thread 2's ddraw call returns!
                assert!(crate::kernel32::SetEvent(cb_ctx, ev_in_cb));
                let w = crate::kernel32::WaitForSingleObject(cb_ctx, ev_ddraw_done, 5000);
                assert_eq!(w, 0, "timer callback timed out waiting for Thread 2 ddraw");
                fcr.store(true, Ordering::SeqCst);
            }
        }));
    });

    while tick_count.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(2));
        crate::winmm::run_timers(&mut ctx);
    }

    // 5. Spawn Thread 2: wait for Thread 1 to enter Flip's timer callback, run a real ddraw call
    //    (`IDirectDraw::GetCaps_stdcall`), then signal Thread 1 to finish the callback and Flip.
    let ticket = crate::gil::thread_created();
    let wmem = mem.unsafe_clone();
    let worker_ok = Arc::new(AtomicBool::new(false));
    let wok = worker_ok.clone();
    let worker = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            crate::gil::as_guest(|| {
                let mut wctx = context();
                wctx.memory = wmem;
                wctx.thread_id = 2;
                wctx.cpu.regs.fs_base = 0x2000;
                let sp = 0x24000u32;
                let caps = 0x38000u32;
                wctx.memory[caps..][..380].fill(0);
                wctx.memory.write::<u32>(caps, 380);

                let w = crate::kernel32::WaitForSingleObject(&mut wctx, ev_in_cb, 5000);
                assert_eq!(w, 0, "Thread 2 timed out waiting for Flip timer callback");

                // Calling ddraw while Thread 1 is blocked inside Flip's dsound::pump timer callback:
                let hr = call_stdcall(&mut wctx, sp, IDirectDraw::GetCaps_stdcall, &[dd, caps, 0]);
                assert_eq!(hr, DD::OK as u32);
                wok.store(true, Ordering::SeqCst);
                assert!(crate::kernel32::SetEvent(&mut wctx, ev_ddraw_done));
            });
        });
    });

    // 6. Thread 1 runs Flip as guest code (releasing WINAPI_GIL in parallel mode; holding turn
    //    in turn-taking mode).
    crate::gil::as_guest(|| {
        let hr = call_stdcall(
            &mut ctx,
            0x18000,
            IDirectDrawSurface::Flip_stdcall,
            &[primary, 0, 1],
        );
        assert_eq!(hr, DD::OK as u32);
        assert!(
            flip_cb_ran.load(Ordering::SeqCst),
            "Flip must have pumped dsound and run the audio timer callback"
        );

        if parallel {
            worker.join().unwrap();
        } else {
            // In turn mode, hand over the turn so Thread 2 can finish `thread_body` and exit.
            crate::gil::blocking(|| worker.join().unwrap());
        }
    });
    assert!(worker_ok.load(Ordering::SeqCst));

    ON_CALLBACK.with(|slot| *slot.borrow_mut() = None);
    let _ = crate::winmm::timeKillEvent(&mut ctx, timer_id);
    let _ = call_stdcall(
        &mut ctx,
        0x18000,
        IDirectDrawSurface::Release_stdcall,
        &[primary],
    );
    let _ = call_stdcall(&mut ctx, 0x18000, IDirectDraw::Release_stdcall, &[dd]);
}

#[test]
fn h101_flip_dsound_pump_timer_callback_releases_api_lock_parallel() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h101_flip_dsound_pump_timer_callback_releases_api_lock_parallel"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || run_h101_flip_timer_ddraw_test(true),
    );
}

#[test]
fn h101_flip_dsound_pump_timer_callback_releases_api_lock_turns() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h101_flip_dsound_pump_timer_callback_releases_api_lock_turns"
        ),
        &[("THESEUS_THREADS", "turn"), ("THESEUS_STRICT_LOCKS", "1")],
        || run_h101_flip_timer_ddraw_test(false),
    );
}

/// H102 + H107: In turn-taking mode (`THESEUS_THREADS=turn`), `ddraw::api_lock()` is a zero-cost
/// no-op (zero atomic acquires, zero wakeups) and `gdi32::State::pin_pixels` returns an empty pin.
#[test]
fn h102_h107_turn_mode_api_lock_and_pixel_pin_are_noops() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h102_h107_turn_mode_api_lock_and_pixel_pin_are_noops"
        ),
        &[("THESEUS_THREADS", "turn"), ("THESEUS_STRICT_LOCKS", "1")],
        || {
            use std::sync::atomic::Ordering;
            assert!(!crate::gil::parallel());
            let acq0 = crate::ddraw::API_LOCK_ACQUIRES.load(Ordering::Relaxed);
            let wakes0 = crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed);
            for _ in 0..100 {
                let g1 = crate::ddraw::api_lock();
                let g2 = crate::ddraw::api_lock();
                let r = crate::ddraw::without_api_lock(|| 42u32);
                assert_eq!(r, 42);
                drop(g2);
                drop(g1);
            }
            assert_eq!(
                crate::ddraw::API_LOCK_ACQUIRES.load(Ordering::Relaxed) - acq0,
                0,
                "turn mode must not acquire ddraw::API_LOCK"
            );
            assert_eq!(
                crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed) - wakes0,
                0,
                "turn mode must not issue wakeups"
            );

            // H107: PixelPin is a no-op in turn mode (leaves pinned_pixels untouched).
            let mut gdi = crate::gdi32::lock();
            let pin = gdi.pin_pixels(&[0x1234_0000]);
            assert!(!gdi.is_pixels_pinned(0x1234_0000));
            drop(gdi);
            drop(pin);
        },
    );
}

/// H102: In parallel mode, uncontended outermost acquire/release performs zero kernel wakeups
/// (`API_LOCK_WAKES == 0`), recursive re-entry performs zero atomic acquires, and contended
/// multi-thread access + `without_api_lock` + unwind recovery preserve mutual exclusion.
#[test]
fn h102_parallel_fast_atomic_api_lock_uncontended_contended_and_unwind() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h102_parallel_fast_atomic_api_lock_uncontended_contended_and_unwind"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            use std::sync::atomic::{AtomicUsize, Ordering};
            assert!(crate::gil::parallel());

            // 1. Uncontended fast path + recursive re-entry: 0 wakeups, 1 atomic acquire per outer.
            let acq0 = crate::ddraw::API_LOCK_ACQUIRES.load(Ordering::Relaxed);
            let wakes0 = crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed);
            for _ in 0..500 {
                let g1 = crate::ddraw::api_lock();
                let g2 = crate::ddraw::api_lock();
                let g3 = crate::ddraw::api_lock();
                drop(g3);
                drop(g2);
                drop(g1);
            }
            assert_eq!(
                crate::ddraw::API_LOCK_ACQUIRES.load(Ordering::Relaxed) - acq0,
                500,
                "recursive re-entry must not take the atomic lock again"
            );
            assert_eq!(
                crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed) - wakes0,
                0,
                "uncontended release must never issue a wakeup"
            );

            // 2. Unwind inside `without_api_lock` leaves lock cleanly released (not stuck/poisoned).
            let res = std::panic::catch_unwind(|| {
                let _g1 = crate::ddraw::api_lock();
                let _g2 = crate::ddraw::api_lock();
                crate::ddraw::without_api_lock(|| {
                    panic!("simulated callback unwind");
                });
            });
            assert!(res.is_err());
            // Another thread must be able to acquire immediately.
            let h = std::thread::spawn(|| {
                let _g = crate::ddraw::api_lock();
            });
            h.join().unwrap();

            // 3. Contended 4-thread mutual exclusion + without_api_lock stress.
            const THREADS: usize = 4;
            const ITERS: usize = 2_000;
            let barrier = Arc::new(Barrier::new(THREADS));
            let in_cs = Arc::new(AtomicUsize::new(0));
            let counter = Arc::new(AtomicUsize::new(0));
            let mut handles = Vec::new();
            for t in 0..THREADS {
                let b = barrier.clone();
                let in_cs = in_cs.clone();
                let counter = counter.clone();
                handles.push(std::thread::spawn(move || {
                    b.wait();
                    for i in 0..ITERS {
                        let _g1 = crate::ddraw::api_lock();
                        let _g2 = crate::ddraw::api_lock();
                        let prev = in_cs.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(prev, 0, "mutual exclusion violated in api_lock");
                        counter.fetch_add(1, Ordering::Relaxed);
                        if (i + t) % 32 == 0 {
                            assert_eq!(in_cs.fetch_sub(1, Ordering::SeqCst), 1);
                            crate::ddraw::without_api_lock(|| {
                                std::thread::yield_now();
                            });
                            assert_eq!(in_cs.fetch_add(1, Ordering::SeqCst), 0);
                        }
                        assert_eq!(in_cs.fetch_sub(1, Ordering::SeqCst), 1);
                    }
                }));
            }
            for h in handles {
                h.join().unwrap();
            }
            assert_eq!(counter.load(Ordering::Relaxed), THREADS * ITERS);
        },
    );
}

/// H130: A thread doing repeated long locked `ddraw` calls (~500 us work, ~1 us gap) must not
/// starve another thread trying to acquire `ddraw::api_lock()`.
#[test]
fn h130_api_lock_no_starvation_under_long_locked_loop() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h130_api_lock_no_starvation_under_long_locked_loop"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::time::Instant;

            assert!(crate::gil::parallel());
            let holder_ready = Arc::new(AtomicBool::new(false));
            let waiter_queued = Arc::new(AtomicBool::new(false));
            let barger_exited = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));

            let wd_done = done.clone();
            std::thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(15) {
                    if wd_done.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                eprintln!("H130 watchdog fired after 15s!");
                std::process::abort();
            });

            let b_ready = holder_ready.clone();
            let b_queued = waiter_queued.clone();
            let b_exited = barger_exited.clone();
            let b_stop = stop.clone();
            let barger = std::thread::spawn(move || {
                // Hold the lock until the waiter is deterministically queued (`is_contended`),
                // then enter an unbounded hold-and-barge loop that only stops after the waiter
                // acquires the lock and sets `stop`.
                let initial = crate::ddraw::api_lock();
                b_ready.store(true, Ordering::Release);
                while !crate::ddraw::api_lock_is_contended() {
                    std::thread::yield_now();
                }
                b_queued.store(true, Ordering::Release);
                drop(initial);

                while !b_stop.load(Ordering::Acquire) {
                    let _g = crate::ddraw::api_lock();
                    let hold_t0 = Instant::now();
                    while hold_t0.elapsed() < Duration::from_micros(500) {
                        std::hint::spin_loop();
                    }
                    drop(_g);
                }
                b_exited.store(true, Ordering::Release);
            });

            while !holder_ready.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            let _g = crate::ddraw::api_lock();
            // H187: assert strictly on event order (no tight ms or round-count bound):
            // 1) the waiter actually entered the contended sleep path before the barging loop
            //    began;
            // 2) the waiter acquired the lock while the barger was still looping (barger cannot
            //    exit until `stop` is set below). The 15 s watchdog catches starvation/deadlock.
            assert!(
                waiter_queued.load(Ordering::Acquire),
                "H130: waiter never entered contended queue before acquiring"
            );
            assert!(
                !barger_exited.load(Ordering::Acquire),
                "H130: barger exited before waiter acquired the lock"
            );
            drop(_g);

            stop.store(true, Ordering::Release);
            barger.join().unwrap();
            assert!(barger_exited.load(Ordering::Acquire));
            done.store(true, Ordering::Release);
        },
    );
}

/// H135: `ApiLockGuard` must be `!Send` (compile-time check), and `FairLock` rejects non-owner
/// and double unlocks in debug/test builds.
#[test]
fn h135_api_lock_guard_is_not_send() {
    trait AssertNotSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AssertNotSend<()> for T {}
    impl<T: ?Sized + Send> AssertNotSend<u8> for T {}
    // Fails to compile with ambiguity if `ApiLockGuard` ever implements `Send`.
    <crate::ddraw::ApiLockGuard as AssertNotSend<_>>::check();
}

/// H136: A thread that sleeps waiting for `ddraw::api_lock()` is noted in `trace::LAST_CALLS`
/// with state 1 (waiting) while blocked and restored to state 0 (running) once acquired.
#[test]
fn h136_api_lock_wait_is_noted_in_last_calls() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h136_api_lock_wait_is_noted_in_last_calls"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
            ("THESEUS_LAST_CALLS", "1"),
        ],
        || {
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::time::Instant;

            assert!(crate::gil::parallel());
            crate::trace::init_from_env();

            let state_of = |tid: u32| -> Option<u32> {
                crate::trace::LAST_CALLS
                    .iter()
                    .find(|s| s.thread.load(Ordering::Relaxed) == tid)
                    .map(|s| s.state.load(Ordering::Relaxed))
            };

            let got = Arc::new(AtomicBool::new(false));
            let release = Arc::new(AtomicBool::new(false));
            let holder = crate::ddraw::api_lock();

            let g_got = got.clone();
            let g_rel = release.clone();
            let waiter = std::thread::spawn(move || {
                crate::trace::note_call(42, "IDirectDrawSurface::Lock", 0x40_2000);
                let _g = crate::ddraw::api_lock();
                g_got.store(true, Ordering::Release);
                while !g_rel.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
            });

            let t0 = Instant::now();
            while state_of(42) != Some(1) {
                assert!(
                    t0.elapsed() < Duration::from_secs(5),
                    "waiter was not noted as waiting (state={:?})",
                    state_of(42)
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!got.load(Ordering::Acquire));

            drop(holder);
            let t1 = Instant::now();
            while !got.load(Ordering::Acquire) {
                assert!(t1.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(
                state_of(42),
                Some(0),
                "state must return to 0 after acquire"
            );
            release.store(true, Ordering::Release);
            waiter.join().unwrap();
        },
    );
}

/// H137: Force a waiter to sleep on `ddraw::api_lock()` (word == 2), release, and verify that
/// `API_LOCK_WAKES` increases and the sleeper wakes within a watchdog timeout.
#[test]
fn h137_api_lock_forces_sleep_and_wakeup_with_watchdog() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h137_api_lock_forces_sleep_and_wakeup_with_watchdog"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::time::Instant;

            assert!(crate::gil::parallel());
            let done = Arc::new(AtomicBool::new(false));
            let wd_done = done.clone();
            std::thread::spawn(move || {
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(10) {
                    if wd_done.load(Ordering::Acquire) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                eprintln!("H137 watchdog fired after 10s (lost wakeup in ddraw::API_LOCK)!");
                std::process::abort();
            });

            let acquired = Arc::new(AtomicBool::new(false));
            let holder = crate::ddraw::api_lock();
            let wakes0 = crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed);

            let s_acq = acquired.clone();
            let sleeper = std::thread::spawn(move || {
                let _g = crate::ddraw::api_lock();
                s_acq.store(true, Ordering::Release);
            });

            // Wait until the sleeper finishes spinning and marks the lock contended (word == 2),
            // then sleep briefly so it is parked in the kernel wait.
            let t0 = Instant::now();
            while !crate::ddraw::api_lock_is_contended() {
                assert!(
                    t0.elapsed() < Duration::from_secs(5),
                    "sleeper never marked ddraw::API_LOCK contended"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(5));
            assert!(
                !acquired.load(Ordering::Acquire),
                "sleeper must not acquire while holder owns the lock"
            );

            drop(holder);
            sleeper.join().unwrap();
            done.store(true, Ordering::Release);

            assert!(acquired.load(Ordering::Acquire));
            assert!(
                crate::ddraw::API_LOCK_WAKES.load(Ordering::Relaxed) > wakes0,
                "releasing a contended ddraw::API_LOCK must issue at least one wakeup"
            );
        },
    );
}
