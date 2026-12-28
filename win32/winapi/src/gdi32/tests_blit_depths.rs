// SPDX-License-Identifier: Apache-2.0
//! StretchBlt and BitBlt into 8-, 16- and 24-bit DIB sections, and the depth of
//! CreateCompatibleBitmap's bitmap (issue 3505). Each case of CASES is recorded under its name in
//! deusex-web's tools/wineprobe/gdi32_blit_depths.wine.txt.
//!
//! "If the color formats of the source and destination device contexts do not match, the
//! BitBlt function converts the source color format to match the destination format."
//! (Microsoft, "BitBlt function".)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC, HGDIOBJ},
};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const BM: u32 = 0x3f_2000;

const SRCCOPY: u32 = 0x00cc_0020;
const SRCINVERT: u32 = 0x0066_0046;
const SRCAND: u32 = 0x0088_00c6;
const MERGECOPY: u32 = 0x00c0_00ca;

/// 0x00RRGGBB. 4 repeats 1; (90, 90, 10) is as far from 6 as from 7.
const TABLE_A: [u32; 8] = [
    0x000000, 0xc82828, 0x28c828, 0x2828c8, 0xc82828, 0xfafafa, 0x783c0a, 0x3c780a,
];
const TABLE_B: [u32; 8] = [
    0xfafafa, 0x000000, 0xc82828, 0x3c780a, 0x783c0a, 0x2828c8, 0x28c828, 0x5a5a0a,
];

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fmt {
    A8,
    B8,
    X555,
    X565,
    X24,
    X32,
}

impl Fmt {
    fn bits(self) -> u32 {
        match self {
            Fmt::A8 | Fmt::B8 => 8,
            Fmt::X555 | Fmt::X565 => 16,
            Fmt::X24 => 24,
            Fmt::X32 => 32,
        }
    }

    fn stride(self, w: u32) -> usize {
        ((w * self.bits()).div_ceil(32) * 4) as usize
    }
}

pub(super) struct Case {
    pub name: &'static str,
    src: Fmt,
    /// Pixel values, top row first.
    px: &'static [u32],
    sw: u32,
    sh: u32,
    dst: Fmt,
    dw: u32,
    dh: u32,
    mode: i32,
    rop: u32,
    /// The destination's bytes before the blit.
    fill: u8,
    /// The destination's pixel bytes after it, top row first.
    rows: &'static [&'static str],
}

/// A blit's arguments.
pub(super) struct Args {
    pub dst: HDC,
    pub src: HDC,
    pub dw: i32,
    pub dh: i32,
    pub sw: i32,
    pub sh: i32,
    pub rop: u32,
}

const C32: &[u32] = &[
    0xee28_28c8,
    0xfafafa,
    0xc82828,
    0x5a5a0a,
    0xff8107,
    0x646464,
];
const C8: &[u32] = &[4, 1, 7, 6, 2, 5];
const C555: &[u32] = &[0x7fff, 0x4210, 0x0421, 0x801f, 0x03e0, 0x7c00];
const C565: &[u32] = &[0xffff, 0x8410, 0x0821, 0x07e0, 0x001f, 0x07ff];
const S32: &[u32] = &[
    0x2828c8, 0xfafafa, 0xc82828, 0x28c828, 0x783c0a, 0x3c780a, 0x000000, 0xfafafa,
];
const S8: &[u32] = &[3, 5, 1, 2, 6, 7, 0, 5];
const G32: &[u32] = &[0x2828c8, 0xfafafa, 0xc82828, 0x28c828];
const G555: &[u32] = &[0x7fff, 0x4210, 0x0421, 0x001f];

/// A BitBlt's case (or a StretchBlt's between equal sizes) of 3x2 pixels.
const fn copy(
    name: &'static str,
    src: Fmt,
    px: &'static [u32],
    dst: Fmt,
    rows: &'static [&'static str],
) -> Case {
    Case {
        name,
        src,
        px,
        sw: 3,
        sh: 2,
        dst,
        dw: 3,
        dh: 2,
        mode: gdi32::COLORONCOLOR,
        rop: SRCCOPY,
        fill: 0xaa,
        rows,
    }
}

