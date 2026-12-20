//! gdi32 fixes from the 2026-12-09 retro review (issues 0999-1015), each test failing before
//! its fix. Expected values: Microsoft docs where they give them, else Wine 12
//! (dlls/gdi32/tests, dlls/win32u), cited per test.

use runtime::Context;

use crate::{gdi32, kernel32};

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// Issue 1005. Wine: dlls/gdi32/tests/bitmap.c test_bitmap (0x7ffffff + 1 wide is NULL with
/// ERROR_INVALID_PARAMETER) and test_CreateBitmap (a 0 width is the stock 1x1 bitmap);
/// dlls/win32u/bitmap.c NtGdiCreateBitmap (a size whose stride * height overflows 32 bits is NULL
/// with ERROR_INVALID_PARAMETER, where w * h * 4 used to wrap to a 4-byte block).
#[test]
fn create_bitmap_size_limits() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_bitmap_size_limits"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x800_0000, 1, 1, 1, 0).is_null());
            assert_eq!(kernel32::last_error(), 87);

            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x1_0000, 0x1_0000, 1, 32, 0).is_null());
            assert_eq!(kernel32::last_error(), 87);

            // Too big for the 256 KB heap: NULL, not a wrapped or short block.
            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x1000, 0x1000, 1, 32, 0).is_null());
            assert_eq!(kernel32::last_error(), 8);

            assert_eq!(
                gdi32::CreateBitmap(ctx, 0, 1, 0, 0, 0),
                gdi32::default_bitmap()
            );
            assert!(!gdi32::CreateBitmap(ctx, 4, -4, 1, 32, 0).is_null());
        },
    );
}

fn object_count() -> usize {
    gdi32::lock().objects.iter().count()
}

/// Issue 1004. Wine: dlls/win32u/gdiobj.c init_gdi_objects makes each stock object once and
/// GetStockObject returns that handle (Microsoft docs: stock objects need not be deleted); the
/// same handle each call, and no object made per call.
#[test]
fn stock_objects_are_one_handle() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stock_objects_are_one_handle"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // WHITE_BRUSH, BLACK_BRUSH, NULL_BRUSH, BLACK_PEN, NULL_PEN, DC_PEN.
            let arg = |n: u32| {
                <Result<gdi32::GetStockObjectArg, u32> as crate::FromABIParam>::from_abi(n)
            };
            for which in [0, 4, 5, 7, 8, 19] {
                let first = gdi32::GetStockObject(ctx, arg(which));
                assert!(!first.is_null());
                let n = object_count();
                for _ in 0..10 {
                    assert_eq!(gdi32::GetStockObject(ctx, arg(which)), first, "{which}");
                }
                assert_eq!(object_count(), n, "{which}: an object per call");
            }
        },
    );
}

/// Issue 1007. Wine: dlls/win32u/bitmap.c BITMAP_DeleteObject frees the bitmap's bits: a
/// create/delete loop runs in bounded memory (here 4 MB of guest memory; 400 64x64
/// bitmaps are 6.4 MB).
#[test]
fn delete_object_frees_bitmap_pixels() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::delete_object_frees_bitmap_pixels"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for i in 0..200 {
                let b = gdi32::CreateBitmap(ctx, 64, 64, 1, 32, 0);
                assert!(!b.is_null(), "bitmap {i}: the heap ran out");
                assert!(gdi32::DeleteObject(ctx, b));
                let c = gdi32::CreateCompatibleBitmap(ctx, gdi32::HDC::null(), 64, 64);
                assert!(!c.is_null(), "compatible bitmap {i}: the heap ran out");
                assert!(gdi32::DeleteObject(ctx, c));
            }
        },
    );
}

