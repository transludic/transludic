// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
//! wing32's tests. Every expected value is Wine 12's: deusex-web's tools/wine_probe.py ran
//! tools/wineprobe/wing32.c under Wine 12.0-rc1 (its builtin wing32 and gdi32) and recorded
//! wing32_wine_probe.txt, which these tests read: a line per case, `<name> <key>=<value>...` or
//! `<name> ret=<r> px=<pixels>` (32-bit destination pixels, B,G,R as 0x00RRGGBB, the X byte
//! masked off). The cases build the same bitmaps as the probe. Wine's own wing32 test
//! (dlls/wing32/tests/wing32.c test_WinGGetDIBPointer) is `wine_test_get_dib_pointer`.

use super::*;
use crate::gdi32::{GetDIBColorTable, GetObjectType, SelectObject};

// provenance: clean tools/wineprobe/wing32.c (Wine 12 run outputs)
const PROBE: &str = include_str!("wing32_wine_probe.txt");

/// The probe's line for case `name`, after the name.
fn probe(name: &str) -> &'static str {
    PROBE
        .lines()
        .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
        .unwrap_or_else(|| panic!("no probe line {name}"))
}

/// `key=value` of the probe's line for `name`.
fn field(name: &str, key: &str) -> &'static str {
    probe(name)
        .split(' ')
        .find_map(|kv| kv.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
        .unwrap_or_else(|| panic!("no {key} in probe line {name}"))
}

fn num(name: &str, key: &str) -> i64 {
    field(name, key).parse().unwrap()
}

/// The pixels a case recorded, as written ("%08lx").
fn want_px(name: &str) -> Vec<String> {
    probe(name)
        .split("px=")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

const BI: u32 = 0x3f_0000; // a BITMAPINFO under construction
const BITS_OUT: u32 = 0x3f_1000; // where WinGCreateBitmap writes the bits' address
const SCRATCH: u32 = 0x3f_2000; // RGBQUADs, headers read back
// (At the top of the test's 4 MB: DIB sections' bits are VirtualAlloc'd from the bottom up.)

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    crate::kernel32::set_last_error(0);
    ctx.memory.null_page = false;
    ctx
}

/// The probe's dib8: an 8-bit w x h DIB (top-down when h < 0) through WinGCreateBitmap, index i
/// coloured (R, G, B) = (i * 40, 255 - i * 40, i * 20 + 5) for i < ncolors. Its bits' address.
fn dib8(ctx: &mut Context, dc: HDC, w: i32, h: i32, ncolors: u32) -> (HBITMAP, u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&w.to_le_bytes());
    bi.extend_from_slice(&h.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&8u16.to_le_bytes());
    bi.extend_from_slice(&[0; 16]);
    bi.extend_from_slice(&ncolors.to_le_bytes());
    bi.extend_from_slice(&[0; 4]);
    for i in 0..256u32 {
        let c = if i < ncolors {
            [(i * 20 + 5) as u8, (255 - i * 40) as u8, (i * 40) as u8, 0]
        } else {
            [0; 4]
        };
        bi.extend_from_slice(&c);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    ctx.memory.write::<u32>(BITS_OUT, 1);
    let bmp = WinGCreateBitmap(ctx, dc, BI, BITS_OUT);
    (bmp, ctx.memory.read::<u32>(BITS_OUT))
}

/// A 32-bit w x h DIB section (top-down when h < 0) and its bits.
fn dib32(ctx: &mut Context, dc: HDC, w: i32, h: i32) -> (HBITMAP, u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&w.to_le_bytes());
    bi.extend_from_slice(&h.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    (bmp, ctx.memory.read::<u32>(BITS_OUT))
}

fn px(ctx: &Context, bits: u32, n: u32) -> Vec<String> {
    (0..n)
        .map(|i| format!("{:08x}", ctx.memory.read::<u32>(bits + i * 4) & 0xff_ffff))
        .collect()
}

fn fill(ctx: &mut Context, at: u32, len: usize, v: u8) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        at,
        &vec![v; len]
    ));
}