/// 4x2 pixels shrunk to 2x2.
const fn shrink(
    name: &'static str,
    src: Fmt,
    px: &'static [u32],
    dst: Fmt,
    mode: i32,
    rows: &'static [&'static str],
) -> Case {
    Case {
        sw: 4,
        dw: 2,
        mode,
        ..copy(name, src, px, dst, rows)
    }
}

/// 2x2 pixels stretched to 4x4.
const fn grow(
    name: &'static str,
    src: Fmt,
    px: &'static [u32],
    dst: Fmt,
    rows: &'static [&'static str],
) -> Case {
    Case {
        sw: 2,
        dw: 4,
        dh: 4,
        ..copy(name, src, px, dst, rows)
    }
}

/// A raster operation over a destination filled with `fill`.
const fn rop(
    name: &'static str,
    dst: Fmt,
    rop: u32,
    fill: u8,
    rows: &'static [&'static str],
) -> Case {
    Case {
        rop,
        fill,
        ..copy(name, Fmt::X32, C32, dst, rows)
    }
}

pub(super) const CASES: &[Case] = &[
    // tools/wineprobe/gdi32_blit_depths.wine.txt, all of them.
    copy("c32_8", Fmt::X32, C32, Fmt::A8, &["03 05 01", "06 01 06"]),
    copy(
        "c32_555",
        Fmt::X32,
        C32,
        Fmt::X555,
        &["b9 14 ff 7f a5 64", "61 2d 00 7e 8c 31"],
    ),
    copy(
        "c32_565",
        Fmt::X32,
        C32,
        Fmt::X565,
        &["59 29 df ff 45 c9", "c1 5a 00 fc 2c 63"],
    ),
    copy(
        "c32_24",
        Fmt::X32,
        C32,
        Fmt::X24,
        &["c8 28 28 fa fa fa 28 28 c8", "0a 5a 5a 07 81 ff 64 64 64"],
    ),
    copy("c24_8", Fmt::X24, C32, Fmt::A8, &["03 05 01", "06 01 06"]),
    copy("c8_8same", Fmt::A8, C8, Fmt::A8, &["04 01 07", "06 02 05"]),
    copy("c8_8other", Fmt::A8, C8, Fmt::B8, &["02 02 03", "04 06 00"]),
    copy(
        "c8_565",
        Fmt::A8,
        C8,
        Fmt::X565,
        &["45 c9 45 c9 c1 3b", "e1 79 45 2e df ff"],
    ),
    copy(
        "c555_555",
        Fmt::X555,
        C555,
        Fmt::X555,
        &["ff 7f 10 42 21 04", "1f 80 e0 03 00 7c"],
    ),
    copy(
        "c555_565",
        Fmt::X555,
        C555,
        Fmt::X565,
        &["ff ff 30 84 41 08", "1f 00 e0 07 00 f8"],
    ),
    copy(
        "c565_555",
        Fmt::X565,
        C565,
        Fmt::X555,
        &["ff 7f 10 42 01 04", "e0 03 1f 00 ff 03"],
    ),
    copy(
        "c565_24",
        Fmt::X565,
        C565,
        Fmt::X24,
        &["ff ff ff 84 82 84 08 04 08", "00 ff 00 ff 00 00 ff ff 00"],
    ),
    shrink(
        "and_8",
        Fmt::X32,
        S32,
        Fmt::A8,
        gdi32::BLACKONWHITE,
        &["01 00", "06 00"],
    ),
    shrink(
        "del_8",
        Fmt::X32,
        S32,
        Fmt::A8,
        gdi32::COLORONCOLOR,
        &["05 02", "07 05"],
    ),
    shrink(
        "or_8",
        Fmt::X32,
        S32,
        Fmt::A8,
        gdi32::WHITEONBLACK,
        &["07 03", "07 05"],
    ),
    shrink(
        "and_8same",
        Fmt::A8,
        S8,
        Fmt::A8,
        gdi32::BLACKONWHITE,
        &["01 00", "06 00"],
    ),
    shrink(
        "or_8same",
        Fmt::A8,
        S8,
        Fmt::A8,
        gdi32::WHITEONBLACK,
        &["07 03", "07 05"],
    ),
    shrink(
        "and_565",
        Fmt::X32,
        S32,
        Fmt::X565,
        gdi32::BLACKONWHITE,
        &["59 29 45 08", "c1 39 00 00"],
    ),
    shrink(
        "or_24",
        Fmt::X32,
        S32,
        Fmt::X24,
        gdi32::WHITEONBLACK,
        &["fa fa fa 28 e8 e8", "0a 7c 7c fa fa fa"],
    ),
    grow(
        "grow_8",
        Fmt::X32,
        G32,
        Fmt::A8,
        &["03 03 05 05", "03 03 05 05", "01 01 02 02", "01 01 02 02"],
    ),
    grow(
        "grow_24",
        Fmt::X555,
        G555,
        Fmt::X24,
        &[
            "ff ff ff ff ff ff 84 84 84 84 84 84",
            "ff ff ff ff ff ff 84 84 84 84 84 84",
            "08 08 08 08 08 08 ff 00 00 ff 00 00",
            "08 08 08 08 08 08 ff 00 00 ff 00 00",
        ],
    ),
    rop("xor_8", Fmt::A8, SRCINVERT, 0x03, &["00 06 02", "05 02 05"]),
    rop(
        "xor_565",
        Fmt::X565,
        SRCINVERT,
        0x5a,
        &["03 73 85 a5 1f 93", "9b 00 5a a6 76 39"],
    ),
    rop(
        "and_24",
        Fmt::X24,
        SRCAND,
        0x5a,
        &["48 08 08 5a 5a 5a 08 08 48", "0a 5a 5a 02 00 5a 40 40 40"],
    ),
    // The brush is (40, 200, 40).
    rop("pat_8", Fmt::A8, MERGECOPY, 0xaa, &["02 00 00", "02 00 02"]),
];

