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
