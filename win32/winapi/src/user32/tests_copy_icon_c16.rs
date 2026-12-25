//! Regression test for C16: copying a LoadIcon stand-in resolves its PE icon resource
//! instead of fabricating a black square, invalid handles return 0 with
//! ERROR_INVALID_CURSOR_HANDLE, and OEM stand-ins without a PE resource log a faked! line.

use crate::{
    HANDLE, Ptr, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const IMAGE_ICON: u32 = 1;
const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;
const IDI_APPLICATION: u32 = 32512;

/// Build a minimal .rsrc section at `at` with two resource entries:
/// (type1, id1) -> (data1, size1) and (type2, id2) -> (data2, size2).
fn put_two_rsrc(
    ctx: &mut runtime::Context,
    at: u32,
    e1: (u32, u32, u32, u32),
    e2: (u32, u32, u32, u32),
) -> std::ops::Range<u32> {
    let mut v: Vec<u8> = Vec::new();
    let put_u16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let put_u32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    // Root directory (offset 0x00, 16 + 2*8 = 0x20 bytes): 2 ID entries.
    v.extend_from_slice(&[0; 12]);
    put_u16(&mut v, 0);
    put_u16(&mut v, 2);
    put_u32(&mut v, e1.0);
    put_u32(&mut v, 0x8000_0020); // name dir 1 at 0x20
    put_u32(&mut v, e2.0);
    put_u32(&mut v, 0x8000_0038); // name dir 2 at 0x38
    // Name dir 1 (offset 0x20, 0x18 bytes): 1 entry -> lang dir 1 at 0x50.
    v.extend_from_slice(&[0; 12]);
    put_u16(&mut v, 0);
    put_u16(&mut v, 1);
    put_u32(&mut v, e1.1);
    put_u32(&mut v, 0x8000_0050);
    // Name dir 2 (offset 0x38, 0x18 bytes): 1 entry -> lang dir 2 at 0x68.
    v.extend_from_slice(&[0; 12]);
    put_u16(&mut v, 0);
    put_u16(&mut v, 1);
    put_u32(&mut v, e2.1);
    put_u32(&mut v, 0x8000_0068);
    // Lang dir 1 (offset 0x50, 0x18 bytes): 1 entry -> data entry 1 at 0x80.
    v.extend_from_slice(&[0; 12]);
    put_u16(&mut v, 0);
    put_u16(&mut v, 1);
    put_u32(&mut v, 0x0409);
    put_u32(&mut v, 0x80);
    // Lang dir 2 (offset 0x68, 0x18 bytes): 1 entry -> data entry 2 at 0x90.
    v.extend_from_slice(&[0; 12]);
    put_u16(&mut v, 0);
    put_u16(&mut v, 1);
    put_u32(&mut v, 0x0409);
    put_u32(&mut v, 0x90);
    // Data entry 1 (offset 0x80, 0x10 bytes).
    for x in [e1.2, e1.3, 0, 0] {
        put_u32(&mut v, x);
    }
    // Data entry 2 (offset 0x90, 0x10 bytes).
    for x in [e2.2, e2.3, 0, 0] {
        put_u32(&mut v, x);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &v));
    at..at + v.len() as u32
}

