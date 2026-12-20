//! SetDIBitsToDevice: Wine's dlls/gdi32/tests/bitmap.c test_SetDIBitsToDevice (lines 5068-5487:
//! scan line ranges of bottom-up and top-down images, the mapped destination point (LAYOUT_RTL's too), a partial
//! colour table, DIB_PAL_COLORS), test_dib_formats' refusals (lines 1010, 1134, 1182, 1236) and
//! test_mono_dibsection's 1-bit DIB sections (lines 1340-1483).
// provenance: wine-data dlls/gdi32/tests/bitmap.c (ported checks: attribution only)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC},
};

const INFO: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const DATA: u32 = 0x3f_2000;
const PAL: u32 = 0x3f_3000;
const FILL: u32 = 0xaaaa_aaaa;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A BITMAPINFOHEADER at INFO: w x h, `bpp` bits, BI_RGB, biClrUsed `clr_used`.
fn header(ctx: &mut Context, w: i32, h: i32, bpp: u16, clr_used: u32) {
    ctx.memory.write::<[u32; 3]>(INFO, [40, w as u32, h as u32]);
    ctx.memory.write::<[u16; 2]>(INFO + 12, [1, bpp]);
    ctx.memory
        .write::<[u32; 6]>(INFO + 16, [0, 0, 0, 0, clr_used, 0]);
}

fn set_height(ctx: &mut Context, h: i32) {
    ctx.memory.write::<i32>(INFO + 8, h);
}

#[allow(clippy::too_many_arguments)]
fn sdtd(
    ctx: &mut Context,
    hdc: HDC,
    (x, y, w, h): (i32, i32, u32, u32),
    (xs, ys): (i32, i32),
    (start, lines): (u32, u32),
    usage: u32,
) -> u32 {
    gdi32::SetDIBitsToDevice(
        ctx,
        hdc,
        x as u32,
        y as u32,
        w,
        h,
        xs as u32,
        ys as u32,
        start,
        lines,
        Ptr::new(DATA),
        Ptr::new(INFO),
        usage,
    )
}

/// The 8x8 32-bit DIB section's 64 pixels against `expect` (None: still 0xaaaaaaaa), then
/// refilled with 0xaa.
fn check(ctx: &mut Context, bits: u32, what: &str, expect: impl Fn(u32) -> Option<u32>) {
    for i in 0..64u32 {
        let got = ctx.memory.read::<u32>(bits + i * 4);
        assert_eq!(got, expect(i).unwrap_or(FILL), "{what}: pixel {i}");
    }
    for i in 0..64u32 {
        ctx.memory.write::<u32>(bits + i * 4, FILL);
    }
}

/// inverted_data[j]: data's rows in reverse order, 8 to a row, of 16 rows.
fn inv(j: u32) -> u32 {
    120 - (j & !7) + (j & 7)
}

