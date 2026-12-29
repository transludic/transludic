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
    crate::install_leaf_hooks();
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
                    call_stdcall(&mut ctx, sp, crate::winmm::timeBeginPeriod_stdcall, &[1]),
                    0
                );
                let _t = call_stdcall(&mut ctx, sp, crate::winmm::timeGetTime_stdcall, &[]);
                let tc = 0x3000u32;
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::timeGetDevCaps_stdcall, &[tc, 8]),
                    0
                );
                assert_eq!(ctx.memory.read::<u32>(tc), 1);
                let tid = call_stdcall(
                    &mut ctx,
                    sp,
                    crate::winmm::timeSetEvent_stdcall,
                    &[50, 1, 0, 0, 0],
                );
                assert_ne!(tid, 0);
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::timeKillEvent_stdcall, &[tid]),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::timeEndPeriod_stdcall, &[1]),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::waveOutGetNumDevs_stdcall, &[]),
                    1
                );
                let caps = 0x3100u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::winmm::waveOutGetDevCapsA_stdcall,
                        &[0, caps, 52]
                    ),
                    0
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::joyGetNumDevs_stdcall, &[]),
                    16
                );
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::auxGetNumDevs_stdcall, &[]),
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
                let hmmio =
                    call_stdcall(&mut ctx, sp, crate::winmm::mmioOpenA_stdcall, &[0, mi, 0]);
                assert_ne!(hmmio, 0);
                let dst = 0x4200u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::winmm::mmioRead_stdcall,
                        &[hmmio, dst, 4]
                    ),
                    4
                );
                assert_eq!(&ctx.memory[dst..][..4], b"RIFF");
                assert_eq!(
                    call_stdcall(&mut ctx, sp, crate::winmm::mmioClose_stdcall, &[hmmio, 0]),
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
                        let _ = call_stdcall(&mut ctx, sp, crate::winmm::timeGetTime_stdcall, &[]);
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

fn register_dsound8_exports() {
    let mut addr = 0x5100_0000u32;
    for exports in [
        crate::dsound8::IDirectSound8::EXPORTS,
        crate::dsound8::IDirectSoundBuffer8::EXPORTS,
        crate::dsound8::IDirectSound3DBuffer::EXPORTS,
        crate::dsound8::IDirectSound3DListener::EXPORTS,
        crate::dsound8::IDirectSoundNotify::EXPORTS,
        crate::dsound8::IClassFactory::EXPORTS,
    ] {
        for &name in exports {
            crate::kernel32::register_export(crate::dsound8::DLL, name, addr);
            addr = addr.wrapping_add(4);
        }
    }
    for &name in crate::dsound_propset::IKsPropertySet::EXPORTS {
        crate::kernel32::register_export(crate::dsound_propset::DLL, name, addr);
        addr = addr.wrapping_add(4);
    }
    for exports in [
        crate::dsdmo::IMediaObject::EXPORTS,
        crate::dsdmo::IMediaObjectInPlace::EXPORTS,
        crate::dsdmo::IDirectSoundFX::EXPORTS,
        crate::dsdmo::IDirectSoundFXI3DL2Reverb::EXPORTS,
    ] {
        for &name in exports {
            crate::kernel32::register_export(crate::dsdmo::DLL, name, addr);
            addr = addr.wrapping_add(4);
        }
    }
}

fn write_guid_le(mem: &mut Memory<'_>, addr: u32, g: u128) {
    let d1 = (g >> 96) as u32;
    let d2 = (g >> 80) as u16;
    let d3 = (g >> 64) as u16;
    let d4 = (g as u64).to_be_bytes();
    mem.write::<u32>(addr, d1);
    mem.write::<u16>(addr + 4, d2);
    mem.write::<u16>(addr + 6, d3);
    for (i, b) in d4.into_iter().enumerate() {
        mem.write::<u8>(addr + 8 + i as u32, b);
    }
}

#[test]
fn h66_concurrent_primary_buffer_returns_same_object() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h66_concurrent_primary_buffer_returns_same_object"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let ds = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                let sp = 0x20000u32;
                let ppds = 0x30000u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::DirectSoundCreate_stdcall,
                        &[0, ppds, 0]
                    ),
                    0
                );
                ctx.memory.read::<u32>(ppds)
            };
            assert_ne!(ds, 0);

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
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;
                    let desc = base;
                    ctx.memory[desc..][..36].fill(0);
                    ctx.memory.write::<u32>(desc, 36);
                    // DSBCAPS_PRIMARYBUFFER (0x1)
                    ctx.memory.write::<u32>(desc + 4, 1);
                    let ppbuf = base + 0x40;
                    b.wait();
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            sp,
                            crate::dsound::IDirectSound::CreateSoundBuffer_stdcall,
                            &[ds, desc, ppbuf, 0]
                        ),
                        0
                    );
                    ctx.memory.read::<u32>(ppbuf)
                }));
            }
            let results: Vec<u32> = joins.into_iter().map(|j| j.join().unwrap()).collect();
            assert_ne!(results[0], 0);
            for &r in &results[1..] {
                assert_eq!(
                    r, results[0],
                    "concurrent primary CreateSoundBuffer must hand out the same object"
                );
            }
        },
    );
}

