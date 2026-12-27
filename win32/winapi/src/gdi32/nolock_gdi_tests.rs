//! Concurrent multi-thread tests verifying that self-locked `gdi32` exports run without
//! blocking on `WINAPI_GIL` and obey the lock-rank DAG under `THESEUS_STRICT_LOCKS=1`.

use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;

use runtime::{Context, Memory};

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
    // TEB self-pointers for threads 1..=6 at 0x1000..0x6000.
    for i in 1u32..=6 {
        let teb = i * 0x1000;
        mem.write::<u32>(teb + 0x18, teb);
        mem.write::<u32>(teb + 0x24, i);
    }
    mem
}

fn write_bmi32(mem: &mut Memory<'static>, addr: u32, width: i32, height: i32) {
    // BITMAPINFOHEADER (40 bytes), top-down when height < 0
    mem[addr..][..40].fill(0);
    mem.write::<u32>(addr, 40);
    mem.write::<i32>(addr + 4, width);
    mem.write::<i32>(addr + 8, height);
    mem.write::<u16>(addr + 12, 1); // biPlanes
    mem.write::<u16>(addr + 14, 32); // biBitCount
    mem.write::<u32>(addr + 16, 0); // BI_RGB
}

#[test]
fn gdi32_memory_dc_and_drawing_run_while_another_thread_holds_gil() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::gdi32_memory_dc_and_drawing_run_while_another_thread_holds_gil"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingGdiTest");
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

                let src_dc = call_stdcall(&mut ctx, sp, super::CreateCompatibleDC_stdcall, &[0]);
                assert_ne!(src_dc, 0);
                let dst_dc = call_stdcall(&mut ctx, sp, super::CreateCompatibleDC_stdcall, &[0]);
                assert_ne!(dst_dc, 0);

                let bmi = 0x30000u32;
                let ppv_src = 0x30100u32;
                let ppv_dst = 0x30104u32;
                write_bmi32(&mut ctx.memory, bmi, 16, -16);

                let src_bmp = call_stdcall(
                    &mut ctx,
                    sp,
                    super::CreateDIBSection_stdcall,
                    &[src_dc, bmi, 0, ppv_src, 0, 0],
                );
                assert_ne!(src_bmp, 0);
                let dst_bmp = call_stdcall(
                    &mut ctx,
                    sp,
                    super::CreateDIBSection_stdcall,
                    &[dst_dc, bmi, 0, ppv_dst, 0, 0],
                );
                assert_ne!(dst_bmp, 0);

                let old_src = call_stdcall(
                    &mut ctx,
                    sp,
                    super::SelectObject_stdcall,
                    &[src_dc, src_bmp],
                );
                assert_ne!(old_src, 0);
                let old_dst = call_stdcall(
                    &mut ctx,
                    sp,
                    super::SelectObject_stdcall,
                    &[dst_dc, dst_bmp],
                );
                assert_ne!(old_dst, 0);

                // Stock object, brush, pen, GetObjectA
                let stock_brush = call_stdcall(
                    &mut ctx,
                    sp,
                    super::GetStockObject_stdcall,
                    &[4 /* BLACK_BRUSH */],
                );
                assert_ne!(stock_brush, 0);
                let brush =
                    call_stdcall(&mut ctx, sp, super::CreateSolidBrush_stdcall, &[0x00112233]);
                assert_ne!(brush, 0);
                let pen = call_stdcall(&mut ctx, sp, super::CreatePen_stdcall, &[0, 1, 0x00445566]);
                assert_ne!(pen, 0);

                let obj_buf = 0x30200u32;
                let got = call_stdcall(
                    &mut ctx,
                    sp,
                    super::GetObjectA_stdcall,
                    &[src_bmp, 24, obj_buf],
                );
                assert_eq!(got, 24);
                assert_eq!(ctx.memory.read::<i32>(obj_buf + 4), 16);
                assert_eq!(ctx.memory.read::<i32>(obj_buf + 8), 16);

                // SetPixel / GetPixel
                let color = 0x0034_5678u32;
                let set = call_stdcall(
                    &mut ctx,
                    sp,
                    super::SetPixel_stdcall,
                    &[src_dc, 3, 4, color],
                );
                assert_eq!(set, color);
                let px = call_stdcall(&mut ctx, sp, super::GetPixel_stdcall, &[src_dc, 3, 4]);
                assert_eq!(px, color);

                // BitBlt (SRCCOPY = 0x00CC0020) and verify pixel in dst_dc
                let blt_ok = call_stdcall(
                    &mut ctx,
                    sp,
                    super::BitBlt_stdcall,
                    &[dst_dc, 0, 0, 16, 16, src_dc, 0, 0, 0x00CC_0020],
                );
                assert_ne!(blt_ok, 0);
                let dst_px = call_stdcall(&mut ctx, sp, super::GetPixel_stdcall, &[dst_dc, 3, 4]);
                assert_eq!(dst_px, color);

                // StretchBlt
                let stretch_ok = call_stdcall(
                    &mut ctx,
                    sp,
                    super::StretchBlt_stdcall,
                    &[dst_dc, 0, 0, 8, 8, src_dc, 0, 0, 8, 8, 0x00CC_0020],
                );
                assert_ne!(stretch_ok, 0);

                // Clip region, GetClipBox, PtVisible, GetDCOrgEx (memory DC -> hwnd == 0, no GIL)
                let rgn = call_stdcall(&mut ctx, sp, super::CreateRectRgn_stdcall, &[0, 0, 10, 10]);
                assert_ne!(rgn, 0);
                let rgn_kind =
                    call_stdcall(&mut ctx, sp, super::SelectClipRgn_stdcall, &[dst_dc, rgn]);
                assert_eq!(rgn_kind, 2 /* SIMPLEREGION */);
                let rc = 0x30300u32;
                let box_kind = call_stdcall(&mut ctx, sp, super::GetClipBox_stdcall, &[dst_dc, rc]);
                assert_eq!(box_kind, 2);
                assert_eq!(ctx.memory.read::<i32>(rc + 8), 10);
                let vis = call_stdcall(&mut ctx, sp, super::PtVisible_stdcall, &[dst_dc, 5, 5]);
                assert_ne!(vis, 0);
                let pt = 0x30320u32;
                let org_ok = call_stdcall(&mut ctx, sp, super::GetDCOrgEx_stdcall, &[dst_dc, pt]);
                assert_ne!(org_ok, 0);
                assert_eq!(ctx.memory.read::<i32>(pt), 0);
                assert_eq!(ctx.memory.read::<i32>(pt + 4), 0);

                // SaveDC / RestoreDC / GetDeviceCaps
                let saved = call_stdcall(&mut ctx, sp, super::SaveDC_stdcall, &[dst_dc]);
                assert!(saved > 0);
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::RestoreDC_stdcall, &[dst_dc, saved]),
                    0
                );
                let bpp = call_stdcall(&mut ctx, sp, super::GetDeviceCaps_stdcall, &[dst_dc, 12]);
                assert_eq!(bpp, 32);

                // Cleanup
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::SelectObject_stdcall,
                    &[src_dc, old_src],
                );
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::SelectObject_stdcall,
                    &[dst_dc, old_dst],
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[rgn]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[pen]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[brush]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[src_bmp]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[dst_bmp]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteDC_stdcall, &[src_dc]),
                    0
                );
                assert_ne!(
                    call_stdcall(&mut ctx, sp, super::DeleteDC_stdcall, &[dst_dc]),
                    0
                );

                done_tx.send(()).unwrap();
            });

            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("nolock gdi32 calls must not block on WINAPI_GIL");
            let _ = release_tx.send(());
            worker.join().unwrap();
            holder.join().unwrap();
        },
    );
}