#[test]
fn set_dibits_to_device_scan_lines() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_to_device_scan_lines"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            header(ctx, 8, 8, 32, 0);
            let dib = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                Ptr::new(INFO),
                0,
                Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!dib.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            for i in 0..64u32 {
                ctx.memory.write::<u32>(bits + i * 4, FILL);
            }
            gdi32::SelectObject(ctx, hdc, dib);
            for i in 0..128u32 {
                ctx.memory.write::<u32>(DATA + i * 4, i);
            }
            let rgb = 0;
            let range = |lo: u32, hi: u32, off: i64| {
                move |i: u32| (lo..hi).contains(&i).then(|| (i64::from(i) + off) as u32)
            };

            // b-u -> b-u
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (0, 8), rgb), 8);
            check(ctx, bits, "bu 1", range(0, 64, 0));
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (1, 5), rgb), 5);
            check(ctx, bits, "bu 2", range(8, 48, -8));
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 3), (1, 5), rgb), 5);
            check(ctx, bits, "bu 3", range(0, 24, 16));
            set_height(ctx, 16);
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (1, 12), rgb), 7);
            check(ctx, bits, "bu 4", range(8, 64, -8));
            assert_eq!(sdtd(ctx, hdc, (0, 2, 8, 8), (0, 6), (1, 12), rgb), 12);
            check(ctx, bits, "bu 5", range(0, 40, 56));
            assert_eq!(sdtd(ctx, hdc, (0, -4, 8, 8), (0, 3), (1, 12), rgb), 10);
            check(ctx, bits, "bu 6", range(32, 64, -16));
            assert_eq!(sdtd(ctx, hdc, (0, 4, 8, 8), (0, -3), (1, 12), rgb), 4);
            check(ctx, bits, "bu 7", range(0, 32, 0));
            assert_eq!(sdtd(ctx, hdc, (0, 2, 8, 5), (0, -2), (1, 12), rgb), 2);
            check(ctx, bits, "bu 8", range(32, 48, -32));
            set_height(ctx, 5);
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (2, 2), rgb), 2);
            check(ctx, bits, "bu 9", range(16, 32, -16));
            assert_eq!(sdtd(ctx, hdc, (3, 3, 2, 2), (1, 2), (1, 5), rgb), 3);
            check(ctx, bits, "bu 10", |i| {
                [27, 28, 35, 36].contains(&i).then(|| i - 18)
            });
            assert_eq!(sdtd(ctx, hdc, (0, 0, 16, 16), (0, 0), (0, 5), rgb), 5);
            check(ctx, bits, "bu 11", |_| None);
            assert_eq!(sdtd(ctx, hdc, (0, 2, 8, 4), (0, -1), (3, 12), rgb), 0);
            check(ctx, bits, "bu 12", |_| None);

            // The destination point is mapped (lp_to_dp), the size isn't.
            gdi32::SetMapMode(ctx, hdc, 8); // MM_ANISOTROPIC
            gdi32::SetWindowExtEx(ctx, hdc, 3, 3, 0);
            assert_eq!(sdtd(ctx, hdc, (2, 2, 2, 2), (1, 2), (1, 5), rgb), 3);
            check(ctx, bits, "map 1", |i| {
                [41, 42, 49, 50].contains(&i).then(|| i - 32)
            });
            gdi32::SetWindowExtEx(ctx, hdc, -1, -1, 0);
            assert_eq!(sdtd(ctx, hdc, (2, 2, 4, 4), (1, 2), (1, 5), rgb), 4);
            check(ctx, bits, "map 2", |i| {
                [48, 49, 56, 57].contains(&i).then(|| i - 37)
            });
            gdi32::SetMapMode(ctx, hdc, 1); // MM_TEXT

            // LAYOUT_RTL: the mirrored point is the right edge (bitmap.c 5201-5210).
            gdi32::SetLayout(ctx, hdc, 1);
            assert_eq!(sdtd(ctx, hdc, (1, 2, 3, 2), (1, 2), (1, 5), rgb), 3);
            check(ctx, bits, "rtl", |i| {
                [36, 37, 38, 44, 45, 46].contains(&i).then(|| i - 27)
            });
            gdi32::SetLayout(ctx, hdc, 0);

            // t-d -> b-u
            set_height(ctx, -8);
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (0, 8), rgb), 8);
            check(ctx, bits, "td 1", |i| Some(inv(i + 64)));
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (1, 5), rgb), 5);
            check(ctx, bits, "td 2", |i| {
                (8..48).contains(&i).then(|| inv(i + 80))
            });
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 4), (1, 5), rgb), 5);
            check(ctx, bits, "td 3", |i| (i < 16).then(|| inv(i + 112)));
            set_height(ctx, -16);
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (1, 12), rgb), 12);
            check(ctx, bits, "td 4", |i| {
                (8..64).contains(&i).then(|| inv(i + 24))
            });

            // Wine (5306-5310) goes on with a top-down destination.
            header(ctx, 8, -8, 32, 0);
            let td = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                Ptr::new(INFO),
                0,
                Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!td.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            for i in 0..64u32 {
                ctx.memory.write::<u32>(bits + i * 4, FILL);
            }
            gdi32::SelectObject(ctx, hdc, td);

            // A partial colour table: indices past biClrUsed are black.
            header(ctx, 8, -8, 8, 137);
            for i in 0..256u32 {
                let q = [(i as u8), (i * 2) as u8, (255 - i) as u8, 0]; // B, G, R, 0
                ctx.memory.write::<[u8; 4]>(INFO + 40 + i * 4, q);
            }
            for i in 0..64u32 {
                ctx.memory.write::<u8>(DATA + i, (i * 4 + 1) as u8);
            }
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (0, 8), rgb), 8);
            check(ctx, bits, "partial table", |i| {
                let idx = i * 4 + 1;
                Some(if idx >= 137 {
                    0
                } else {
                    (255 - idx) << 16 | ((idx * 2) & 0xff) << 8 | idx
                })
            });

            // DIB_PAL_COLORS: the DC palette's entries (modulo its 137), past biClrUsed black.
            ctx.memory.write::<[u16; 2]>(PAL, [0x300, 137]);
            for i in 0..256u32 {
                let e = [(i * 2) as u8, (255 - i) as u8, i as u8, 0];
                ctx.memory.write::<[u8; 4]>(PAL + 4 + i * 4, e);
            }
            let palette = gdi32::CreatePalette(ctx, PAL);
            assert!(!palette.is_null());
            gdi32::SelectPalette(ctx, hdc, palette, false);
            ctx.memory.write::<u32>(INFO + 32, 221);
            for i in 0..256u32 {
                ctx.memory.write::<u16>(INFO + 40 + i * 2, (255 - i) as u16);
            }
            assert_eq!(sdtd(ctx, hdc, (0, 0, 8, 8), (0, 0), (0, 8), 1), 8);
            check(ctx, bits, "pal colors", |i| {
                let idx = i * 4 + 1;
                let ent = (255 - idx) % 137;
                Some(if idx >= 221 {
                    0
                } else {
                    ((ent * 2) & 0xff) << 16 | (255 - ent) << 8 | ent
                })
            });
        },
    );
}

