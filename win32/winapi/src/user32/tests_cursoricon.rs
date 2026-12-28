//! CreateIconIndirect, GetIconInfo and DestroyIcon of its icons (cursoricon.rs, issue 2295).
//! Expected values: Wine's dlls/user32/tests/cursoricon.c test_CreateIcon (890-1044, with its
//! test_icon_info_ checks 759-812), test_CopyImage_Check's create and destroy (505-509) and
//! test_DestroyCursor (a destroyed cursor's GetIconInfo: FALSE, ERROR_INVALID_CURSOR_HANDLE,
//! 2668-2670).
// Test code ported from Wine (dlls/user32/tests/cursoricon.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    HANDLE, Ptr,
    gdi32::{self, CreateBitmap, CreateDIBSection, DeleteObject, GetBitmapBits, GetObjectA},
    test_util::context_of,
    user32::*,
};

const INFO: u32 = 0x1_0000; // ICONINFO in
const OUT: u32 = 0x1_0100; // ICONINFO out
const BMP: u32 = 0x1_0200; // BITMAP
const RET: u32 = 0x1_1000; // ret_bits[1024]
const BITS: u32 = 0x1_2000; // bmp_bits[1024]
const BMI: u32 = 0x1_3000; // BITMAPINFO
const PPV: u32 = 0x1_3800; // the DIB section's bits pointer
const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;

fn context() -> Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    // bmp_bits[i] = 111 * i (test_CreateIcon).
    let bits: Vec<u8> = (0..1024u32).map(|i| (111 * i) as u8).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, BITS, &bits));
    ctx
}

/// Each test runs in a process of its own: context() replaces kernel32's process heap, global
/// state, and a parallel test's init_state in between left CreateBitmap an empty heap (issue 2345).
fn own(test: &str, f: impl FnOnce(&mut Context)) {
    crate::test_util::in_own_process(test, || {
        let mut ctx = context();
        f(&mut ctx);
    });
}

fn display_bpp(ctx: &mut Context) -> u32 {
    let hdc = GetDC(ctx, HWND::null());
    let bpp = gdi32::GetDeviceCaps(ctx, hdc, Ok(gdi32::GetDeviceCapsArg::BITSPIXEL)) as u32;
    ReleaseDC(ctx, HWND::null(), hdc);
    bpp
}

fn bitmap(ctx: &mut Context, w: i32, h: i32, bpp: u32) -> u32 {
    let b = CreateBitmap(ctx, w, h, 1, bpp, BITS).to_raw();
    assert_ne!(
        b,
        0,
        "CreateBitmap failed, error {}",
        crate::kernel32::last_error()
    );
    b
}

/// A 32x32 DIB section of `bpp` bits, filled with 0x55 (test_CreateIcon's).
fn dib(ctx: &mut Context, bpp: u16) -> u32 {
    let mut bmi = Vec::with_capacity(40 + 256 * 4);
    bmi.extend_from_slice(&40u32.to_le_bytes());
    bmi.extend_from_slice(&32i32.to_le_bytes());
    bmi.extend_from_slice(&32i32.to_le_bytes());
    bmi.extend_from_slice(&1u16.to_le_bytes());
    bmi.extend_from_slice(&bpp.to_le_bytes());
    bmi.resize(40 + 256 * 4, 0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BMI, &bmi));
    let hdc = GetDC(ctx, HWND::null());
    let h = CreateDIBSection(ctx, hdc, Ptr::new(BMI), 0, Ptr::new(PPV), 0, 0).to_raw();
    ReleaseDC(ctx, HWND::null(), hdc);
    assert_ne!(h, 0, "Expected a handle to the DIB");
    let bits = ctx.memory.read::<u32>(PPV);
    if bits != 0 {
        let fill = vec![0x55u8; 32 * 32 * bpp as usize / 8];
        assert!(crate::guest::write_bytes(&mut ctx.memory, bits, &fill));
    }
    h
}

fn create(ctx: &mut Context, f_icon: bool, hot: u32, mask: u32, color: u32) -> u32 {
    ctx.memory
        .write(INFO, [f_icon as u32, hot, hot, mask, color]);
    CreateIconIndirect(ctx, INFO)
}