/// WinGRecommendDIBFormat: NULL is FALSE; else the 8-bit 320x1 BI_RGB header, the colour table
/// left alone (the probe's 0xcc fill).
#[test]
fn recommend_dib_format() {
    crate::test_util::in_own_process(concat!(module_path!(), "::recommend_dib_format"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        assert_eq!(
            WinGRecommendDIBFormat(ctx, 0) as i64,
            num("recommend_null", "ret")
        );
        fill(ctx, SCRATCH, 44, 0xcc);
        assert_eq!(
            WinGRecommendDIBFormat(ctx, SCRATCH) as i64,
            num("recommend", "ret")
        );
        let u = |ctx: &Context, at: u32| i64::from(ctx.memory.read::<u32>(SCRATCH + at));
        let s = |ctx: &Context, at: u32| i64::from(ctx.memory.read::<i32>(SCRATCH + at));
        let w = |ctx: &Context, at: u32| i64::from(ctx.memory.read::<u16>(SCRATCH + at));
        assert_eq!(u(ctx, 0), num("recommend", "size"));
        assert_eq!(s(ctx, 4), num("recommend", "w"));
        assert_eq!(s(ctx, 8), num("recommend", "h"));
        assert_eq!(w(ctx, 12), num("recommend", "planes"));
        assert_eq!(w(ctx, 14), num("recommend", "bpp"));
        assert_eq!(u(ctx, 16), num("recommend", "comp"));
        assert_eq!(u(ctx, 20), num("recommend", "sizeimage"));
        assert_eq!(s(ctx, 24), num("recommend", "xppm"));
        assert_eq!(s(ctx, 28), num("recommend", "yppm"));
        assert_eq!(u(ctx, 32), num("recommend", "clrused"));
        assert_eq!(u(ctx, 36), num("recommend", "clrimportant"));
        let c = ctx.memory.read::<[u8; 4]>(SCRATCH + 40);
        assert_eq!(
            format!("{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
            field("recommend", "color0")
        );
    });
}

/// WinGCreateDC, WinGCreateBitmap, WinGGetDIBPointer and the colour table, case by case as the
/// probe ran them.
#[test]
fn dc_bitmap_and_color_table() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::dc_bitmap_and_color_table"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let src = WinGCreateDC(ctx);
            assert_eq!(!src.is_null() as i64, num("createdc", "nonnull"));
            assert_eq!(i64::from(GetObjectType(ctx, src)), num("createdc", "type"));

            // No DIB selected: no colour table.
            fill(ctx, SCRATCH, 8, 0x11);
            assert_eq!(
                i64::from(WinGSetDIBColorTable(ctx, src, 0, 2, SCRATCH)),
                num("setcolors_nodib", "ret")
            );
            assert_eq!(
                i64::from(WinGGetDIBColorTable(ctx, src, 0, 2, SCRATCH)),
                num("getcolors_nodib", "ret")
            );

            let (sbmp, sbits) = dib8(ctx, src, 4, -2, 4);
            assert_eq!(!sbmp.is_null() as i64, num("createbitmap", "nonnull"));
            assert_eq!(
                (sbits != 0 && sbits != 1) as i64,
                num("createbitmap", "bits_nonnull")
            );
            let first = ctx.memory.read::<[u8; 4]>(sbits);
            assert_eq!(
                format!(
                    "{:02x}{:02x}{:02x}{:02x}",
                    first[0], first[1], first[2], first[3]
                ),
                field("createbitmap", "first")
            );
            ctx.memory.write::<u32>(BITS_OUT, 1);
            // A NULL bits pointer: made all the same.
            let b = WinGCreateBitmap(ctx, src, BI, 0);
            assert_eq!(!b.is_null() as i64, num("createbitmap_nullbits", "nonnull"));
            // biSize 0: NULL, and the bits pointer NULL too (win32u's NtGdiCreateDIBSection
            // clears it first).
            fill(ctx, SCRATCH, 40, 0);
            assert_eq!(
                WinGCreateBitmap(ctx, src, SCRATCH, BITS_OUT).is_null() as i64,
                num("createbitmap_badheader", "null")
            );
            assert_eq!(field("createbitmap_badheader", "bits"), "null");
            assert_eq!(ctx.memory.read::<u32>(BITS_OUT), 0);

            // WinGGetDIBPointer.
            assert_eq!(
                (WinGGetDIBPointer(ctx, HBITMAP::null(), 0) == 0) as i64,
                num("getdibpointer_null", "null")
            );
            assert_eq!(
                (WinGGetDIBPointer(ctx, sbmp, 0) == sbits) as i64,
                num("getdibpointer_nobmi", "same")
            );
            fill(ctx, SCRATCH, 44, 0xcc);
            assert_eq!(
                (WinGGetDIBPointer(ctx, sbmp, SCRATCH) == sbits) as i64,
                num("getdibpointer", "same")
            );
            let u = |ctx: &Context, at: u32| i64::from(ctx.memory.read::<u32>(SCRATCH + at));
            let s = |ctx: &Context, at: u32| i64::from(ctx.memory.read::<i32>(SCRATCH + at));
            assert_eq!(u(ctx, 0), num("getdibpointer", "size"));
            assert_eq!(s(ctx, 4), num("getdibpointer", "w"));
            assert_eq!(s(ctx, 8), num("getdibpointer", "h"));
            assert_eq!(
                i64::from(ctx.memory.read::<u16>(SCRATCH + 14)),
                num("getdibpointer", "bpp")
            );
            assert_eq!(u(ctx, 16), num("getdibpointer", "comp"));
            assert_eq!(u(ctx, 20), num("getdibpointer", "sizeimage"));
            assert_eq!(u(ctx, 32), num("getdibpointer", "clrused"));
            let c = ctx.memory.read::<[u8; 4]>(SCRATCH + 40);
            assert_eq!(
                format!("{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
                field("getdibpointer", "color0"),
                "only the header is written"
            );
            let ddb = gdi32::CreateCompatibleBitmap(ctx, src, 2, 2);
            assert_eq!(
                (WinGGetDIBPointer(ctx, ddb, 0) == 0) as i64,
                num("getdibpointer_ddb", "null")
            );

            // The colour table of the selected DIB: 256 entries (biClrUsed 4: the rest black).
            SelectObject(ctx, src, sbmp);
            fill(ctx, SCRATCH, 32, 0);
            let n = WinGGetDIBColorTable(ctx, src, 0, 8, SCRATCH);
            let mut words = probe("getcolors").split(' ');
            assert_eq!(format!("ret={n}"), words.next().unwrap(), "getcolors count");
            for (i, want) in words.enumerate() {
                let c = ctx.memory.read::<[u8; 4]>(SCRATCH + i as u32 * 4);
                assert_eq!(
                    format!("{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
                    want
                );
            }
            for i in 0..8u32 {
                ctx.memory.write::<[u8; 4]>(
                    SCRATCH + i * 4,
                    [0x10 + i as u8, 0x20 + i as u8, 0x30 + i as u8, 0x77],
                );
            }
            assert_eq!(
                i64::from(WinGSetDIBColorTable(ctx, src, 4, 1, SCRATCH)),
                num("setcolors_past", "ret")
            );
            assert_eq!(
                i64::from(WinGSetDIBColorTable(ctx, src, 3, 5, SCRATCH)),
                num("setcolors_clipped", "ret")
            );
            let out = SCRATCH + 0x100;
            let n = GetDIBColorTable(ctx, src, 2, 8, out);
            let mut words = probe("getcolors_from2").split(' ');
            assert_eq!(format!("ret={n}"), words.next().unwrap());
            for (i, want) in words.enumerate() {
                let c = ctx.memory.read::<[u8; 4]>(out + i as u32 * 4);
                assert_eq!(
                    format!("{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3]),
                    want
                );
            }
            assert_eq!(
                i64::from(WinGGetDIBColorTable(ctx, src, 4, 1, out)),
                num("getcolors_past", "ret")
            );
            assert_eq!(
                i64::from(WinGSetDIBColorTable(
                    ctx,
                    HDC::from_raw(0xdead),
                    0,
                    1,
                    SCRATCH
                )),
                num("setcolors_baddc", "ret")
            );
        },
    );
}

/// The source the blit cases share: the probe's 4x2 top-down 8-bit DIB, rows 0 1 2 3 / 3 2 1 0,
/// its colour 3 set to (0x33, 0x23, 0x13) as setcolors_clipped left it.
fn blit_source(ctx: &mut Context) -> HDC {
    let src = WinGCreateDC(ctx);
    let (sbmp, sbits) = dib8(ctx, src, 4, -2, 4);
    SelectObject(ctx, src, sbmp);
    ctx.memory
        .write::<[u8; 4]>(SCRATCH, [0x10, 0x20, 0x30, 0x77]);
    assert_eq!(WinGSetDIBColorTable(ctx, src, 3, 1, SCRATCH), 1);
    ctx.memory.write::<[u8; 8]>(sbits, [0, 1, 2, 3, 3, 2, 1, 0]);
    src
}

/// WinGBitBlt: 1:1, clipped at either bitmap's edges, after a colour table change, into a
/// bottom-up destination and from a bottom-up source; an unknown DC is FALSE.
#[test]
fn bit_blt() {
    crate::test_util::in_own_process(concat!(module_path!(), "::bit_blt"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let src = blit_source(ctx);
        let dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let (dbmp, dbits) = dib32(ctx, dst, 4, -2);
        SelectObject(ctx, dst, dbmp);
        let case = |ctx: &mut Context, name: &str, r: bool| {
            assert_eq!(
                format!("ret={}", r as i32),
                probe(name).split(' ').next().unwrap()
            );
            assert_eq!(px(ctx, dbits, 8), want_px(name), "{name}");
        };
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, src, 0, 0);
        case(ctx, "bitblt", r);
        fill(ctx, dbits, 32, 0x55);
        let r = WinGBitBlt(ctx, dst, 2, 1, 4, 2, src, 0, 0);
        case(ctx, "bitblt_clipdst", r);
        fill(ctx, dbits, 32, 0x55);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, src, 2, 1);
        case(ctx, "bitblt_clipsrc", r);
        fill(ctx, dbits, 32, 0x55);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, src, -2, 0);
        case(ctx, "bitblt_negsrc", r);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [0xaa, 0xbb, 0xcc, 0]);
        WinGSetDIBColorTable(ctx, src, 0, 1, SCRATCH);
        fill(ctx, dbits, 32, 0x55);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, src, 0, 0);
        case(ctx, "bitblt_newcolors", r);
        crate::kernel32::set_last_error(0xdead_beef);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, HDC::from_raw(0xdead), 0, 0);
        assert_eq!(
            format!(
                "ret={} err={:x}",
                r as i32,
                crate::kernel32::GetLastError(ctx)
            ),
            probe("bitblt_baddc")
        );

        let (b, bits) = dib32(ctx, dst, 4, 2);
        SelectObject(ctx, dst, b);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, src, 0, 0);
        assert!(r);
        assert_eq!(px(ctx, bits, 8), want_px("bitblt_bottomup_dst"));

        let s2 = WinGCreateDC(ctx);
        let (b2, bits2) = dib8(ctx, s2, 4, 2, 4);
        SelectObject(ctx, s2, b2);
        ctx.memory.write::<[u8; 8]>(bits2, [0, 1, 2, 3, 3, 2, 1, 0]);
        let (d, dbits2) = dib32(ctx, dst, 4, -2);
        SelectObject(ctx, dst, d);
        let r = WinGBitBlt(ctx, dst, 0, 0, 4, 2, s2, 0, 0);
        assert!(r);
        assert_eq!(px(ctx, dbits2, 8), want_px("bitblt_bottomup_src"));
    });
}