#[test]
fn set_dibits_to_device_refusals() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_to_device_refusals"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            header(ctx, 2, 2, 32, 0);
            let one =
                |ctx: &mut Context, usage| sdtd(ctx, hdc, (0, 0, 1, 1), (0, 0), (0, 1), usage);
            // test_dib_formats: a 0 bit count (1010).
            header(ctx, 2, 2, 0, 0);
            assert_eq!(one(ctx, 0), 0);
            // Negative width (1134), zero height (1182), DIB_PAL_COLORS + 2 (1236).
            header(ctx, -2, 2, 32, 0);
            assert_eq!(one(ctx, 0), 0);
            header(ctx, 2, 0, 32, 0);
            assert_eq!(one(ctx, 0), 0);
            header(ctx, 2, 2, 32, 0);
            assert_eq!(one(ctx, 3), 0);
            assert_eq!(one(ctx, 0), 1);
            // DIB_PAL_COLORS of a 32-bit image: no table to map (dib.c bitmapinfo_from_user_bitmapinfo
            // sets biClrUsed 0 above 8 bits), so it draws (test_dib_formats' SetDIBitsToDevice, 1010).
            assert_eq!(one(ctx, 1), 1);
            // NULL bits.
            assert_eq!(
                gdi32::SetDIBitsToDevice(
                    ctx,
                    hdc,
                    0,
                    0,
                    1,
                    1,
                    0,
                    0,
                    0,
                    1,
                    Ptr::new(0),
                    Ptr::new(INFO),
                    0
                ),
                0
            );
            // An unknown DC: ERROR_INVALID_HANDLE before the bits and the header are looked at
            // (dlls/gdi32/dc.c SetDIBitsToDevice's get_dc_attr).
            let bad = HDC::from_raw(0xdead_beef);
            crate::kernel32::SetLastError(ctx, 0xdead_beef);
            assert_eq!(
                gdi32::SetDIBitsToDevice(
                    ctx,
                    bad,
                    0,
                    0,
                    1,
                    1,
                    0,
                    0,
                    0,
                    1,
                    Ptr::new(0),
                    Ptr::new(INFO),
                    0
                ),
                0
            );
            assert_eq!(crate::kernel32::GetLastError(ctx), 6);
            header(ctx, 2, 2, 0, 0);
            crate::kernel32::SetLastError(ctx, 0xdead_beef);
            assert_eq!(sdtd(ctx, bad, (0, 0, 1, 1), (0, 0), (0, 1), 0), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), 6);
        },
    );
}