/// Wine: cursoricon.c test_icon_info_ (759-812, GetIconInfoEx left out: not exported here).
#[allow(clippy::too_many_arguments)]
fn icon_info(
    ctx: &mut Context,
    icon: u32,
    cx: u32,
    cy: u32,
    mask_cy: u32,
    mask_bits: bool,
    has_color: bool,
) {
    assert!(GetIconInfo(ctx, icon, OUT), "GetIconInfo failed");
    let [_, x, y, hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(OUT);
    assert_eq!((x, y), (cx / 2, cy / 2), "hotspot");
    assert_ne!(hbm_mask, 0, "info.hbmMask is NULL");
    if mask_bits {
        let stride = (cx.div_ceil(8) + 1) & !1;
        let got = GetBitmapBits(ctx, HANDLE::from_raw(hbm_mask), 1024, RET) as u32;
        assert_eq!(got, stride * mask_cy, "GetBitmapBits");
        let (a, b): (Vec<u8>, Vec<u8>) = (0..got)
            .map(|i| {
                (
                    ctx.memory.read::<u8>(RET + i),
                    ctx.memory.read::<u8>(BITS + i),
                )
            })
            .unzip();
        assert_eq!(a, b, "mask bitmap didn't match");
    }
    assert_eq!(GetObjectA(ctx, HANDLE::from_raw(hbm_mask), 24, BMP), 24);
    let mask: [u32; 6] = ctx.memory.read(BMP);
    assert_eq!(hbm_color != 0, has_color, "hbmColor {hbm_color:#x}");
    if hbm_color != 0 {
        let bpp = display_bpp(ctx);
        assert_eq!(GetObjectA(ctx, HANDLE::from_raw(hbm_color), 24, BMP), 24);
        let color: [u32; 6] = ctx.memory.read(BMP);
        assert_eq!(color[4] >> 16, bpp, "bmColor.bmBitsPixel");
        assert_eq!((color[1], color[2]), (cx, cy), "bmColor size");
    }
    assert_eq!(mask[4] >> 16, 1, "bmMask.bmBitsPixel");
    assert_eq!((mask[1], mask[2]), (cx, mask_cy), "bmMask size");
    for b in [hbm_mask, hbm_color] {
        if b != 0 {
            DeleteObject(ctx, HANDLE::from_raw(b));
        }
    }
}

/// cursoricon.c 890-911: no mask (with or without a colour bitmap) fails, the last error kept.
#[test]
fn no_mask_fails_with_the_error_untouched() {
    own(
        concat!(module_path!(), "::no_mask_fails_with_the_error_untouched"),
        |ctx| {
            let bpp = display_bpp(ctx);
            let color = bitmap(ctx, 16, 16, bpp);
            for c in [0, color] {
                crate::kernel32::set_last_error(0xdeadbeaf);
                assert_eq!(
                    create(ctx, true, 8, 0, c),
                    0,
                    "CreateIconIndirect should fail"
                );
                assert_eq!(crate::kernel32::last_error(), 0xdeadbeaf);
            }
        },
    );
}

/// cursoricon.c 913-922: a 16x16 mask and display-depth colour bitmap: a 16x16 icon, hotspot
/// at the centre (the 8, 8 given is ignored for an icon), the mask's bits kept.
#[test]
fn mask_and_color() {
    own(concat!(module_path!(), "::mask_and_color"), |ctx| {
        let bpp = display_bpp(ctx);
        let (mask, color) = (bitmap(ctx, 16, 16, 1), bitmap(ctx, 16, 16, bpp));
        let icon = create(ctx, true, 8, mask, color);
        assert_ne!(icon, 0, "CreateIconIndirect failed");
        icon_info(ctx, icon, 16, 16, 16, true, true);
        assert_eq!(DestroyIcon(ctx, icon), 1);
    });
}

/// cursoricon.c 927-946: a 16x32 mask alone is a 16x16 monochrome icon (AND over XOR, the
/// whole mask kept); the same bitmap as mask and colour is a 16x32 colour icon.
#[test]
fn mask_only_and_mask_as_color() {
    own(
        concat!(module_path!(), "::mask_only_and_mask_as_color"),
        |ctx| {
            let mask = bitmap(ctx, 16, 32, 1);
            let icon = create(ctx, true, 8, mask, 0);
            assert_ne!(icon, 0);
            icon_info(ctx, icon, 16, 16, 32, true, false);
            assert_eq!(DestroyIcon(ctx, icon), 1);
            let icon = create(ctx, true, 8, mask, mask);
            assert_ne!(icon, 0);
            icon_info(ctx, icon, 16, 32, 32, true, true);
            assert_eq!(DestroyIcon(ctx, icon), 1);
        },
    );
}

/// cursoricon.c 951-978: 1 x i masks (i = 0..4; 0 is CreateBitmap's 1x1 default) and a 16-bit
/// 16x32 mask, each without colour: 1 x i/2 and 16x16 icons, 1-bit masks of the full height.
#[test]
fn odd_masks() {
    own(concat!(module_path!(), "::odd_masks"), |ctx| {
        for i in 0..=4u32 {
            let mask = bitmap(ctx, 1, i as i32, 1);
            let icon = create(ctx, true, 0, mask, 0);
            assert_ne!(icon, 0, "1x{i}");
            icon_info(ctx, icon, 1, i / 2, i.max(1), false, false);
            DestroyIcon(ctx, icon);
            DeleteObject(ctx, HANDLE::from_raw(mask));
        }
        let mask = bitmap(ctx, 16, 32, 16);
        let icon = create(ctx, true, 8, mask, 0);
        assert_ne!(icon, 0);
        icon_info(ctx, icon, 16, 16, 32, false, false);
    });
}

/// cursoricon.c 980-1044: DIB sections (8-, 16- and 32-bit as the mask, a 1-bit one as the
/// colour): 32x32 colour icons whose colour bitmap is display-depth.
#[test]
fn dib_sections() {
    own(concat!(module_path!(), "::dib_sections"), |ctx| {
        let color = dib(ctx, 1);
        for bpp in [8, 16, 32] {
            let mask = dib(ctx, bpp);
            let icon = create(ctx, true, 8, mask, color);
            assert_ne!(icon, 0, "{bpp}-bit mask");
            icon_info(ctx, icon, 32, 32, 32, false, true);
            assert_eq!(DestroyIcon(ctx, icon), 1);
            DeleteObject(ctx, HANDLE::from_raw(mask));
        }
    });
}

/// A cursor keeps the hotspot given (dlls/user32/cursoricon.c CreateIconIndirect; test_CreateIcon
/// 875-878: CreateCursor's 8, 8 comes back), fIcon FALSE. Destroyed (DestroyCursor, the same
/// object as an icon): GetIconInfo fails with ERROR_INVALID_CURSOR_HANDLE (test_DestroyCursor
/// 2668-2670). check_copy_image 505-509: an icon from one bitmap as mask and colour is made and
/// DestroyIcon of it is TRUE.
#[test]
fn cursor_hotspot_and_destroy() {
    own(
        concat!(module_path!(), "::cursor_hotspot_and_destroy"),
        |ctx| {
            let mask = bitmap(ctx, 16, 32, 1);
            let cursor = create(ctx, false, 3, mask, 0);
            assert_ne!(cursor, 0);
            assert!(GetIconInfo(ctx, cursor, OUT));
            let [f_icon, x, y, ..]: [u32; 5] = ctx.memory.read(OUT);
            assert_eq!((f_icon, x, y), (0, 3, 3));
            assert_eq!(DestroyCursor(ctx, cursor), 1);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!GetIconInfo(ctx, cursor, OUT), "GetIconInfo succeeded");
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            let bpp = display_bpp(ctx);
            let b = bitmap(ctx, 16, 16, bpp);
            let icon = create(ctx, true, 0, b, b);
            assert_ne!(icon, 0, "Failed to create icon");
            assert_eq!(DestroyIcon(ctx, icon), 1, "Failed to destroy icon");
        },
    );
}