pub(super) fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx.cpu.regs.esp = 0x3e_0000;
    ctx
}

/// A new memory DC with a w x h DIB section of `fmt` selected, and the bits' address.
fn dib(ctx: &mut Context, fmt: Fmt, w: u32, h: u32, top_down: bool) -> (HDC, HGDIOBJ, u32) {
    let height = if top_down { -(h as i32) } else { h as i32 };
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&w.to_le_bytes());
    bi.extend_from_slice(&height.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&(fmt.bits() as u16).to_le_bytes());
    // BI_BITFIELDS for 565.
    bi.extend_from_slice(&u32::from(fmt == Fmt::X565).wrapping_mul(3).to_le_bytes());
    bi.extend_from_slice(&[0; 12]);
    bi.extend_from_slice(&if fmt.bits() == 8 { 8u32 } else { 0 }.to_le_bytes());
    bi.extend_from_slice(&[0; 4]);
    let colors: &[u32] = match fmt {
        Fmt::A8 => &TABLE_A,
        Fmt::B8 => &TABLE_B,
        Fmt::X565 => &[0xf800, 0x07e0, 0x001f],
        _ => &[],
    };
    for c in colors {
        bi.extend_from_slice(&c.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, bmp, ctx.memory.read::<u32>(BITS_OUT))
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Where logical row `y` of `h` is stored.
fn stored(y: usize, h: usize, top_down: bool) -> usize {
    if top_down { y } else { h - 1 - y }
}

/// Runs `case` through `blit`, the source top-down or bottom-up and the destination the other
/// way round, and compares the destination's whole memory, row padding included.
pub(super) fn run_case(
    ctx: &mut Context,
    case: &Case,
    src_top_down: bool,
    blit: fn(&mut Context, &Args) -> bool,
) {
    let (src, src_bmp, sbits) = dib(ctx, case.src, case.sw, case.sh, src_top_down);
    let (dst, dst_bmp, dbits) = dib(ctx, case.dst, case.dw, case.dh, !src_top_down);
    let (sw, sh) = (case.sw as usize, case.sh as usize);
    let size = case.src.bits() as usize / 8;
    for y in 0..sh {
        let row = sbits + (stored(y, sh, src_top_down) * case.src.stride(case.sw)) as u32;
        let bytes: Vec<u8> = case
            .px
            .iter()
            .skip(y * sw)
            .take(sw)
            .flat_map(|v| v.to_le_bytes().into_iter().take(size))
            .collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, row, &bytes));
    }
    let stride = case.dst.stride(case.dw);
    let dh = case.dh as usize;
    assert!(crate::guest::fill(
        &mut ctx.memory,
        dbits,
        stride * dh,
        case.fill
    ));
    let brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(40, 200, 40));
    let old = gdi32::SelectObject(ctx, dst, brush);
    gdi32::SetStretchBltMode(ctx, dst, case.mode);
    let args = Args {
        dst,
        src,
        dw: case.dw as i32,
        dh: case.dh as i32,
        sw: case.sw as i32,
        sh: case.sh as i32,
        rop: case.rop,
    };
    let order = if src_top_down { "tb" } else { "bt" };
    assert!(blit(ctx, &args), "{} {order}", case.name);

    let mut want = vec![case.fill; stride * dh];
    for (y, row) in case.rows.iter().enumerate() {
        let at = stored(y, dh, !src_top_down) * stride;
        for (i, b) in row.split_whitespace().enumerate() {
            if let Some(o) = want.get_mut(at + i) {
                *o = u8::from_str_radix(b, 16).unwrap_or(0);
            }
        }
    }
    let got = crate::guest::bytes(&ctx.memory, dbits, stride * dh)
        .map(hex)
        .unwrap_or_default();
    assert_eq!(got, hex(&want), "{} {order}", case.name);

    gdi32::SelectObject(ctx, dst, old);
    gdi32::DeleteObject(ctx, brush);
    for (dc, bmp) in [(src, src_bmp), (dst, dst_bmp)] {
        gdi32::DeleteDC(ctx, dc);
        gdi32::DeleteObject(ctx, bmp);
    }
}