/// test_mono_dibsection: a 10x10 1-bit image through SetDIBitsToDevice into 1-bit DIB sections
/// of either colour order; the first byte of the section's bits.
#[test]
fn set_dibits_to_device_mono_dib_sections() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_to_device_mono_dib_sections"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let set_colors = |ctx: &mut Context, c0: u32, c1: u32| {
                // RGBQUADs: B, G, R, 0 from a 0xRRGGBB.
                ctx.memory.write::<u32>(INFO + 40, c0);
                ctx.memory.write::<u32>(INFO + 44, c1);
            };
            let section = |ctx: &mut Context| {
                let h = gdi32::CreateDIBSection(
                    ctx,
                    HDC::null(),
                    Ptr::new(INFO),
                    0,
                    Ptr::new(BITS_OUT),
                    0,
                    0,
                );
                assert!(!h.is_null());
                (h, ctx.memory.read::<u32>(BITS_OUT))
            };
            for i in 0..40u32 {
                ctx.memory.write::<u8>(DATA + i, 0);
            }
            ctx.memory.write::<u8>(DATA, 0xaa);
            let blit = |ctx: &mut Context| sdtd(ctx, hdc, (0, 0, 10, 10), (0, 0), (0, 10), 0);
            header(ctx, 10, 10, 1, 0);
            // (section colours, image colours, first byte expected).
            let cases = [
                // Inverted section (colour 0 white): an inverted image is copied, a normal one inverted.
                ((0xffffff, 0x000000), (0xffffff, 0x000000), 0xaa),
                ((0xffffff, 0x000000), (0x000000, 0xffffff), 0x55),
                // Normal section.
                ((0x000000, 0xffffff), (0x000000, 0xffffff), 0xaa),
                ((0x000000, 0xffffff), (0xffffff, 0x000000), 0x55),
                // A section of two reds (1458-1483): black is entry 1, white entry 0.
                ((0xff0000, 0xfe0000), (0x000000, 0xffffff), 0x55),
                ((0xff0000, 0xfe0000), (0xffffff, 0x000000), 0xaa),
            ];
            for ((s0, s1), (i0, i1), expect) in cases {
                set_colors(ctx, s0, s1);
                let (h, ds_bits) = section(ctx);
                gdi32::SelectObject(ctx, hdc, h);
                set_colors(ctx, i0, i1);
                assert_eq!(blit(ctx), 10);
                assert_eq!(
                    ctx.memory.read::<u8>(ds_bits),
                    expect,
                    "section {s0:x}/{s1:x}, image {i0:x}/{i1:x}"
                );
            }
            // DIB_PAL_INDICES: the image's table is black/white whatever bmiColors holds
            // (dlls/win32u/dib.c bitmapinfo_from_user_bitmapinfo), so into a normal section the
            // bits are copied even though bmiColors says white/black.
            set_colors(ctx, 0x000000, 0xffffff);
            let (h, ds_bits) = section(ctx);
            gdi32::SelectObject(ctx, hdc, h);
            set_colors(ctx, 0xffffff, 0x000000);
            assert_eq!(sdtd(ctx, hdc, (0, 0, 10, 10), (0, 0), (0, 10), 2), 10);
            assert_eq!(ctx.memory.read::<u8>(ds_bits), 0xaa, "DIB_PAL_INDICES");
        },
    );
}

/// test_SetDIBitsToDevice_RLE8's image: 2, 2, 2, 2, f0, f0, f0, <eol>; 4, 5, 6 (absolute,
/// padded); dx=1 dy=2; five 80s; <eod>.
const RLE8: [u8; 20] = [
    0x04, 0x02, 0x03, 0xf0, 0x00, 0x00, 0x00, 0x03, 0x04, 0x05, 0x06, 0x00, 0x00, 0x02, 0x01, 0x02,
    0x05, 0x80, 0x00, 0x01,
];
const A: u32 = FILL;
const RLE_BOTTOM_UP: [u32; 64] = [
    0x00020202, 0x00020202, 0x00020202, 0x00020202, 0x00f0f0f0, 0x00f0f0f0, 0x00f0f0f0, A,
    0x00040404, 0x00050505, 0x00060606, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, 0x00808080, 0x00808080, 0x00808080, 0x00808080, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A,
];
const RLE_TOP_DOWN: [u32; 64] = [
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, A, A, A, A, //
    A, A, A, A, 0x00808080, 0x00808080, 0x00808080, 0x00808080, //
    A, A, A, A, A, A, A, A, //
    0x00040404, 0x00050505, 0x00060606, A, A, A, A, A, //
    0x00020202, 0x00020202, 0x00020202, 0x00020202, 0x00f0f0f0, 0x00f0f0f0, 0x00f0f0f0, A,
];