/// Review of issue 1007: a new bitmap is black (Wine: dlls/win32u/bitmap.c NtGdiCreateBitmap
/// callocs its bits), even in the heap block a deleted, painted one of the same size had.
#[test]
fn new_bitmap_after_delete_is_black() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::new_bitmap_after_delete_is_black"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let pixels = |h: gdi32::HBITMAP| match gdi32::lock().objects.get(h) {
                Some(gdi32::Object::Bitmap(b)) => b.pixels,
                _ => panic!("not a bitmap"),
            };
            for make in 0..2 {
                let create = |ctx: &mut Context| {
                    if make == 0 {
                        gdi32::CreateBitmap(ctx, 8, 8, 1, 32, 0)
                    } else {
                        gdi32::CreateCompatibleBitmap(ctx, gdi32::HDC::null(), 8, 8)
                    }
                };
                let a = create(ctx);
                let at = pixels(a);
                assert!(crate::guest::fill(&mut ctx.memory, at, 8 * 8 * 4, 0xff));
                assert!(gdi32::DeleteObject(ctx, a));
                let b = create(ctx);
                let bt = pixels(b);
                let bits = crate::guest::bytes(&ctx.memory, bt, 8 * 8 * 4)
                    .unwrap()
                    .to_vec();
                assert!(
                    bits.iter().all(|&x| x == 0),
                    "bitmap {make} at {bt:#x} (was {at:#x}) isn't black"
                );
                assert!(gdi32::DeleteObject(ctx, b));
            }
        },
    );
}

/// Issue 1002. Wine: dlls/gdi32/tests/bitmap.c test_CreateBitmap (a new memory DC holds the
/// stock 1x1 bitmap, which outlives it): CreateCompatibleDC/DeleteDC leaves no object behind.
#[test]
fn delete_dc_leaves_no_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::delete_dc_leaves_no_bitmap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let n = object_count();
            for _ in 0..10 {
                let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
                assert!(!dc.is_null());
                assert!(gdi32::DeleteDC(ctx, dc));
            }
            assert_eq!(object_count(), n);
        },
    );
}

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const SRC_BI: u32 = 0x3f_2000;
const SRC_BITS: u32 = 0x3f_3000;

/// A BITMAPINFOHEADER of a top-down 32-bit BI_RGB image, w x h.
fn header32(w: i32, h: i32) -> Vec<u8> {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&w.to_le_bytes());
    bi.extend_from_slice(&(-h).to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    bi
}

/// An 8x8 top-down 32-bit DIB section selected into a new memory DC: the DC and its bits.
fn dib8(ctx: &mut Context) -> (gdi32::HDC, u32) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        BI,
        &header32(8, 8)
    ));
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateDIBSection(
        ctx,
        dc,
        crate::Ptr::new(BI),
        0,
        crate::Ptr::new(BITS_OUT),
        0,
        0,
    );
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, ctx.memory.read::<u32>(BITS_OUT))
}

/// Issue 1001. Microsoft (BITMAPINFOHEADER docs): in a 32-bit BI_RGB DIB "the value for blue is
/// in the least significant 8 bits, followed by 8 bits each for green and red. The high byte in
/// each DWORD is not used": RGB(255, 0, 0) is the bytes 00 00 ff 00 (Wine: dibdrv
/// rgb_to_pixel). LineTo with a red pen and SetDIBitsToDevice of a red image both store that.
#[test]
fn dib_section_pixels_are_bgrx() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::dib_section_pixels_are_bgrx"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, bits) = dib8(ctx);
            let red = gdi32::COLORREF::from_rgb(0xff, 0, 0);
            let pen = gdi32::CreatePen(ctx, 0, 1, red);
            gdi32::SelectObject(ctx, dc, pen);
            assert!(gdi32::MoveToEx(ctx, dc, 0, 0, crate::Ptr::new(0)));
            assert!(gdi32::LineTo(ctx, dc, 4, 0));
            assert_eq!(ctx.memory.read::<[u8; 4]>(bits), [0, 0, 0xff, 0]);
            assert_eq!(ctx.memory.read::<[u8; 4]>(bits + 12), [0, 0, 0xff, 0]);

            // A 2x1 image: red, then green; onto row 2.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BI,
                &header32(2, 1)
            ));
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &[0, 0, 0xff, 0, 0, 0xff, 0, 0]
            ));
            let lines = gdi32::SetDIBitsToDevice(
                ctx,
                dc,
                0,
                2,
                2,
                1,
                0,
                0,
                0,
                1,
                crate::Ptr::new(SRC_BITS),
                crate::Ptr::new(SRC_BI),
                0,
            );
            assert_eq!(lines, 1);
            let row2 = bits + 2 * 8 * 4;
            assert_eq!(ctx.memory.read::<[u8; 4]>(row2), [0, 0, 0xff, 0]);
            assert_eq!(ctx.memory.read::<[u8; 4]>(row2 + 4), [0, 0xff, 0, 0]);
        },
    );
}