#[test]
fn h67_concurrent_secondary_interfaces_return_same_objects() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h67_concurrent_secondary_interfaces_return_same_objects"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            register_dsound8_exports();

            let (ds, primary, secondary) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                let sp = 0x20000u32;
                let ppds = 0x30000u32;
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

                let pdesc = 0x30100u32;
                ctx.memory[pdesc..][..36].fill(0);
                ctx.memory.write::<u32>(pdesc, 36);
                ctx.memory.write::<u32>(pdesc + 4, 0x11); // PRIMARYBUFFER | CTRL3D
                let ppp = 0x30140u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSound::CreateSoundBuffer_stdcall,
                        &[ds, pdesc, ppp, 0]
                    ),
                    0
                );
                let primary = ctx.memory.read::<u32>(ppp);

                let wfx = 0x30200u32;
                ctx.memory.write::<u16>(wfx, 1);
                ctx.memory.write::<u16>(wfx + 2, 1);
                ctx.memory.write::<u32>(wfx + 4, 22050);
                ctx.memory.write::<u32>(wfx + 8, 44100);
                ctx.memory.write::<u16>(wfx + 12, 2);
                ctx.memory.write::<u16>(wfx + 14, 16);
                ctx.memory.write::<u16>(wfx + 16, 0);
                let sdesc = 0x30240u32;
                ctx.memory[sdesc..][..36].fill(0);
                ctx.memory.write::<u32>(sdesc, 36);
                ctx.memory.write::<u32>(sdesc + 4, 0x0000_0110); // CTRL3D | CTRLPOSITIONNOTIFY
                ctx.memory.write::<u32>(sdesc + 8, 1024);
                ctx.memory.write::<u32>(sdesc + 16, wfx);
                let pps = 0x30280u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound::IDirectSound::CreateSoundBuffer_stdcall,
                        &[ds, sdesc, pps, 0]
                    ),
                    0
                );
                let secondary = ctx.memory.read::<u32>(pps);
                (ds, primary, secondary)
            };

            // IID_IUnknown, CLSID_DirectSound8, IID_IClassFactory
            const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
            const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
            const IID_ICLASSFACTORY: u128 = 0x00000001_0000_0000_c000_000000000046;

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
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;
                    let iid_unk = base;
                    let clsid_ds8 = base + 0x10;
                    let iid_cf = base + 0x20;
                    let out_unk = base + 0x30;
                    let out_cf = base + 0x34;
                    write_guid_le(&mut ctx.memory, iid_unk, IID_IUNKNOWN);
                    write_guid_le(&mut ctx.memory, clsid_ds8, CLSID_DIRECTSOUND8);
                    write_guid_le(&mut ctx.memory, iid_cf, IID_ICLASSFACTORY);

                    b.wait();
                    let b3d = crate::dsound8::IDirectSound3DBuffer::of_buffer(&mut ctx, secondary);
                    b.wait();
                    let notify = crate::dsound8::IDirectSoundNotify::of_buffer(&mut ctx, secondary);
                    b.wait();
                    let listener = crate::dsound8::IDirectSound3DListener::new(&mut ctx, primary);
                    b.wait();
                    let propset = crate::dsound_propset::for_buffer(&mut ctx, secondary).unwrap();
                    b.wait();
                    assert_eq!(
                        call_stdcall(
                            &mut ctx,
                            sp,
                            crate::dsound::IDirectSound::QueryInterface_stdcall,
                            &[ds, iid_unk, out_unk]
                        ),
                        0
                    );
                    let unk = ctx.memory.read::<u32>(out_unk);
                    b.wait();
                    assert_eq!(
                        crate::dsound8::get_class_object(&mut ctx, clsid_ds8, iid_cf, out_cf),
                        0
                    );
                    let cf = ctx.memory.read::<u32>(out_cf);
                    (b3d, notify, listener, propset, unk, cf)
                }));
            }
            let got: Vec<_> = joins.into_iter().map(|j| j.join().unwrap()).collect();
            let first = got[0];
            assert!(
                first.0 != 0
                    && first.1 != 0
                    && first.2 != 0
                    && first.3 != 0
                    && first.4 != 0
                    && first.5 != 0
            );
            for &row in &got[1..] {
                assert_eq!(
                    row, first,
                    "concurrent secondary interface creators must observe identical COM objects"
                );
            }
        },
    );
}

