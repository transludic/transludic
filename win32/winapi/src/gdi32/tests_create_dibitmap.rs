// SPDX-License-Identifier: Apache-2.0
//! Tests for CreateDIBitmap DC color depth and CBM_INIT pixel initialization.
//! Wine: dlls/gdi32/tests/bitmap.c test_createdibitmap; dlls/win32u/dib.c NtGdiCreateDIBitmapInternal.

use crate::{
    gdi32::{
        self, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBitmap, DeleteDC, DeleteObject,
        GetDIBits, GetObjectW, HDC, SelectObject,
    },
    kernel32,
};

fn setup() -> runtime::Context {
    let mut ctx = crate::test_util::context_of(0x10_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x4_0000, 0x8_0000);
    ctx
}

fn write_bmih(ctx: &mut runtime::Context, addr: u32, w: i32, h: i32, bpp: u16) {
    ctx.memory.write::<[u32; 3]>(addr, [40, w as u32, h as u32]);
    ctx.memory.write::<[u16; 2]>(addr + 12, [1, bpp]);
    ctx.memory.write::<[u32; 6]>(addr + 16, [0; 6]);
}

fn bm_bpp(ctx: &mut runtime::Context, hbm: gdi32::HBITMAP, scratch: u32) -> u16 {
    let n = GetObjectW(ctx, hbm, 24, scratch);
    assert_eq!(n, 24);
    ctx.memory.read::<u16>(scratch + 18)
}

#[test]
fn create_dibitmap_honors_dc_depth_and_cbm_init() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_dibitmap_honors_dc_depth_and_cbm_init"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let bmih = 0x1_0000u32;
            let bm_out = 0x1_0100u32;
            let bmi = 0x1_0200u32;
            let pix_addr = 0x1_0400u32;

            write_bmih(ctx, bmih, 10, 10, 32);

            // NULL hdc -> 1 bpp regardless of bmih.biBitCount.
            let hbm = CreateDIBitmap(ctx, HDC::null(), bmih, 0, 0, 0, 0);
            assert!(!hbm.is_null());
            assert_eq!(bm_bpp(ctx, hbm, bm_out), 1);
            DeleteObject(ctx, hbm);

            // Fresh memory DC (1x1 monochrome default bitmap) -> 1 bpp for 32/16/1 in bmih.
            let memdc = CreateCompatibleDC(ctx, HDC::null());
            for req in [32u16, 16, 1] {
                write_bmih(ctx, bmih, 10, 10, req);
                let hbm = CreateDIBitmap(ctx, memdc, bmih, 0, 0, 0, 0);
                assert!(!hbm.is_null());
                assert_eq!(bm_bpp(ctx, hbm, bm_out), 1, "memdc req={req}");
                DeleteObject(ctx, hbm);
            }

            // Selecting a 32-bit bitmap into memdc -> 32 bpp DDBs.
            let color_bm = CreateCompatibleBitmap(ctx, memdc, 10, 10);
            let old_bm = SelectObject(ctx, memdc, color_bm);
            for req in [32u16, 16, 1] {
                write_bmih(ctx, bmih, 10, 10, req);
                let hbm = CreateDIBitmap(ctx, memdc, bmih, 0, 0, 0, 0);
                assert!(!hbm.is_null());
                assert_eq!(bm_bpp(ctx, hbm, bm_out), 32, "color memdc req={req}");
                DeleteObject(ctx, hbm);
            }

            // Display DC -> 32 bpp even when bmih asks for 1 bpp.
            let disp_dc = CreateCompatibleDC(ctx, HDC::null());
            gdi32::lock().dcs.get_mut(disp_dc).unwrap().display = true;
            write_bmih(ctx, bmih, 1, 1, 1);
            let hbm = CreateDIBitmap(ctx, disp_dc, bmih, 0, 0, 0, 0);
            assert!(!hbm.is_null());
            assert_eq!(bm_bpp(ctx, hbm, bm_out), 32);
            DeleteObject(ctx, hbm);

            // CBM_INIT copies 24-bit source pixel into 32-bit DDB (bitmap.c:253).
            const CBM_INIT: u32 = 4;
            ctx.memory.write::<u32>(pix_addr, 0xffff_ffff);
            write_bmih(ctx, bmih, 1, 1, 1);
            write_bmih(ctx, bmi, 1, 1, 24);
            let hbm = CreateDIBitmap(ctx, disp_dc, bmih, CBM_INIT, pix_addr, bmi, 0);
            assert!(!hbm.is_null());
            assert_eq!(bm_bpp(ctx, hbm, bm_out), 32);

            ctx.memory.write::<u32>(pix_addr, 0xdead_beef);
            write_bmih(ctx, bmi, 1, 1, 32);
            assert_eq!(GetDIBits(ctx, disp_dc, hbm, 0, 1, pix_addr, bmi, 0), 1);
            assert_eq!(ctx.memory.read::<u32>(pix_addr), 0x00ff_ffff);
            DeleteObject(ctx, hbm);

            // Invalid BITMAPINFO with CBM_INIT fails and sets ERROR_INVALID_PARAMETER.
            kernel32::set_last_error(0);
            assert!(CreateDIBitmap(ctx, disp_dc, bmih, CBM_INIT, pix_addr, 0, 0).is_null());
            assert_eq!(kernel32::GetLastError(ctx), 87);

            // Invalid non-NULL hdc fails.
            assert!(CreateDIBitmap(ctx, HDC::from_raw(0x7777), bmih, 0, 0, 0, 0).is_null());

            SelectObject(ctx, memdc, old_bm);
            DeleteObject(ctx, color_bm);
            DeleteDC(ctx, memdc);
            DeleteDC(ctx, disp_dc);
        },
    );
}

