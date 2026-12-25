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