/// test_DestroyCursor (2659-2726): DestroyCursor of the current cursor is FALSE, the last error
/// untouched, but frees it all the same (GetCursor still answers it, GetIconInfo's
/// ERROR_INVALID_CURSOR_HANDLE); a second DestroyCursor is FALSE; SetCursor of it is NULL and
/// SetCursor(0) doesn't answer it. Wine: dlls/win32u/cursoricon.c NtUserDestroyCursor
/// (NtUserGetCursor() != cursor), NtUserSetCursor (get_icon_ptr of the old cursor).
#[test]
fn destroying_the_current_cursor() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::destroying_the_current_cursor"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let mask = bitmap(ctx, 32, 64, 1);
            let cursor = create(ctx, false, 16, mask, 0);
            assert_ne!(cursor, 0);
            SetCursor(ctx, cursor);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(
                DestroyCursor(ctx, cursor),
                0,
                "DestroyCursor on the active cursor succeeded"
            );
            assert_eq!(crate::kernel32::last_error(), 0xdeadbeef);
            assert_eq!(GetCursor(ctx), cursor);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!GetIconInfo(ctx, cursor, OUT), "GetIconInfo succeeded");
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            assert_eq!(DestroyCursor(ctx, cursor), 0, "DestroyCursor succeeded");
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(SetCursor(ctx, cursor), 0, "SetCursor of a destroyed cursor");
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);
            assert_eq!(GetCursor(ctx), cursor);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_ne!(SetCursor(ctx, 0), cursor);
            assert_eq!(crate::kernel32::last_error(), 0xdeadbeef);
            assert_eq!(GetCursor(ctx), 0);
            assert_eq!(DestroyCursor(ctx, cursor), 0, "DestroyCursor succeeded");
            // Not the current cursor: TRUE, then FALSE.
            let icon = create(ctx, true, 0, mask, 0);
            assert_eq!(DestroyIcon(ctx, icon), 1);
            assert_eq!(DestroyIcon(ctx, icon), 0);
        },
    );
}

