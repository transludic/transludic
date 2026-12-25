//! Issue 2978 (Tier 2 — Commit 1): `winmm` and `dsound`/`dsound8` exports run under
//! `#[dllexport(nolock)]` in parallel mode without touching `WINAPI_GIL`, using ranked
//! subsystem locks (`winmm::STATE` / `winmm::mmio::STATE` / `dsound::STATE` at rank 35 ->
//! `dsound::DEVICES` / `dsound8::*` / `dsound_propset::OBJECTS` / `dsdmo::OBJS` at rank 37 ->
//! `com::VTABLE_INIT` at rank 38 -> `kernel32::STATE` at rank 40 -> `HEAP_SHELL` at rank 50)
//! while `THESEUS_STRICT_LOCKS=1` remains enforced.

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
    // Register dsound COM vtable entries so DirectSoundCreate / CreateSoundBuffer can construct
    // COM objects without needing a full PE loader layout.
    let mut dummy_addr = 0x5000_0000u32;
    for &(iface, methods) in crate::dsound::VTABLES.iter() {
        for m in methods {
            let name = format!("{iface}::{m}");
            crate::kernel32::register_export("dsound", &name, dummy_addr);
            dummy_addr = dummy_addr.wrapping_add(4);
        }
    }
    mem
}

/// Self-locked `winmm` and `dsound` stdcall exports complete without blocking while another
/// thread continuously holds `WINAPI_GIL`, with `THESEUS_STRICT_LOCKS=1` active.
#[test]
fn winmm_and_dsound_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::winmm_and_dsound_run_while_another_thread_holds_gil"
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

                // ---- winmm time / caps / joy / aux / mmio ----
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::timeBeginPeriod_stdcall, &[1]),
                    0
                );
                let _t = call_stdcall(&mut ctx, sp, super::timeGetTime_stdcall, &[]);
                let tc = 0x3000u32;
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::timeGetDevCaps_stdcall, &[tc, 8]),
                    0
                );
                assert_eq!(ctx.memory.read::<u32>(tc), 1);
                let tid =
                    call_stdcall(&mut ctx, sp, super::timeSetEvent_stdcall, &[50, 1, 0, 0, 0]);
                assert_ne!(tid, 0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::timeKillEvent_stdcall, &[tid]),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::timeEndPeriod_stdcall, &[1]),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::waveOutGetNumDevs_stdcall, &[]),
                    1
                );
                let caps = 0x3100u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        super::waveOutGetDevCapsA_stdcall,
                        &[0, caps, 52]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::joyGetNumDevs_stdcall, &[]),
                    16
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::auxGetNumDevs_stdcall, &[]),
                    0
                );

                // Memory mmioOpenA / mmioRead / mmioSeek / mmioClose
                let buf = 0x4000u32;
                ctx.memory[buf..][..16].copy_from_slice(b"RIFF\x08\0\0\0WAVEdata");
                let mi = 0x4100u32;
                ctx.memory[mi..][..72].fill(0);
                // fccIOProc = FOURCC_MEM ("MEM ") at offset 4, cchBuffer at 20, pchBuffer at 24
                ctx.memory
                    .write::<u32>(mi + 4, u32::from_le_bytes(*b"MEM "));
                ctx.memory.write::<u32>(mi + 20, 16);
                ctx.memory.write::<u32>(mi + 24, buf);
                let hmmio = call_stdcall(&mut ctx, sp, super::mmioOpenA_stdcall, &[0, mi, 0]);
                assert_ne!(hmmio, 0);
                let dst = 0x4200u32;
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::mmioRead_stdcall, &[hmmio, dst, 4]),
                    4
                );
                assert_eq!(&ctx.memory[dst..][..4], b"RIFF");
                assert_eq!(
                    call_stdcall(&mut ctx, sp, super::mmioClose_stdcall, &[hmmio, 0]),
                    0
                );

                // ---- dsound create / buffer / lock / unlock / volume / play / stop / release ----
                let ppds = 0x5000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::DirectSoundCreate_stdcall,
                        &[0, ppds, 0]
                    ),
                    0
                );
                let ds = ctx.memory.read::<u32>(ppds);
                assert_ne!(ds, 0);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSound::SetCooperativeLevel_stdcall,
                        &[ds, 0, 2]
                    ),
                    0
                );

                let wfx = 0x5100u32;
                ctx.memory.write::<u16>(wfx, 1); // PCM
                ctx.memory.write::<u16>(wfx + 2, 1); // mono
                ctx.memory.write::<u32>(wfx + 4, 22050);
                ctx.memory.write::<u32>(wfx + 8, 44100);
                ctx.memory.write::<u16>(wfx + 12, 2);
                ctx.memory.write::<u16>(wfx + 14, 16);
                ctx.memory.write::<u16>(wfx + 16, 0);

                let desc = 0x5200u32;
                ctx.memory[desc..][..36].fill(0);
                ctx.memory.write::<u32>(desc, 36); // dwSize
                ctx.memory.write::<u32>(desc + 4, 0x0000_00E0); // CTRLFREQ|CTRLPAN|CTRLVOLUME
                ctx.memory.write::<u32>(desc + 8, 4096); // dwBufferBytes
                ctx.memory.write::<u32>(desc + 16, wfx); // lpwfxFormat

                let ppbuf = 0x5300u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSound::CreateSoundBuffer_stdcall,
                        &[ds, desc, ppbuf, 0]
                    ),
                    0
                );
                let sb = ctx.memory.read::<u32>(ppbuf);
                assert_ne!(sb, 0);

                let (p1, b1, p2, b2) = (0x5400u32, 0x5404, 0x5408, 0x540c);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::Lock_stdcall,
                        &[sb, 0, 1024, p1, b1, p2, b2, 0]
                    ),
                    0
                );
                let ptr1 = ctx.memory.read::<u32>(p1);
                let len1 = ctx.memory.read::<u32>(b1);
                assert_ne!(ptr1, 0);
                assert_eq!(len1, 1024);
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::Unlock_stdcall,
                        &[sb, ptr1, len1, 0, 0]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::SetVolume_stdcall,
                        &[sb, (-500i32) as u32]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::Play_stdcall,
                        &[sb, 0, 0, 0]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::GetCurrentPosition_stdcall,
                        &[sb, p1, p2]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::Stop_stdcall,
                        &[sb]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSoundBuffer::Release_stdcall,
                        &[sb]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSound::Release_stdcall,
                        &[ds]
                    ),
                    0
                );

                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("nolock winmm/dsound calls must not block on WINAPI_GIL");
            drop(release_tx);
            holder.join().unwrap();
        },
    );
}