#[test]
fn concurrent_gdi32_stress() {
    in_own_process_with_env(
        concat!(module_path!(), "::concurrent_gdi32_stress"),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();

            let (held_tx, held_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let holder = std::thread::spawn(move || {
                let lock = crate::gil::enter("HoldingGdiStress");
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
                    ctx.cpu.regs.fs_base = 0x2000 + (tid as u32) * 0x1000;
                    let sp = 0x40000 + (tid as u32) * 0x10000;
                    let base = 0x80000 + (tid as u32) * 0x1000;
                    write_bmi32(&mut ctx.memory, base, 8, -8);

                    b.wait();
                    for i in 0..25u32 {
                        let dc =
                            call_stdcall(&mut ctx, sp, super::CreateCompatibleDC_stdcall, &[0]);
                        assert_ne!(dc, 0);
                        let bmp = call_stdcall(
                            &mut ctx,
                            sp,
                            super::CreateDIBSection_stdcall,
                            &[dc, base, 0, base + 64, 0, 0],
                        );
                        assert_ne!(bmp, 0);
                        let old =
                            call_stdcall(&mut ctx, sp, super::SelectObject_stdcall, &[dc, bmp]);
                        let color = ((tid as u32 + 1) << 16) | (i << 8) | 0x55;
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::SetPixel_stdcall, &[dc, 1, 2, color]),
                            color
                        );
                        assert_eq!(
                            call_stdcall(&mut ctx, sp, super::GetPixel_stdcall, &[dc, 1, 2]),
                            color
                        );
                        let _ = call_stdcall(&mut ctx, sp, super::GetStockObject_stdcall, &[0]);
                        call_stdcall(&mut ctx, sp, super::SelectObject_stdcall, &[dc, old]);
                        assert_ne!(
                            call_stdcall(&mut ctx, sp, super::DeleteObject_stdcall, &[bmp]),
                            0
                        );
                        assert_ne!(
                            call_stdcall(&mut ctx, sp, super::DeleteDC_stdcall, &[dc]),
                            0
                        );
                    }
                }));
            }
            for j in joins {
                j.join().unwrap();
            }
            let _ = release_tx.send(());
            holder.join().unwrap();
        },
    );
}