/// BitBlt between equal sizes, else StretchBlt.
fn blit32(ctx: &mut Context, a: &Args) -> bool {
    if a.dw == a.sw && a.dh == a.sh {
        gdi32::BitBlt(ctx, a.dst, 0, 0, a.dw, a.dh, a.src, 0, 0, a.rop)
    } else {
        gdi32::StretchBlt(ctx, a.dst, 0, 0, a.dw, a.dh, a.src, 0, 0, a.sw, a.sh, a.rop)
    }
}

#[test]
fn blits_into_8_16_and_24_bits() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::blits_into_8_16_and_24_bits"),
        || {
            let mut ctx = setup();
            for case in CASES {
                for src_top_down in [true, false] {
                    run_case(&mut ctx, case, src_top_down, blit32);
                }
            }
        },
    );
}

/// Wine: dlls/gdi32/tests/bitmap.c test_StretchBlt, "StretchBlt and 24 bit DIBs" (3355-3373):
/// 32 bits into a top-down 24-bit DIB section and back.
#[test]
fn wine_test_stretch_blt_24_bit() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wine_test_stretch_blt_24_bit"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (src, _, sbits) = dib(ctx, Fmt::X32, 4, 1, true);
            let (mid, _, _) = dib(ctx, Fmt::X24, 4, 1, true);
            let (dst, _, dbits) = dib(ctx, Fmt::X32, 4, 1, true);
            let input = [0xfeed_faceu32, 0xcafe_d00d, 0x7654_3210, 0xfedc_ba98];
            for (i, v) in (0u32..).zip(input) {
                ctx.memory.write::<u32>(sbits + i * 4, v);
            }
            assert!(gdi32::StretchBlt(
                ctx, mid, 0, 0, 4, 1, src, 0, 0, 4, 1, SRCCOPY
            ));
            assert!(gdi32::StretchBlt(
                ctx, dst, 0, 0, 4, 1, mid, 0, 0, 4, 1, SRCCOPY
            ));
            let got: Vec<u32> = (0..4u32)
                .map(|i| ctx.memory.read::<u32>(dbits + i * 4))
                .collect();
            assert_eq!(got, [0x00ed_face, 0x00fe_d00d, 0x0054_3210, 0x00dc_ba98]);
        },
    );
}

/// GetObject's (bmBitsPixel, bmWidthBytes) of `bmp`, the same offsets in both BITMAPs.
pub(super) fn depth(ctx: &mut Context, bmp: HGDIOBJ) -> (u16, u32) {
    assert_ne!(gdi32::GetObjectW(ctx, bmp, 32, BM), 0);
    (
        ctx.memory.read::<u16>(BM + 18),
        ctx.memory.read::<u32>(BM + 12),
    )
}