/// An 8-bit BI_RLE8 BITMAPINFO at INFO, w x h, biSizeImage sizeof(RLE8), a grey ramp table.
fn rle8_header(ctx: &mut Context, w: i32, h: i32) {
    const BI_RLE8: u32 = 1;
    ctx.memory.write::<[u32; 3]>(INFO, [40, w as u32, h as u32]);
    ctx.memory.write::<[u16; 2]>(INFO + 12, [1, 8]);
    ctx.memory
        .write::<[u32; 6]>(INFO + 16, [BI_RLE8, RLE8.len() as u32, 0, 0, 0, 0]);
    for i in 0..256u32 {
        ctx.memory.write::<u32>(INFO + 40 + i * 4, i * 0x01_0101);
    }
}

/// The 8x8 DIB's pixels against `expect` (None: not checked), then refilled with 0xaa.
fn check_some(ctx: &mut Context, bits: u32, what: &str, expect: impl Fn(u32) -> Option<u32>) {
    for i in 0..64u32 {
        if let Some(e) = expect(i) {
            let got = ctx.memory.read::<u32>(bits + i * 4);
            assert_eq!(got, e, "{what}: pixel {i}");
        }
    }
    for i in 0..64u32 {
        ctx.memory.write::<u32>(bits + i * 4, FILL);
    }
}

/// A new 8x8 32-bit DIB section (`h` 8: bottom-up, -8: top-down), filled with 0xaa, selected
/// into `hdc` (the previous one deleted): its bits.
fn select_dib(ctx: &mut Context, hdc: HDC, h: i32) -> u32 {
    header(ctx, 8, h, 32, 0);
    let dib = gdi32::CreateDIBSection(
        ctx,
        HDC::null(),
        Ptr::new(INFO),
        0,
        Ptr::new(BITS_OUT),
        0,
        0,
    );
    assert!(!dib.is_null());
    let bits = ctx.memory.read::<u32>(BITS_OUT);
    for i in 0..64u32 {
        ctx.memory.write::<u32>(bits + i * 4, FILL);
    }
    let old = gdi32::SelectObject(ctx, hdc, dib);
    gdi32::DeleteObject(ctx, old);
    bits
}