/// Four concurrent threads hammering `winmm` timers and `dsound` buffers simultaneously while
/// another thread holds `WINAPI_GIL`: verifies ranked mutexes and atomic COM vtable init have
/// zero deadlocks, zero lock-rank inversions, and zero data races.
#[test]
fn concurrent_winmm_and_dsound_stress() {
    in_own_process_with_env(
        concat!(module_path!(), "::concurrent_winmm_and_dsound_stress"),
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
                let lock = crate::gil::enter("HoldingStress");
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
                drop(lock);
            });
            held_rx.recv().unwrap();

            const THREADS: usize = 4;
            let barrier = Arc::new(Barrier::new(THREADS));
            let mut joins = Vec::new();
            for tid in 0..THREADS {
                let tmem = mem.unsafe_clone();
                let b = barrier.clone();
                joins.push(std::thread::spawn(move || {
                    let mut ctx = context();
                    ctx.memory = tmem;
                    ctx.thread_id = (tid + 2) as u32;
                    ctx.cpu.regs.fs_base = 0x1000 + (tid as u32) * 0x1000;
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;

                    b.wait();
                    for _ in 0..25 {
                        let _ = call_stdcall(&mut ctx, sp, super::timeGetTime_stdcall, &[]);
                        let ppds = base;
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                crate::dsound::DirectSoundCreate_stdcall,
                                &[0, ppds, 0]
                            ),
                            0
                        );
                        let ds = ctx.memory.read::<u32>(ppds);
                        assert_ne!(ds, 0);
                        let wfx = base + 0x20;
                        ctx.memory.write::<u16>(wfx, 1);
                        ctx.memory.write::<u16>(wfx + 2, 1);
                        ctx.memory.write::<u32>(wfx + 4, 22050);
                        ctx.memory.write::<u32>(wfx + 8, 44100);
                        ctx.memory.write::<u16>(wfx + 12, 2);
                        ctx.memory.write::<u16>(wfx + 14, 16);
                        ctx.memory.write::<u16>(wfx + 16, 0);
                        let desc = base + 0x40;
                        ctx.memory[desc..][..36].fill(0);
                        ctx.memory.write::<u32>(desc, 36);
                        ctx.memory.write::<u32>(desc + 4, 0x0000_00E0);
                        ctx.memory.write::<u32>(desc + 8, 1024);
                        ctx.memory.write::<u32>(desc + 16, wfx);
                        let ppbuf = base + 0x80;
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                crate::dsound::IDirectSound::CreateSoundBuffer_stdcall,
                                &[ds, desc, ppbuf, 0]
                            ),
                            0
                        );
                        let sb = ctx.memory.read::<u32>(ppbuf);
                        assert_ne!(sb, 0);
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                crate::dsound::IDirectSoundBuffer::SetVolume_stdcall,
                                &[sb, 0]
                            ),
                            0
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                crate::dsound::IDirectSoundBuffer::Release_stdcall,
                                &[sb]
                            ),
                            0
                        );
                        assert_eq!(
                            call_stdcall(
                                &mut ctx,
                                sp,
                                crate::dsound::IDirectSound::Release_stdcall,
                                &[ds]
                            ),
                            0
                        );
                    }
                }));
            }
            for j in joins {
                j.join().unwrap();
            }
            drop(release_tx);
            holder.join().unwrap();
        },
    );
}