fn setup_host_window(hwnd: u32, width: u32, height: u32) {
    let mut st = crate::user32::lock();
    st.window = Some(crate::user32::Window {
        hwnd: crate::user32::HWND::from_raw(hwnd),
        x: 0,
        y: 0,
        width,
        height,
        host: host::host().create_window("h55-test", width, height),
        pixels: None,
        surface: None,
        ddraw_primary: false,
        guest_size: None,
        mode_canvas: false,
    });
}

#[test]
fn h55_kept_dc_repoints_across_window_fit_single_thread() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h55_kept_dc_repoints_across_window_fit_single_thread"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mem = setup_guest_memory();
            let mut ctx = context();
            ctx.memory = mem;
            ctx.thread_id = 1;
            ctx.cpu.regs.fs_base = 0x1000;
            let sp = 0x20000u32;

            let hwnd = 0x101u32;
            setup_host_window(hwnd, 16, 16);

            let hdc = crate::user32::new_window_dc(&mut ctx, hwnd);
            assert!(!hdc.is_null());
            let old_pixels = crate::user32::lock()
                .window
                .as_ref()
                .unwrap()
                .pixels
                .expect("window pixels allocated");
            assert_eq!(
                super::lock().dcs.get(hdc).unwrap().bitmap.1.pixels,
                old_pixels
            );
            // SaveDC keeps a SavedState referencing the window bitmap too.
            let saved = call_stdcall(&mut ctx, sp, super::SaveDC_stdcall, &[hdc.to_raw()]);
            assert!(saved > 0);

            // Resize the window via fit() while the DC is still kept.
            {
                let mut u = crate::user32::lock();
                u.window.as_mut().unwrap().fit(&mut ctx, 32, 32);
            }
            let new_pixels = crate::user32::lock()
                .window
                .as_ref()
                .unwrap()
                .pixels
                .expect("resized window pixels allocated");
            assert_ne!(new_pixels, 0);
            assert_ne!(new_pixels, old_pixels);

            // The kept DC must already point at the resized (32x32, new_pixels) surface.
            {
                let gdi = super::lock();
                let bmp = &gdi.dcs.get(hdc).unwrap().bitmap.1;
                assert_eq!((bmp.width, bmp.height, bmp.pixels), (32, 32, new_pixels));
                assert!(gdi.pinned_pixels.is_empty());
                assert!(gdi.retired_pixels.is_empty());
            }

            // Writing a pixel beyond the old 16x16 bounds via the kept DC lands in new_pixels.
            let color = 0x0022_4466u32;
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::SetPixel_stdcall,
                    &[hdc.to_raw(), 24, 24, color]
                ),
                color
            );
            assert_eq!(
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::GetPixel_stdcall,
                    &[hdc.to_raw(), 24, 24]
                ),
                color
            );

            // RestoreDC must restore a SavedState that ALSO points at new_pixels (never old_pixels).
            assert_ne!(
                call_stdcall(
                    &mut ctx,
                    sp,
                    super::RestoreDC_stdcall,
                    &[hdc.to_raw(), saved]
                ),
                0
            );
            {
                let gdi = super::lock();
                let bmp = &gdi.dcs.get(hdc).unwrap().bitmap.1;
                assert_eq!((bmp.width, bmp.height, bmp.pixels), (32, 32, new_pixels));
            }
        },
    );
}