/// WinGStretchBlt: nearest-pixel (COLORONCOLOR) stretches, shrinks, mirrors and clips as Wine's
/// Bresenham stretch does, and puts the destination's stretch mode back.
#[test]
fn stretch_blt() {
    crate::test_util::in_own_process(concat!(module_path!(), "::stretch_blt"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let src = blit_source(ctx);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [0xaa, 0xbb, 0xcc, 0]);
        WinGSetDIBColorTable(ctx, src, 0, 1, SCRATCH);
        let dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let (d, dbits) = dib32(ctx, dst, 8, -4);
        SelectObject(ctx, dst, d);
        let before = gdi32::SetStretchBltMode(ctx, dst, gdi32::HALFTONE);
        let r = WinGStretchBlt(ctx, dst, 0, 0, 8, 4, src, 0, 0, 4, 2);
        assert_eq!(
            format!(
                "before={before} after={}",
                gdi32::GetStretchBltMode(ctx, dst)
            ),
            probe("stretch_mode")
        );
        let cases: [(&str, [i32; 4], u32); 6] = [
            ("stretch_2x", [0, 0, 8, 4], 32),
            ("stretch_half", [0, 0, 2, 1], 8),
            ("stretch_3to2", [1, 1, 6, 2], 32),
            ("stretch_mirror", [4, 0, -4, 2], 16),
            ("stretch_clipdst", [6, 3, 4, 2], 32),
            ("stretch_zero", [0, 0, 0, 2], 8),
        ];
        assert!(r);
        assert_eq!(px(ctx, dbits, 32), want_px("stretch_2x"));
        for (name, [x, y, w, h], n) in cases.into_iter().skip(1) {
            fill(ctx, dbits, 128, 0x55);
            let r = WinGStretchBlt(ctx, dst, x, y, w, h, src, 0, 0, 4, 2);
            assert_eq!(
                format!("ret={}", r as i32),
                probe(name).split(' ').next().unwrap()
            );
            assert_eq!(px(ctx, dbits, n), want_px(name), "{name}");
        }
    });
}