/// Issue 1000. Wine: dlls/win32u/bitblt.c NtGdiStretchBlt hands a rop that doesn't read the
/// source (rop_uses_src) to NtGdiPatBlt, so a NULL source DC is fine; NtGdiPatBlt refuses one
/// that does. WHITENESS sets a 32-bit DIB pixel's whole value (0xffffffff), BLACKNESS clears it.
#[test]
fn blit_without_source() {
    crate::test_util::in_own_process(concat!(module_path!(), "::blit_without_source"), || {
        const SRCCOPY: u32 = 0x00cc_0020;
        const BLACKNESS: u32 = 0x0000_0042;
        const WHITENESS: u32 = 0x00ff_0062;
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (dc, bits) = dib8(ctx);
        let none = gdi32::HDC::null();
        assert!(gdi32::BitBlt(ctx, dc, 0, 0, 2, 2, none, 0, 0, WHITENESS));
        assert_eq!(ctx.memory.read::<u32>(bits), 0xffff_ffff);
        assert_eq!(ctx.memory.read::<u32>(bits + 4), 0xffff_ffff);
        assert_eq!(ctx.memory.read::<u32>(bits + 8), 0, "outside the rectangle");
        // A negative width covers x + w + 1 ..= x: column 2 only (NtGdiStretchBlt hands it to
        // NtGdiPatBlt; Wine: dlls/win32u/ntgdi_private.h get_bounding_rect, left 2 - 1 + 1,
        // right 2 + 1; issue 2076). Columns 0 and 1 stay white.
        assert!(gdi32::StretchBlt(
            ctx, dc, 2, 0, -1, 1, none, 0, 0, 0, 0, BLACKNESS
        ));
        assert_eq!(ctx.memory.read::<u32>(bits + 4), 0xffff_ffff);
        assert_eq!(ctx.memory.read::<u32>(bits), 0xffff_ffff);
        assert_eq!(ctx.memory.read::<u32>(bits + 8), 0);
        assert!(gdi32::BitBlt(ctx, dc, 2, 0, 1, 1, none, 0, 0, WHITENESS));
        assert!(gdi32::StretchBlt(
            ctx, dc, 2, 0, -1, 1, none, 0, 0, 0, 0, BLACKNESS
        ));
        assert_eq!(ctx.memory.read::<u32>(bits + 8), 0);
        assert_eq!(ctx.memory.read::<u32>(bits + 4), 0xffff_ffff);
        assert!(!gdi32::BitBlt(ctx, dc, 0, 0, 2, 2, none, 0, 0, SRCCOPY));
        assert!(!gdi32::PatBlt(ctx, dc, 0, 0, 2, 2, SRCCOPY));
        assert!(!gdi32::PatBlt(ctx, none, 0, 0, 2, 2, BLACKNESS));
    });
}

/// Review of issue 1000. Wine: dlls/win32u/bitblt.c NtGdiPatBlt takes the operation from
/// `(rop >> 16) & 0xff` (the low word, and NOMIRRORBITMAP, aside): BLACKNESS with another low
/// word is still BLACKNESS. A bottom-up DIB is drawn too, its screen row 0 last in memory.
#[test]
fn pat_blt_rop_index_and_bottom_up() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::pat_blt_rop_index_and_bottom_up"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let bi = header32(2, -2); // biHeight 2: bottom-up
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let bmp = gdi32::CreateDIBSection(
                ctx,
                dc,
                crate::Ptr::new(BI),
                0,
                crate::Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!bmp.is_null());
            gdi32::SelectObject(ctx, dc, bmp);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            const WHITENESS_ODD: u32 = 0x80ff_0000; // NOMIRRORBITMAP, no low word
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 2, 1, WHITENESS_ODD));
            // Screen row 0 is the second row in memory.
            assert_eq!(ctx.memory.read::<[u32; 2]>(bits), [0, 0]);
            assert_eq!(ctx.memory.read::<[u32; 2]>(bits + 8), [0xffff_ffff; 2]);
        },
    );
}