#[test]
fn h55_blit_vs_window_fit_defers_free_forced_order() {
    in_own_process_with_env(
        concat!(
            module_path!(),
            "::h55_blit_vs_window_fit_defers_free_forced_order"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut mem = setup_guest_memory();
            let hwnd = 0x102u32;
            setup_host_window(hwnd, 16, 16);

            let (win_dc, src_dc, dib_bmi, dib_bits) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let sp = 0x20000u32;
                let win_dc = crate::user32::new_window_dc(&mut ctx, hwnd);
                let src_dc = call_stdcall(&mut ctx, sp, super::CreateCompatibleDC_stdcall, &[0]);
                let bmi = 0x30000u32;
                let ppv = 0x30100u32;
                write_bmi32(&mut ctx.memory, bmi, 16, -16);
                let bmp = call_stdcall(
                    &mut ctx,
                    sp,
                    super::CreateDIBSection_stdcall,
                    &[src_dc, bmi, 0, ppv, 0, 0],
                );
                assert_ne!(bmp, 0);
                call_stdcall(&mut ctx, sp, super::SelectObject_stdcall, &[src_dc, bmp]);
                let src_bits = ctx.memory.read::<u32>(ppv);
                for i in 0..(16 * 16) {
                    ctx.memory.write::<u32>(src_bits + i * 4, 0x0011_2233);
                }
                (win_dc, src_dc, bmi, src_bits)
            };

            // Brushes and pens of the drawing calls below. A hollow brush leaves only the outline
            // to draw, so that no fill of the inside stops at the hook first.
            const NULL_BRUSH: u32 = 5;
            const BLACK_PEN: u32 = 7;
            const PS_DASH: u32 = 1;
            const PATCOPY: u32 = 0x00f0_0021;
            const VERTICES: u32 = 0x3_1000;
            let (hollow, thin, wide, dashed, hatched) = {
                let mut ctx = context();
                ctx.memory = mem.unsafe_clone();
                ctx.thread_id = 1;
                ctx.cpu.regs.fs_base = 0x1000;
                let mut call = |f: fn(&mut Context) -> runtime::Cont, args: &[u32]| {
                    let object = call_stdcall(&mut ctx, 0x2_0000, f, args);
                    assert_ne!(object, 0);
                    object
                };
                let hollow = call(super::GetStockObject_stdcall, &[NULL_BRUSH]);
                let thin = call(super::GetStockObject_stdcall, &[BLACK_PEN]);
                let wide = call(super::CreatePen_stdcall, &[0, 5, 0xff]);
                let dashed = call(super::CreatePen_stdcall, &[PS_DASH, 1, 0xff]);
                let hatched = call(super::CreateHatchBrush_stdcall, &[2, 0xff]);
                // A line's two points, then a gradient's two TRIVERTEXes and its GRADIENT_RECT.
                for (i, v) in [2u32, 2, 14, 2].into_iter().enumerate() {
                    ctx.memory.write::<u32>(VERTICES + 4 * i as u32, v);
                }
                for (i, v) in [0u32, 0, 0xff00, 0xff00, 16, 16, 0xff00, 0]
                    .into_iter()
                    .chain([0, 1])
                    .enumerate()
                {
                    ctx.memory.write::<u32>(VERTICES + 0x20 + 4 * i as u32, v);
                }
                (hollow, thin, wide, dashed, hatched)
            };

            // Run forced-order draw-vs-fit for the blit entry points (BitBlt, StretchBlt and
            // SetDIBitsToDevice) and for everything else that draws after it let the gdi32 lock go:
            // lines and outlines with a thin, wide and dashed pen, a hatched fill and a gradient.
            for kind in 0..13u32 {
                let (w_before, h_before, w_after, h_after) = if kind % 2 == 0 {
                    (16, 16, 32, 32)
                } else {
                    (32, 32, 16, 16)
                };
                {
                    let mut ctx = context();
                    ctx.memory = mem.unsafe_clone();
                    ctx.thread_id = 1;
                    ctx.cpu.regs.fs_base = 0x1000;
                    let mut u = crate::user32::lock();
                    u.window.as_mut().unwrap().fit(&mut ctx, w_before, h_before);
                }
                let old_pixels = crate::user32::lock()
                    .window
                    .as_ref()
                    .unwrap()
                    .pixels
                    .unwrap();

                // Deterministic two-thread Condvar gate (zero sleep):
                // Thread A enters draw_plan with old_pixels pinned, signals Thread B, and waits
                // until Thread B completes Window::fit() and verifies old_pixels is still live
                // and deferred in retired_pixels before allowing Thread A to finish writing.
                let gate = Arc::new((
                    std::sync::Mutex::new((false, false)),
                    std::sync::Condvar::new(),
                ));
                let gate_hook = gate.clone();
                *super::TEST_IN_DRAW_PLAN.lock().unwrap() = Some(Box::new(move || {
                    let (mu, cv) = &*gate_hook;
                    let mut g = mu.lock().unwrap();
                    g.0 = true;
                    cv.notify_all();
                    while !g.1 {
                        g = cv.wait(g).unwrap();
                    }
                }));
                /// Lets Thread A go on, also when Thread B fails.
                struct GoOn(Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>);
                impl Drop for GoOn {
                    fn drop(&mut self) {
                        self.0.0.lock().unwrap().1 = true;
                        self.0.1.notify_all();
                    }
                }

                let gate_b = gate.clone();
                let mem_b = mem.unsafe_clone();
                let thread_b = std::thread::spawn(move || {
                    let _go_on = GoOn(gate_b.clone());
                    let mut ctx = context();
                    ctx.memory = mem_b;
                    ctx.thread_id = 3;
                    ctx.cpu.regs.fs_base = 0x3000;
                    {
                        let (mu, cv) = &*gate_b;
                        let mut g = mu.lock().unwrap();
                        while !g.0 {
                            g = cv.wait(g).unwrap();
                        }
                    }
                    {
                        let mut u = crate::user32::lock();
                        u.window.as_mut().unwrap().fit(&mut ctx, w_after, h_after);
                    }
                    let new_pixels = crate::user32::lock()
                        .window
                        .as_ref()
                        .unwrap()
                        .pixels
                        .unwrap();
                    assert_ne!(new_pixels, old_pixels);
                    // While Thread A is paused inside draw_plan:
                    // 1) win_dc already points at new_pixels
                    // 2) old_pixels is pinned AND deferred in retired_pixels (NOT freed yet!)
                    {
                        let gdi = super::lock();
                        assert_eq!(gdi.dcs.get(win_dc).unwrap().bitmap.1.pixels, new_pixels);
                        assert!(
                            gdi.is_pixels_pinned(old_pixels),
                            "kind {kind}: old_pixels must be pinned while it is drawn on"
                        );
                        assert!(
                            gdi.retired_pixels.iter().any(|&(a, _)| a == old_pixels),
                            "kind {kind}: old_pixels must be deferred in retired_pixels while blit is active"
                        );
                    }
                    // Probe the process heap: a same-size alloc must NOT reuse old_pixels yet.
                    let probe = crate::kernel32::lock()
                        .process_heap
                        .alloc(&mut ctx.memory, w_before * h_before * 4);
                    assert_ne!(
                        probe, old_pixels,
                        "kind {kind}: heap must not reuse old_pixels while blit is active"
                    );
                    crate::kernel32::lock()
                        .process_heap
                        .free(&mut ctx.memory, probe);
                    new_pixels
                });

                let mut ctx_a = context();
                ctx_a.memory = mem.unsafe_clone();
                ctx_a.thread_id = 2;
                ctx_a.cpu.regs.fs_base = 0x2000;
                let sp_a = 0x28000u32;
                match kind {
                    0 => {
                        let ok = call_stdcall(
                            &mut ctx_a,
                            sp_a,
                            super::BitBlt_stdcall,
                            &[win_dc.to_raw(), 0, 0, 16, 16, src_dc, 0, 0, 0x00CC_0020],
                        );
                        assert_ne!(ok, 0);
                    }
                    1 => {
                        let ok = call_stdcall(
                            &mut ctx_a,
                            sp_a,
                            super::StretchBlt_stdcall,
                            &[
                                win_dc.to_raw(),
                                0,
                                0,
                                16,
                                16,
                                src_dc,
                                0,
                                0,
                                16,
                                16,
                                0x00CC_0020,
                            ],
                        );
                        assert_ne!(ok, 0);
                    }
                    2 => {
                        let lines = call_stdcall(
                            &mut ctx_a,
                            sp_a,
                            super::SetDIBitsToDevice_stdcall,
                            &[
                                win_dc.to_raw(),
                                0,
                                0,
                                16,
                                16,
                                0,
                                0,
                                0,
                                16,
                                dib_bits,
                                dib_bmi,
                                0,
                            ],
                        );
                        assert_eq!(lines, 16);
                    }
                    _ => {
                        let dc = win_dc.to_raw();
                        let (pen, brush, draw, args): (
                            u32,
                            u32,
                            fn(&mut Context) -> runtime::Cont,
                            &[u32],
                        ) = match kind {
                            3 => (wide, hollow, super::LineTo_stdcall, &[dc, 12, 3]),
                            4 => (dashed, hollow, super::LineTo_stdcall, &[dc, 12, 9]),
                            5 => (thin, hollow, super::Rectangle_stdcall, &[dc, 2, 2, 12, 12]),
                            6 => (wide, hollow, super::Rectangle_stdcall, &[dc, 2, 2, 12, 12]),
                            7 => (thin, hollow, super::Polyline_stdcall, &[dc, VERTICES, 2]),
                            8 => (
                                thin,
                                hollow,
                                super::RoundRect_stdcall,
                                &[dc, 1, 1, 14, 14, 6, 6],
                            ),
                            9 => (
                                thin,
                                hollow,
                                super::Arc_stdcall,
                                &[dc, 1, 1, 14, 14, 14, 7, 1, 7],
                            ),
                            10 => (
                                thin,
                                hatched,
                                super::PatBlt_stdcall,
                                &[dc, 0, 0, 16, 16, PATCOPY],
                            ),
                            11 => (
                                thin,
                                hollow,
                                super::GdiGradientFill_stdcall,
                                &[dc, VERTICES + 0x20, 2, VERTICES + 0x40, 1, 0],
                            ),
                            _ => (
                                wide,
                                hollow,
                                super::Arc_stdcall,
                                &[dc, 1, 1, 14, 14, 14, 7, 1, 7],
                            ),
                        };
                        for object in [pen, brush] {
                            call_stdcall(
                                &mut ctx_a,
                                sp_a,
                                super::SelectObject_stdcall,
                                &[dc, object],
                            );
                        }
                        assert_ne!(call_stdcall(&mut ctx_a, sp_a, draw, args), 0, "kind {kind}");
                        assert!(gate.0.lock().unwrap().0, "kind {kind} drew nothing");
                    }
                }
                *super::TEST_IN_DRAW_PLAN.lock().unwrap() = None;
                let new_pixels = thread_b.join().unwrap();

                // After Thread A finishes and releases its PixelPin, old_pixels must be freed
                // and both pinned_pixels and retired_pixels must be empty.
                {
                    let gdi = super::lock();
                    assert!(gdi.pinned_pixels.is_empty(), "kind {kind}");
                    assert!(gdi.retired_pixels.is_empty(), "kind {kind}");
                    assert_eq!(gdi.dcs.get(win_dc).unwrap().bitmap.1.pixels, new_pixels);
                }
            }
        },
    );
}