/// GetIconInfo makes new bitmaps for the caller each time ("GetIconInfo creates bitmaps for the
/// hbmMask and hbmColor members of ICONINFO. The calling application must manage these bitmaps
/// and delete them": MSDN GetIconInfo; Wine: dlls/win32u/cursoricon.c NtUserGetIconInfo,
/// copy_bitmap). Two calls' bitmaps differ, and deleting the first's leaves the second's (and
/// the icon's own) whole.
#[test]
fn get_icon_info_hands_out_new_copies() {
    own(
        concat!(module_path!(), "::get_icon_info_hands_out_new_copies"),
        |ctx| {
            let bpp = display_bpp(ctx);
            let (mask, color) = (bitmap(ctx, 16, 16, 1), bitmap(ctx, 16, 16, bpp));
            let icon = create(ctx, true, 8, mask, color);
            assert_ne!(icon, 0, "CreateIconIndirect failed");
            let mut got = [[0u32; 2]; 2];
            for g in &mut got {
                assert!(GetIconInfo(ctx, icon, OUT), "GetIconInfo failed");
                let [.., hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(OUT);
                *g = [hbm_mask, hbm_color];
            }
            for i in 0..2 {
                assert_ne!(got[0][i], got[1][i], "the same bitmap handed out twice");
                assert_ne!(
                    got[0][i],
                    [mask, color][i],
                    "the caller's bitmap handed out"
                );
            }
            for b in got.iter().flatten() {
                assert!(DeleteObject(ctx, HANDLE::from_raw(*b)));
            }
            icon_info(ctx, icon, 16, 16, 16, true, true);
            assert_eq!(DestroyIcon(ctx, icon), 1);
        },
    );
}

/// The ids wrap at 0x10000: a live icon's id is skipped (it keeps its bitmaps), and a destroyed
/// icon's id handed out again by CreateCursor, CreateIcon or CreateIconIndirect is a live handle
/// (SetCursor takes it). cursoricon.rs new_cursor_handle (ours; Wine: server/user.c
/// alloc_user_entry reuses only freed entries).
#[test]
fn handle_ids_wrap_past_live_and_destroyed_icons() {
    own(
        concat!(
            module_path!(),
            "::handle_ids_wrap_past_live_and_destroyed_icons"
        ),
        |ctx| {
            let bpp = display_bpp(ctx);
            let (mask, color) = (bitmap(ctx, 16, 16, 1), bitmap(ctx, 16, 16, bpp));
            let live = create(ctx, true, 0, mask, color);
            let dead = create(ctx, true, 0, mask, color);
            assert!(live != 0 && dead != 0);
            assert_eq!(DestroyIcon(ctx, dead), 1);
            let (live_id, dead_id) = (live & 0xffff, dead & 0xffff);
            // `h` (a stand-in or an icon) gone, and a destroyed icon at dead's id again.
            let refree = |ctx: &mut Context, h: u32, is_icon: bool| {
                if is_icon {
                    assert_eq!(DestroyIcon(ctx, h), 1);
                } else {
                    DestroyCursor(ctx, h);
                }
                super::cursoricon::set_next_cursor_id(dead_id);
                assert_eq!(create(ctx, true, 0, mask, color), dead);
                assert_eq!(DestroyIcon(ctx, dead), 1);
            };
            for which in 0..3 {
                let new = |ctx: &mut Context| match which {
                    0 => CreateCursor(ctx, 0, 0, 0, 32, 32, Ptr::new(0), Ptr::new(0)),
                    1 => CreateIcon(ctx, 0, 32, 32, 1, 1, 0, 0),
                    _ => create(ctx, true, 0, mask, color),
                };
                super::cursoricon::set_next_cursor_id(0x1_0000 + live_id);
                let h = new(ctx);
                assert!(
                    h != 0 && h != live,
                    "{which}: live icon {live:#x} handed out again"
                );
                refree(ctx, h, which == 2);
                super::cursoricon::set_next_cursor_id(0x1_0000 + dead_id);
                let h = new(ctx);
                assert_eq!(h, dead, "{which}: the destroyed icon's id");
                crate::kernel32::set_last_error(0xdeadbeef);
                SetCursor(ctx, h);
                assert_eq!(
                    crate::kernel32::last_error(),
                    0xdeadbeef,
                    "{which}: SetCursor refused it"
                );
                SetCursor(ctx, 0);
                refree(ctx, h, which == 2);
                assert_eq!(DestroyIcon(ctx, dead), 0);
            }
            icon_info(ctx, live, 16, 16, 16, true, true);
            assert_eq!(DestroyIcon(ctx, live), 1);
        },
    );
}

/// GetIconInfo of a LoadCursorFromFile cursor: FALSE, ERROR_INVALID_CURSOR_HANDLE, logged
/// faked! (no bitmaps are kept for it here; Wine answers its frame's).
#[test]
fn get_icon_info_of_a_file_cursor_is_logged() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_icon_info_of_a_file_cursor_is_logged"),
        || {
            let dir = std::env::temp_dir().join(format!("u32icon-curfile-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write("good.cur", super::cursor_file_tests::cur()).unwrap();
            let mut ctx = context();
            let ctx = &mut ctx;
            let name = b"good.cur\0";
            assert!(crate::guest::write_bytes(&mut ctx.memory, RET, name));
            let cursor = LoadCursorFromFileA(ctx, RET);
            assert_ne!(cursor, 0, "LoadCursorFromFileA failed");
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!GetIconInfo(ctx, cursor, OUT), "GetIconInfo succeeded");
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, n)| *area == "user32"
                        && what.starts_with("GetIconInfo: FALSE for a LoadCursorFromFile")
                        && *n > 0)
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// N2: CreateIconIndirect copies non-display-depth CreateBitmap colour bitmaps (e.g. 8-bpp
/// and 24-bpp DDBs that SelectObject refuses on a 32-bpp display) via the fallback path
/// instead of dropping them as black.
#[test]
fn create_icon_indirect_copies_non_display_depth_ddb_color() {
    own(
        concat!(
            module_path!(),
            "::create_icon_indirect_copies_non_display_depth_ddb_color"
        ),
        |ctx| {
            let mask = bitmap(ctx, 2, 2, 1);

            // 24-bpp 2x2 CreateBitmap DDB (WORD-aligned row stride = 6 bytes per row):
            // pixel (0,0) = BGR(0x10, 0x20, 0x30) -> RGB(0x30, 0x20, 0x10) -> COLORREF 0x00102030.
            let raw24: [u8; 12] = [
                0x10, 0x20, 0x30, 0x40, 0x50, 0x60, // row 0
                0x70, 0x80, 0x90, 0xa0, 0xb0, 0xc0, // row 1
            ];
            let src24_addr = 0x1_4000u32;
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                src24_addr,
                &raw24
            ));
            let color24 = CreateBitmap(ctx, 2, 2, 1, 24, src24_addr).to_raw();
            assert_ne!(color24, 0);

            let icon = create(ctx, true, 0, mask, color24);
            assert_ne!(icon, 0);
            assert!(GetIconInfo(ctx, icon, OUT));
            let [_, _, _, hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(OUT);
            assert_ne!(hbm_color, 0);
            let dc = gdi32::CreateCompatibleDC(ctx, HANDLE::null());
            let prev = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(hbm_color));
            assert!(!prev.is_null());
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0010_2030);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x0040_5060);
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 1), 0x0070_8090);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 1), 0x00a0_b0c0);
            gdi32::SelectObject(ctx, dc, prev);
            DeleteObject(ctx, HANDLE::from_raw(hbm_mask));
            DeleteObject(ctx, HANDLE::from_raw(hbm_color));
            assert_eq!(DestroyIcon(ctx, icon), 1);
            DeleteObject(ctx, HANDLE::from_raw(color24));

            // 8-bpp 2x2 CreateBitmap DDB: index 255 is white (0x00ffffff) in the default palette.
            let raw8: [u8; 4] = [0xff, 0x00, 0x00, 0xff];
            let src8_addr = 0x1_4100u32;
            assert!(crate::guest::write_bytes(&mut ctx.memory, src8_addr, &raw8));
            let color8 = CreateBitmap(ctx, 2, 2, 1, 8, src8_addr).to_raw();
            assert_ne!(color8, 0);

            let icon8 = create(ctx, true, 0, mask, color8);
            assert_ne!(icon8, 0);
            assert!(GetIconInfo(ctx, icon8, OUT));
            let [_, _, _, hbm_mask8, hbm_color8]: [u32; 5] = ctx.memory.read(OUT);
            assert_ne!(hbm_color8, 0);
            let prev = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(hbm_color8));
            assert!(!prev.is_null());
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x00ff_ffff);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x0000_0000);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 1), 0x00ff_ffff);
            gdi32::SelectObject(ctx, dc, prev);
            gdi32::DeleteDC(ctx, dc);
            DeleteObject(ctx, HANDLE::from_raw(hbm_mask8));
            DeleteObject(ctx, HANDLE::from_raw(hbm_color8));
            assert_eq!(DestroyIcon(ctx, icon8), 1);
            DeleteObject(ctx, HANDLE::from_raw(color8));
            DeleteObject(ctx, HANDLE::from_raw(mask));
        },
    );
}