#[test]
fn create_dibitmap_8bpp_display_and_lower_depth_dib_section_dc() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_dibitmap_8bpp_display_and_lower_depth_dib_section_dc"
        ),
        || {
            const CBM_INIT: u32 = 4;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let bmih = 0x1_0000u32;
            let bm_out = 0x1_0100u32;
            let bmi = 0x1_0200u32;
            let pix_addr = 0x1_0400u32;
            let dib_bi = 0x1_0800u32;
            let dib_bits_out = 0x1_0c00u32;

            // (a) Memory DC holding an 8-, 16-, or 24-bit DIB section on a 32-bit display:
            // CreateDIBitmap creates a 32-bit DDB so CBM_INIT and SelectObject both work.
            let memdc = CreateCompatibleDC(ctx, HDC::null());
            let probe_dc = CreateCompatibleDC(ctx, HDC::null());
            for sec_bpp in [8u16, 16, 24] {
                write_bmih(ctx, dib_bi, 2, 2, sec_bpp);
                if sec_bpp == 8 {
                    let mut pal = Vec::with_capacity(256 * 4);
                    for i in 0..256u32 {
                        pal.extend_from_slice(&[i as u8, i as u8, i as u8, 0]);
                    }
                    assert!(crate::guest::write_bytes(
                        &mut ctx.memory,
                        dib_bi + 40,
                        &pal
                    ));
                }
                let sec = gdi32::CreateDIBSection(
                    ctx,
                    memdc,
                    crate::Ptr::new(dib_bi),
                    0,
                    crate::Ptr::new(dib_bits_out),
                    0,
                    0,
                );
                assert!(!sec.is_null(), "CreateDIBSection {sec_bpp}bpp");
                let prev = SelectObject(ctx, memdc, sec);
                assert!(!prev.is_null());

                write_bmih(ctx, bmih, 1, 1, 24);
                write_bmih(ctx, bmi, 1, 1, 24);
                ctx.memory.write::<u32>(pix_addr, 0x0012_3456);
                let hbm = CreateDIBitmap(ctx, memdc, bmih, CBM_INIT, pix_addr, bmi, 0);
                assert!(!hbm.is_null(), "CreateDIBitmap on {sec_bpp}bpp DIB DC");
                assert_eq!(bm_bpp(ctx, hbm, bm_out), 32, "{sec_bpp}bpp DIB DC -> 32bpp");
                let sel = SelectObject(ctx, probe_dc, hbm);
                assert!(
                    !sel.is_null(),
                    "SelectObject accepted {sec_bpp}bpp-DC bitmap"
                );
                SelectObject(ctx, probe_dc, sel);

                ctx.memory.write::<u32>(pix_addr, 0);
                write_bmih(ctx, bmi, 1, 1, 32);
                assert_eq!(GetDIBits(ctx, memdc, hbm, 0, 1, pix_addr, bmi, 0), 1);
                assert_eq!(ctx.memory.read::<u32>(pix_addr) & 0xff_ffff, 0x0012_3456);

                DeleteObject(ctx, hbm);
                SelectObject(ctx, memdc, prev);
                DeleteObject(ctx, sec);
            }

            // (b) 8-bit display mode (BITSPIXEL == 8): display DC still creates a 32-bit DDB
            // so CBM_INIT writes pixels and SelectObject accepts it.
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                crate::ddraw::IDirectDraw::VTABLE = 0x1_8100;
                crate::ddraw::IDirectDraw2::VTABLE = 0x1_8104;
                crate::ddraw::IDirectDraw4::VTABLE = 0x1_8108;
                crate::ddraw::IDirectDraw7::VTABLE = 0x1_810c;
            }
            let dd_out = 0x1_8000u32;
            assert_eq!(
                crate::ddraw::DirectDrawCreate(ctx, 0, dd_out, 0),
                crate::ddraw::DD::OK
            );
            let dd = ctx.memory.read::<u32>(dd_out);
            assert_eq!(
                crate::ddraw::IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11),
                crate::ddraw::DD::OK
            );
            assert_eq!(
                crate::ddraw::IDirectDraw::SetDisplayMode(ctx, dd, 640, 480, 8),
                crate::ddraw::DD::OK
            );
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, memdc, Ok(gdi32::GetDeviceCapsArg::BITSPIXEL)),
                8
            );

            let disp_dc = CreateCompatibleDC(ctx, HDC::null());
            gdi32::lock().dcs.get_mut(disp_dc).unwrap().display = true;
            write_bmih(ctx, bmih, 1, 1, 24);
            write_bmih(ctx, bmi, 1, 1, 24);
            ctx.memory.write::<u32>(pix_addr, 0x00ab_cdef);
            let hbm = CreateDIBitmap(ctx, disp_dc, bmih, CBM_INIT, pix_addr, bmi, 0);
            assert!(!hbm.is_null(), "CreateDIBitmap on 8bpp display DC");
            assert_eq!(bm_bpp(ctx, hbm, bm_out), 32);
            let sel = SelectObject(ctx, probe_dc, hbm);
            assert!(!sel.is_null());
            SelectObject(ctx, probe_dc, sel);

            ctx.memory.write::<u32>(pix_addr, 0);
            write_bmih(ctx, bmi, 1, 1, 32);
            assert_eq!(GetDIBits(ctx, disp_dc, hbm, 0, 1, pix_addr, bmi, 0), 1);
            assert_eq!(ctx.memory.read::<u32>(pix_addr) & 0xff_ffff, 0x00ab_cdef);

            DeleteObject(ctx, hbm);
            DeleteDC(ctx, disp_dc);
            DeleteDC(ctx, probe_dc);
            DeleteDC(ctx, memdc);
        },
    );
}