/// WinGCreateHalftonePalette: Wine's 256 halftone colours, flags 0; WinGCreateHalftoneBrush: a
/// brush.
#[test]
fn halftone_palette_and_brush() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::halftone_palette_and_brush"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let pal = WinGCreateHalftonePalette(ctx);
            assert_eq!(!pal.is_null() as i64, num("halftone", "nonnull"));
            assert_eq!(i64::from(GetObjectType(ctx, pal)), num("halftone", "type"));
            assert_eq!(
                i64::from(gdi32::GetPaletteEntries(ctx, pal, 0, 0, 0)),
                num("halftone", "count")
            );
            assert_eq!(gdi32::GetPaletteEntries(ctx, pal, 0, 256, SCRATCH), 256);
            let want: Vec<&str> = PROBE
                .lines()
                .filter(|l| l.starts_with("halftone_") && !l.starts_with("halftone_entries"))
                .flat_map(|l| l.split(' ').skip(1))
                .collect();
            let got: Vec<String> = (0..256u32)
                .map(|i| {
                    let e = ctx.memory.read::<[u8; 4]>(SCRATCH + i * 4);
                    format!("{:02x}{:02x}{:02x}{:02x}", e[0], e[1], e[2], e[3])
                })
                .collect();
            assert_eq!(got, want);

            let dc = WinGCreateDC(ctx);
            let b = WinGCreateHalftoneBrush(ctx, dc, COLORREF::from_rgb(0x12, 0x34, 0x56), 2);
            assert_eq!(!b.is_null() as i64, num("brush", "nonnull"));
            assert_eq!(i64::from(GetObjectType(ctx, b)), num("brush", "type"));
            let color = match gdi32::lock().objects.get(b) {
                Some(gdi32::Object::Brush(br)) => br.0,
                _ => panic!("not a brush"),
            };
            assert_eq!(
                format!("{:06x}", color.as_win32()),
                field("brush", "color"),
                "a solid brush of the colour"
            );
        },
    );
}