/// A 64-bit program's ICONINFO has 32 bytes, the bitmaps at +16 and +24 (Wine's recorded
/// sizes: gdi32/testdata/layouts3.w64.wine.txt, "ICONINFO", "GetIconInfo", "CreateIconIndirect").
#[cfg(feature = "x64")]
#[test]
fn icon_info_64() {
    use crate::test_util::call_win64;
    own(concat!(module_path!(), "::icon_info_64"), |ctx| {
        let mask = bitmap(ctx, 16, 16, 1);
        let color = bitmap(ctx, 16, 16, 32);
        ctx.memory.write::<[u32; 4]>(INFO, [0, 3, 4, 0xcccc_cccc]);
        ctx.memory
            .write::<[u64; 2]>(INFO + 16, [mask.into(), color.into()]);
        let icon = call_win64(ctx, CreateIconIndirect_win64, &[INFO.into()]);
        assert_ne!(icon, 0);
        ctx.memory
            .write::<[u64; 5]>(OUT, [0xcccc_cccc_cccc_cccc; 5]);
        let args = [icon, OUT.into()];
        assert_eq!(call_win64(ctx, GetIconInfo_win64, &args), 1);
        assert_eq!(ctx.memory.read::<[u32; 3]>(OUT), [0, 3, 4]);
        for copy in ctx.memory.read::<[u64; 2]>(OUT + 16) {
            assert!(copy != 0 && copy >> 32 == 0, "{copy:#x}");
        }
        assert_eq!(ctx.memory.read::<u64>(OUT + 32), 0xcccc_cccc_cccc_cccc);
    });
}