/// Microsoft, "CreateCompatibleBitmap function": "when a memory device context is created, it
/// initially has a 1-by-1 monochrome bitmap selected into it. If this memory device context is
/// used in CreateCompatibleBitmap, the bitmap that is created is a monochrome bitmap."
/// Wine: dlls/gdi32/tests/bitmap.c test_CreateBitmap (2780-2803).
#[test]
fn compatible_bitmap_takes_the_depth_of_a_monochrome_memory_dc() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::compatible_bitmap_takes_the_depth_of_a_monochrome_memory_dc"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let screen = crate::user32::GetDC(ctx, crate::user32::HWND::null());
            let mem = gdi32::CreateCompatibleDC(ctx, screen);

            let fresh = gdi32::CreateCompatibleBitmap(ctx, mem, 1, 1);
            assert_eq!(depth(ctx, fresh), (1, 2), "a new memory DC");
            let wide = gdi32::CreateCompatibleBitmap(ctx, mem, 17, 3);
            assert_eq!(depth(ctx, wide), (1, 4), "17 pixels in words");
            let discardable = gdi32::CreateDiscardableBitmap(ctx, mem, 5, 3);
            assert_eq!(depth(ctx, discardable), (1, 2), "discardable");

            let of_screen = gdi32::CreateCompatibleBitmap(ctx, screen, 5, 3);
            assert_eq!(depth(ctx, of_screen), (32, 20), "the screen DC");

            let mono = gdi32::CreateBitmap(ctx, 4, 4, 1, 1, 0);
            gdi32::SelectObject(ctx, mem, mono);
            let of_mono = gdi32::CreateCompatibleBitmap(ctx, mem, 5, 3);
            assert_eq!(depth(ctx, of_mono), (1, 2), "a 1-bit bitmap selected");

            gdi32::SelectObject(ctx, mem, of_screen);
            let of_color = gdi32::CreateCompatibleBitmap(ctx, mem, 5, 3);
            assert_eq!(depth(ctx, of_color), (32, 20), "a colour bitmap selected");
        },
    );
}

/// A memory DC with a DIB section selected: the compatible bitmap is a DIB section of its
/// format (Microsoft, "CreateCompatibleBitmap function"; dib_24_selected and dib_1_selected of
/// tools/wineprobe/gdi32_blit_depths.wine.txt).
#[test]
fn compatible_bitmap_of_a_dib_section_dc_is_a_dib_section() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::compatible_bitmap_of_a_dib_section_dc_is_a_dib_section"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            let (dc, _, bits) = dib(ctx, Fmt::X24, 4, 4, false);
            let like = gdi32::CreateCompatibleBitmap(ctx, dc, 5, 3);
            assert_eq!(depth(ctx, like), (24, 16));
            assert_eq!(gdi32::GetObjectW(ctx, like, 84, BM), 84);
            let new_bits = ctx.memory.read::<u32>(BM + 20);
            assert!(new_bits != 0 && new_bits != bits);

            // 1 bit a pixel: a DIB section too (rows of 4 bytes), not a device bitmap.
            let header = [40u32, 4, 4, 0x0001_0001, 0, 0, 0, 0, 0, 0, 0, 0x00ff_0000];
            for (i, v) in (0u32..).zip(header) {
                ctx.memory.write::<u32>(BI + i * 4, v);
            }
            let mono = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            gdi32::SelectObject(ctx, dc, mono);
            let like = gdi32::CreateCompatibleBitmap(ctx, dc, 5, 3);
            assert_eq!(depth(ctx, like), (1, 4));
            assert_eq!(gdi32::GetObjectW(ctx, like, 84, BM), 84);

            // 8 bits: the colour table is copied.
            let (dc, _, _) = dib(ctx, Fmt::A8, 4, 4, false);
            let like = gdi32::CreateCompatibleBitmap(ctx, dc, 5, 3);
            let other = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, other, like);
            assert_eq!(gdi32::GetDIBColorTable(ctx, other, 0, 8, BITS_OUT), 8);
            let table: Vec<u32> = (0..8u32)
                .map(|i| ctx.memory.read::<u32>(BITS_OUT + i * 4))
                .collect();
            assert_eq!(table, TABLE_A);
        },
    );
}