#[test]
fn copy_icon_resolves_resource_rejects_invalid_and_logs_oem() {
    in_own_process(
        concat!(
            module_path!(),
            "::copy_icon_resolves_resource_rejects_invalid_and_logs_oem"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;

            // Build a 4x4 32-bpp RT_ICON payload (bright green BGRA = [0x00, 0xff, 0x00, 0xff])
            // with a 4x4 1-bpp AND mask (all 0 = opaque).
            let icon_data_addr: u32 = 0x2_0000;
            let mut icon_payload: Vec<u8> = Vec::new();
            let put16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
            let put32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
            // BITMAPINFOHEADER (40 bytes): biHeight = 2 * 4 = 8.
            put32(&mut icon_payload, 40);
            put32(&mut icon_payload, 4);
            put32(&mut icon_payload, 8);
            put16(&mut icon_payload, 1);
            put16(&mut icon_payload, 32);
            for _ in 0..6 {
                put32(&mut icon_payload, 0);
            }
            // XOR plane: 4x4 pixels of bright green (BGRA = 00, ff, 00, ff).
            for _ in 0..16 {
                icon_payload.extend_from_slice(&[0x00, 0xff, 0x00, 0xff]);
            }
            // AND plane: 4 rows * 4-byte aligned stride = 16 bytes of 0.
            icon_payload.extend_from_slice(&[0u8; 16]);
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                icon_data_addr,
                &icon_payload
            ));

            // Build RT_GROUP_ICON (6-byte GRPICONDIR + 14-byte GRPICONDIRENTRY -> RT_ICON id 7).
            let grp_data_addr: u32 = 0x2_1000;
            let mut grp_payload: Vec<u8> = Vec::new();
            put16(&mut grp_payload, 0); // idReserved
            put16(&mut grp_payload, 1); // idType = icon
            put16(&mut grp_payload, 1); // idCount = 1
            grp_payload.extend_from_slice(&[4, 4, 0, 0]); // bWidth, bHeight, bColorCount, bReserved
            put16(&mut grp_payload, 1); // wPlanes
            put16(&mut grp_payload, 32); // wBitCount
            put32(&mut grp_payload, icon_payload.len() as u32); // dwBytesInRes
            put16(&mut grp_payload, 7); // nID = 7
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                grp_data_addr,
                &grp_payload
            ));

            let rsrc = put_two_rsrc(
                ctx,
                0x2_2000,
                (3, 7, icon_data_addr, icon_payload.len() as u32), // RT_ICON = 3, id = 7
                (14, 1, grp_data_addr, grp_payload.len() as u32),  // RT_GROUP_ICON = 14, id = 1
            );
            crate::kernel32::init_state(0, rsrc);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x30_0000, 0x8_0000);
            crate::kernel32::mappings().set_limit(0x30_0000);
            ctx.cpu.regs.esp = 0x3e_0000;

            // 1. LoadIcon stand-in copied via CopyImage resolves to the real 4x4 green icon.
            let loaded = LoadIconA(ctx, 0, Ptr::new(1));
            assert_ne!(loaded, 0);
            let copied = CopyImage(ctx, loaded, IMAGE_ICON, 4, 4, 0);
            assert_ne!(copied, 0);
            let info_addr = 0x3f_0000;
            assert!(GetIconInfo(ctx, copied, info_addr));
            let [f_icon, _, _, hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(info_addr);
            assert_eq!(f_icon, 1);
            assert_ne!(hbm_mask, 0);
            assert_ne!(
                hbm_color, 0,
                "copied resource icon must preserve its color bitmap instead of becoming a blank mono square"
            );
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let old = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(hbm_color));
            let px = gdi32::GetPixel(ctx, dc, 1, 1);
            assert_eq!(
                px,
                gdi32::COLORREF::from_rgb(0x00, 0xff, 0x00).as_win32(),
                "copied resource icon pixel must match the green PE icon resource"
            );
            gdi32::SelectObject(ctx, dc, old);
            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(hbm_mask));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(hbm_color));
            DestroyIcon(ctx, copied);

            // 2. Unregistered / invalid handle returns 0 with ERROR_INVALID_CURSOR_HANDLE.
            crate::kernel32::set_last_error(0);
            assert_eq!(
                CopyImage(ctx, 0xc_9999, IMAGE_ICON, 16, 16, 0),
                0,
                "unregistered 0xc_xxxx handle must fail instead of inventing a black icon"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            // 3. OEM stand-in with no PE resource logs a faked! site.
            let oem = LoadIconW(ctx, 0, Ptr::new(IDI_APPLICATION));
            let oem_copy = CopyImage(ctx, oem, IMAGE_ICON, 16, 16, 0);
            assert_ne!(oem_copy, 0);
            let logged = crate::faked::snapshot()
                .iter()
                .any(|(_, _, what, n)| what.contains("stand-in") && *n > 0);
            assert!(logged, "copying an unresolved OEM stand-in must log faked!");
            DestroyIcon(ctx, oem_copy);

            // 4. R4: IDC_ARROW (32512) and IDI_APPLICATION (32512) must not collide,
            // nor may identical resource IDs from different modules collide.
            const IMAGE_CURSOR: u32 = 2;
            const IDC_ARROW: u32 = 32512;
            let arrow = LoadCursorW(ctx, 0, Ptr::new(IDC_ARROW));
            let app_icon = LoadIconW(ctx, 0, Ptr::new(IDI_APPLICATION));
            assert_ne!(
                arrow, app_icon,
                "IDC_ARROW and IDI_APPLICATION share numeric ID 32512 but must get distinct handles"
            );
            let arrow_copy = CopyImage(ctx, arrow, IMAGE_CURSOR, 16, 16, 0);
            assert_ne!(arrow_copy, 0);
            assert!(GetIconInfo(ctx, arrow_copy, info_addr));
            let [f_cur, _, _, cur_mask, cur_color]: [u32; 5] = ctx.memory.read(info_addr);
            assert_eq!(f_cur, 0, "copying IDC_ARROW stand-in must remain a cursor");
            if cur_mask != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(cur_mask));
            }
            if cur_color != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(cur_color));
            }
            DestroyCursor(ctx, arrow_copy);

            let mod_a = LoadIconA(ctx, 0x40_0000, Ptr::new(1));
            let mod_b = LoadIconA(ctx, 0x50_0000, Ptr::new(1));
            assert_ne!(
                mod_a, mod_b,
                "same icon ID in two different modules must get distinct stand-in handles"
            );

            // 5. R24: LoadImage with explicit 16x16 size preserves that size on CopyImage(0, 0).
            let small = LoadImageW(ctx, 0, Ptr::new(IDI_APPLICATION), IMAGE_ICON, 16, 16, 0);
            assert_ne!(small.to_raw(), 0);
            assert_ne!(small.to_raw(), app_icon);
            let small_copy = CopyImage(ctx, small.to_raw(), IMAGE_ICON, 0, 0, 0);
            assert_ne!(small_copy, 0);
            assert!(GetIconInfo(ctx, small_copy, info_addr));
            let [_, _, _, sm_mask, sm_color]: [u32; 5] = ctx.memory.read(info_addr);
            let bm_out = 0x3f_0100;
            assert_ne!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(sm_mask), 24, bm_out),
                0
            );
            let sm_w = ctx.memory.read::<i32>(bm_out + 4);
            let sm_h = ctx.memory.read::<i32>(bm_out + 8);
            assert_eq!(
                sm_w, 16,
                "CopyImage(0, 0) must keep 16px width from LoadImage"
            );
            assert_eq!(
                if sm_color != 0 { sm_h } else { sm_h / 2 },
                16,
                "CopyImage(0, 0) must keep 16px height from LoadImage"
            );
            if sm_mask != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sm_mask));
            }
            if sm_color != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sm_color));
            }
            DestroyIcon(ctx, small_copy);
        },
    );
}