// provenance: wine-data dlls/wing32/tests/wing32.c test_WinGGetDIBPointer (LGPL-2.1-or-later)
/// Wine's dlls/wing32/tests/wing32.c test_WinGGetDIBPointer: a 1x1 24-bit DIB from
/// WinGCreateBitmap; WinGGetDIBPointer(NULL, NULL) is NULL, of the bitmap (with or without a
/// BITMAPINFO) not NULL.
#[test]
fn wine_test_get_dib_pointer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wine_test_get_dib_pointer"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = WinGCreateDC(ctx);
            assert!(!dc.is_null(), "WinGCreateDC failed");
            fill(ctx, BI, 44, 0);
            ctx.memory.write::<u32>(BI, 40);
            ctx.memory.write::<i32>(BI + 4, 1);
            ctx.memory.write::<i32>(BI + 8, 1);
            ctx.memory.write::<u16>(BI + 12, 1);
            ctx.memory.write::<u16>(BI + 14, 24);
            let bmp = WinGCreateBitmap(ctx, dc, BI, BITS_OUT);
            assert!(!bmp.is_null(), "WinGCreateBitmap failed");
            assert_eq!(WinGGetDIBPointer(ctx, HBITMAP::null(), 0), 0);
            assert_ne!(WinGGetDIBPointer(ctx, bmp, 0), 0);
            assert_ne!(WinGGetDIBPointer(ctx, bmp, BI), 0);
            assert!(gdi32::DeleteObject(ctx, bmp));
            assert!(gdi32::DeleteDC(ctx, dc));
        },
    );
}