/// Issue 0999. Microsoft (DeleteObject docs): deleting a stock object does no harm; Wine:
/// dlls/win32u/gdiobj.c make_gdi_object_system. A new DC's font is the stock SYSTEM_FONT, and
/// deleting the handle SelectObject hands back keeps it.
#[test]
fn default_font_survives_delete() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::default_font_survives_delete"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let arg = |n: u32| {
                <Result<gdi32::GetStockObjectArg, u32> as crate::FromABIParam>::from_abi(n)
            };
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let mine = gdi32::GetStockObject(ctx, arg(12)); // ANSI_VAR_FONT
            let prev = gdi32::SelectObject(ctx, dc, mine);
            assert!(!prev.is_null());
            assert!(gdi32::DeleteObject(ctx, prev));
            assert!(
                gdi32::lock().objects.get(prev).is_some(),
                "the system font was deleted"
            );
            assert_eq!(gdi32::GetStockObject(ctx, arg(13)), prev); // SYSTEM_FONT
        },
    );
}

/// Issues 1003 and 1008. Wine: dlls/win32u/palette.c NtUserSelectPalette (an unknown DC is
/// NULL), set_palette_entries (a start past the end is 0), dlls/gdi32/objects.c CreatePalette
/// (NULL is NULL); a palette whose DC is gone is no longer selected, so DeleteObject frees it.
#[test]
fn palettes_and_bad_pointers() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::palettes_and_bad_pointers"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let lp = 0x3f_4000;
            ctx.memory.write::<[u16; 2]>(lp, [0x300, 2]);
            ctx.memory
                .write::<[u32; 2]>(lp + 4, [0x0000_00ff, 0x0000_ff00]);
            let pal = gdi32::CreatePalette(ctx, lp);
            assert!(!pal.is_null());
            assert!(gdi32::CreatePalette(ctx, 0).is_null());
            assert_eq!(
                gdi32::SetPaletteEntries(ctx, pal, 0xffff_ffff, 2, lp + 4),
                0
            );
            let end = ctx.memory.bytes.len() as u32;
            assert_eq!(gdi32::GetPaletteEntries(ctx, pal, 0, 2, end - 4), 0);
            assert_eq!(gdi32::GetPaletteEntries(ctx, pal, 0, 0, 0), 2);

            assert!(gdi32::SelectPalette(ctx, gdi32::HDC::from_raw(0x7777), pal, false).is_null());
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert!(!gdi32::SelectPalette(ctx, dc, pal, false).is_null());
            assert!(gdi32::DeleteDC(ctx, dc));
            assert!(gdi32::DeleteObject(ctx, pal));
            assert!(
                gdi32::lock().objects.get(pal).is_none(),
                "kept as if still selected"
            );

            // CreateDC of a driver name with no NUL before the end of memory: NULL, no panic.
            assert!(crate::guest::fill(&mut ctx.memory, end - 8, 8, b'A'));
            assert!(gdi32::CreateDCA(ctx, end - 8, 0, 0, 0).is_null());
        },
    );
}

/// Issue 1010. Wine: dlls/win32u/freetype.c freetype_add_font returns the faces a file adds
/// (each FNT of a .fon is one), and adding the same file again adds as many references: the same
/// count both times (Wine's sserife.fon: one face per size).
#[test]
fn fon_re_add_counts_the_same() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::fon_re_add_counts_the_same"),
        || {
            let Ok(data) = std::fs::read("/usr/share/wine/fonts/sserife.fon") else {
                eprintln!("skipped: no Wine sserife.fon");
                return;
            };
            let path = "/test/fon_re_add/sserife.fon";
            let first = super::font::add_font_file(path, data.clone(), false);
            assert!(first > 1, "{first}");
            assert_eq!(super::font::add_font_file(path, data, false), first);
        },
    );
}

/// Issue 1015. Wine: dlls/win32u/painting.c NtGdiSetPixel (an unknown DC is CLR_INVALID) and
/// dibdrv_SetPixel (the pixel set, the color returned, a point outside the bitmap left alone).
#[test]
fn set_pixel_draws() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_pixel_draws"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (dc, bits) = dib8(ctx);
        let red = gdi32::COLORREF::from_rgb(0xff, 0, 0);
        let got = gdi32::SetPixel(ctx, dc, 1, 0, red);
        assert_eq!(got.as_win32(), 0x0000_00ff);
        assert_eq!(ctx.memory.read::<[u8; 4]>(bits + 4), [0, 0, 0xff, 0]);
        assert_eq!(
            gdi32::SetPixel(ctx, dc, 100, 0, red).as_win32(),
            0x0000_00ff
        );
        assert_eq!(
            gdi32::SetPixel(ctx, gdi32::HDC::from_raw(0x7777), 0, 0, red).as_win32(),
            0xffff_ffff
        );
    });
}