#[test]
fn h71_get_object_in_path_vs_release_fx_forced_order() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h71_get_object_in_path_vs_release_fx_forced_order"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            register_dsound8_exports();

            let gargle = &crate::dsdmo::CLASSES[0];
            let buf = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                let sp = 0x20000u32;
                let ds8 = crate::dsound8::create(&mut ctx);
                let wfx = 0x30200u32;
                ctx.memory.write::<u16>(wfx, 1);
                ctx.memory.write::<u16>(wfx + 2, 1);
                ctx.memory.write::<u32>(wfx + 4, 22050);
                ctx.memory.write::<u32>(wfx + 8, 44100);
                ctx.memory.write::<u16>(wfx + 12, 2);
                ctx.memory.write::<u16>(wfx + 14, 16);
                ctx.memory.write::<u16>(wfx + 16, 0);
                let sdesc = 0x30240u32;
                ctx.memory[sdesc..][..36].fill(0);
                ctx.memory.write::<u32>(sdesc, 36);
                // DSBCAPS_CTRLFX (0x200)
                ctx.memory.write::<u32>(sdesc + 4, 0x200);
                ctx.memory.write::<u32>(sdesc + 8, 4096);
                ctx.memory.write::<u32>(sdesc + 16, wfx);
                let pps = 0x30280u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound8::IDirectSound8::CreateSoundBuffer_stdcall,
                        &[ds8, sdesc, pps, 0]
                    ),
                    0
                );
                let buf = ctx.memory.read::<u32>(pps);

                // DSEFFECTDESC { dwSize=32, dwFlags=0, guidDSFXClass, dwReserved1=0, dwReserved2=0 }
                let fx_desc = 0x30300u32;
                ctx.memory[fx_desc..][..32].fill(0);
                ctx.memory.write::<u32>(fx_desc, 32);
                for (i, &b) in gargle.clsid.iter().enumerate() {
                    ctx.memory.write::<u8>(fx_desc + 8 + i as u32, b);
                }
                let codes = 0x30340u32;
                assert_eq!(
                    call_stdcall(
                        &mut ctx,
                        sp,
                        crate::dsound8::IDirectSoundBuffer8::SetFX_stdcall,
                        &[buf, 1, fx_desc, codes]
                    ),
                    0
                );
                buf
            };

            let gate = Arc::new((std::sync::Mutex::new(0u8), std::sync::Condvar::new()));
            let gate_hook = gate.clone();
            let pinned_obj = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let pinned_obj_hook = pinned_obj.clone();
            *crate::dsound8::TEST_IN_GET_OBJECT_IN_PATH.lock().unwrap() =
                Some(Box::new(move |_b, obj| {
                    pinned_obj_hook.store(obj, std::sync::atomic::Ordering::Release);
                    let (lk, cv) = &*gate_hook;
                    let mut st = lk.lock().unwrap();
                    *st = 1;
                    cv.notify_all();
                    while *st < 2 {
                        st = cv.wait(st).unwrap();
                    }
                }));

            // IID_IDirectSoundFXGargle {d616f352-d622-11ce-aac5-0020af0b99a3}
            const IID_DSFX_GARGLE: u128 = 0xd616f352_d622_11ce_aac5_0020af0b99a3;
            let clsid_addr = 0x80000u32;
            let iid_addr = 0x80020u32;
            let out_addr = 0x80040u32;
            for (i, &b) in gargle.clsid.iter().enumerate() {
                mem.write::<u8>(clsid_addr + i as u32, b);
            }
            write_guid_le(&mut mem, iid_addr, IID_DSFX_GARGLE);

            let mem1 = mem.unsafe_clone();
            let t1 = std::thread::spawn(move || {
                let mut ctx = context();
                ctx.memory = mem1;
                ctx.thread_id = 2;
                let sp = 0x40000u32;
                call_stdcall(
                    &mut ctx,
                    sp,
                    crate::dsound8::IDirectSoundBuffer8::GetObjectInPath_stdcall,
                    &[buf, clsid_addr, 0, iid_addr, out_addr],
                )
            });

            // Wait until Thread 1 has pinned the FX filter inside GetObjectInPath.
            {
                let (lk, cv) = &*gate;
                let mut st = lk.lock().unwrap();
                while *st < 1 {
                    st = cv.wait(st).unwrap();
                }
            }

            // Thread 2 races release_fx (as SetFX(0) / buffer destroy does) while GetObjectInPath
            // is paused before QueryInterface: release must be deferred, keeping the DMO alive!
            let mut ctx2 = context();
            ctx2.memory = mem.unsafe_clone();
            ctx2.thread_id = 3;
            crate::dsound8::release_fx(&mut ctx2, buf);

            let obj = pinned_obj.load(std::sync::atomic::Ordering::Acquire);
            assert_ne!(obj, 0);
            // Release Thread 1 to finish QueryInterface and unpin.
            {
                let (lk, cv) = &*gate;
                let mut st = lk.lock().unwrap();
                *st = 2;
                cv.notify_all();
            }

            let hr = t1.join().unwrap();
            *crate::dsound8::TEST_IN_GET_OBJECT_IN_PATH.lock().unwrap() = None;
            assert_eq!(
                hr, 0,
                "GetObjectInPath must succeed even when release_fx raced after pin"
            );
            let fx_iface = mem.read::<u32>(out_addr);
            assert_ne!(fx_iface, 0);
            // Only the caller's reference remains (the buffer's reference was released on unpin).
            let left = crate::dsdmo::IDirectSoundFX::Release(&mut ctx2, fx_iface);
            assert_eq!(
                left, 0,
                "buffer's deferred FX ref must have been released on unpin"
            );
        },
    );
}