/// test_SetDIBitsToDevice_RLE8 (bitmap.c 5488-5701): the image decodes to x_src + cx by
/// y_src + cy whatever biWidth/biHeight say, StartScan and cLines are ignored unless cLines is
/// 0, pixels the runs skip stay, the answer is biHeight; a top-down RLE image is
/// ERROR_INVALID_PARAMETER.
#[test]
fn set_dibits_to_device_rle8() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_to_device_rle8"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let bits = select_dib(ctx, hdc, 8);
            assert!(crate::guest::write_bytes(&mut ctx.memory, DATA, &RLE8));
            rle8_header(ctx, 8, 8);
            let bu = |i: u32| RLE_BOTTOM_UP[i as usize];
            let td = |i: u32| RLE_TOP_DOWN[i as usize];
            let full = (0, 0, 8, 8);

            for (start, lines) in [(0, 8), (1, 8), (1, 1)] {
                let r = sdtd(ctx, hdc, full, (0, 0), (start, lines), 0);
                assert_eq!(r, 8, "{start},{lines}");
                check_some(ctx, bits, "5543", |i| Some(bu(i)));
            }
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (1, 0), 0), 0);
            check_some(ctx, bits, "5559", |_| Some(FILL));

            ctx.memory.write::<i32>(INFO + 4, 2);
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, 8), 0), 8);
            check_some(ctx, bits, "5569", |i| (i % 8 < 2).then(|| bu(i)));

            ctx.memory.write::<i32>(INFO + 4, 8);
            set_height(ctx, 2);
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, 8), 0), 2);
            check_some(ctx, bits, "5577", |i| (i < 16).then(|| bu(i)));

            set_height(ctx, 9);
            for lines in [8, 9] {
                assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, lines), 0), 9);
                check_some(ctx, bits, "5583", |i| Some(bu(i)));
            }
            set_height(ctx, 8);
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (1, 9), 0), 8);
            check_some(ctx, bits, "5594", |i| Some(bu(i)));

            assert_eq!(sdtd(ctx, hdc, (0, 3, 8, 8), (0, 0), (0, 8), 0), 8);
            check_some(ctx, bits, "5599", |i| {
                Some(if i < 40 { bu(i + 24) } else { FILL })
            });

            assert_eq!(sdtd(ctx, hdc, (0, 3, 4, 4), (0, 0), (0, 8), 0), 8);
            check_some(ctx, bits, "5605", |i| {
                Some(if !(8..40).contains(&i) || i & 4 != 0 {
                    FILL
                } else {
                    bu(i - 8)
                })
            });
            assert_eq!(sdtd(ctx, hdc, (3, 3, 8, 4), (0, 0), (0, 8), 0), 8);
            check_some(ctx, bits, "5614", |i| {
                Some(if !(8..40).contains(&i) || i & 7 < 3 {
                    FILL
                } else {
                    bu(i - 11)
                })
            });
            assert_eq!(sdtd(ctx, hdc, (2, 3, 8, 4), (2, 0), (0, 8), 0), 8);
            check_some(ctx, bits, "5623", |i| {
                Some(if !(8..40).contains(&i) || i & 7 < 2 {
                    FILL
                } else {
                    bu(i - 8)
                })
            });

            ctx.memory.write::<i32>(INFO + 4, 37);
            set_height(ctx, 37);
            assert_eq!(sdtd(ctx, hdc, (-2, 1, 10, 5), (2, -1), (12, 24), 0), 37);
            check_some(ctx, bits, "5634", |i| {
                Some(if i < 24 || (i != 52 && i & 4 != 0) {
                    FILL
                } else if i == 52 {
                    0x0080_8080
                } else {
                    bu(i - 20)
                })
            });

            // Top-down compressed DIBs are invalid.
            ctx.memory.write::<i32>(INFO + 4, 8);
            set_height(ctx, -8);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, 8), 0), 0);
            assert_eq!(crate::kernel32::last_error(), 87);

            // A top-down destination.
            let bits = select_dib(ctx, hdc, -8);
            rle8_header(ctx, 8, 8);
            for lines in [8, 9] {
                assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, lines), 0), 8);
                check_some(ctx, bits, "5666", |i| Some(td(i)));
            }
            set_height(ctx, 4);
            assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, 8), 0), 4);
            check_some(ctx, bits, "5677", |i| Some(td(i)));
            set_height(ctx, 9);
            for lines in [8, 9] {
                assert_eq!(sdtd(ctx, hdc, full, (0, 0), (0, lines), 0), 9);
                check_some(ctx, bits, "5682", |i| Some(td(i)));
            }
            assert_eq!(sdtd(ctx, hdc, (2, 3, 8, 6), (2, 2), (0, 8), 0), 9);
            check_some(ctx, bits, "5692", |i| {
                Some(if i < 24 { FILL } else { td(i - 24) })
            });

            ctx.memory.write::<i32>(INFO + 4, 37);
            set_height(ctx, 37);
            assert_eq!(sdtd(ctx, hdc, (-2, 1, 10, 5), (2, -1), (12, 24), 0), 37);
            check_some(ctx, bits, "5698", |i| {
                Some(if i >= 40 || (i != 12 && i & 4 != 0) {
                    FILL
                } else if i == 12 {
                    0x0080_8080
                } else {
                    td(i + 28)
                })
            });
        },
    );
}

/// An RLE image whose decoded size (x_src + cx by y_src + cy) passes 0x400_0000 pixels: Wine
/// callocs it (dlls/win32u/dib.c build_rle_bitmap; a failed calloc is 0); we refuse past the
/// cap with 0 and log the refusal through faked! instead of failing silently.
#[test]
fn set_dibits_to_device_rle_too_big_is_faked() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::set_dibits_to_device_rle_too_big_is_faked"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let _bits = select_dib(ctx, hdc, 8);
            assert!(crate::guest::write_bytes(&mut ctx.memory, DATA, &RLE8));
            rle8_header(ctx, 8, 8);
            let r = sdtd(ctx, hdc, (0, 0, 0x2001, 0x2001), (0, 0), (0, 8), 0);
            assert_eq!(r, 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, n)| *area == "gdi32"
                        && what.contains("RLE image larger than")
                        && *n > 0),
                "no faked! line for the refused RLE image"
            );
        },
    );
}
