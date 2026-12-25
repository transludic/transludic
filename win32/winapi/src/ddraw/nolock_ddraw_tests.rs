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
