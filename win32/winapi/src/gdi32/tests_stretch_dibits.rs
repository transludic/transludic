//! StretchDIBits (bitmap.rs), expected values recorded under Wine 12 by
//! tools/wineprobe/gdi32_stretchdibits.c (deusex-web; output gdi32_stretchdibits.wine.txt): the
//! return values of Wine's dlls/gdi32/tests/dib.c draw_graphics StretchDIBits block (from
//! its checks at lines 2602-2628, offsets scaled to a 16x16 destination), the pixels a SRCCOPY
//! draws (copy, stretch, BLACKONWHITE shrink, 1-high destination, destination off the bitmap,
//! source partly off the image, mirrored, viewport origin, 8- and 24-bit sources), and the
//! refusals with their GetLastError.
//!
//! Destination: a 16x16 top-down 32-bit DIB section, cleared before each case. Source pixel at
//! stored row r, column x: 0x00010000 * (r + 1) + x + 1 (32-bit); index r * 4 + x + 1 into a
//! table of (blue index, green 0x10, red 0x20) (8-bit); blue x + 1, red r + 1 (24-bit). Pixels
//! are compared as Wine printed them: the destination's non-zero pixels, "index:value," with
//! index = y * 16 + x.

use runtime::Context;

use crate::{Ptr, gdi32, kernel32};

const BUF: u32 = 0x3f_0000;
const INFO: u32 = BUF + 0x1000;
const BITS: u32 = BUF + 0x2000;
const SRCCOPY: u32 = 0x00cc_0020;
const SRCAND: u32 = 0x0088_00c6;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A memory DC with a 16x16 top-down 32-bit DIB section selected; its bits.
fn dest(ctx: &mut Context) -> (gdi32::HDC, u32) {
    let mut bi = Vec::new();
    for v in [40u32, 16, (-16i32) as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x800), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    let bits = ctx.memory.read::<u32>(BUF + 0x800);
    assert_ne!(bits, 0);
    (dc, bits)
}

/// The source header at INFO: (width, height, bpp, compression); an 8-bit one gets the probe's
/// 256-entry table.
fn header(ctx: &mut Context, (w, h, bpp, compression): (i32, i32, u16, u32)) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    for v in [compression, 0, 0, 0, 0, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    for i in 0..256u32 {
        bi.extend_from_slice(&(0x0020_1000 | i).to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, INFO, &bi));
}

#[derive(Clone, Copy)]
enum Bits {
    S32,
    S8,
    S24,
    Null,
}

/// The source pixels at BITS; their address (0 for Null).
fn bits(ctx: &mut Context, kind: Bits) -> u32 {
    let mut b = Vec::new();
    for r in 0..4u32 {
        for x in 0..4u32 {
            match kind {
                Bits::S32 => b.extend_from_slice(&(0x0001_0000 * (r + 1) + x + 1).to_le_bytes()),
                Bits::S8 => b.push((r * 4 + x + 1) as u8),
                Bits::S24 => b.extend_from_slice(&[(x + 1) as u8, 0, (r + 1) as u8]),
                Bits::Null => {}
            }
        }
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BITS, &b));
    if matches!(kind, Bits::Null) { 0 } else { BITS }
}

/// The destination's non-zero pixels as the probe prints them.
fn pixels(ctx: &Context, dst: u32) -> String {
    let mut s = String::new();
    for i in 0..256u32 {
        let v = ctx.memory.read::<u32>(dst + i * 4);
        if v != 0 {
            s.push_str(&format!("{i}:{v:08x},"));
        }
    }
    s
}

struct Case {
    name: &'static str,
    header: (i32, i32, u16, u32),
    dst: (i32, i32, i32, i32),
    src: (i32, i32, i32, i32),
    bits: Bits,
    usage: u32,
    rop: u32,
    /// Wine's return value, GetLastError (0xdead: unchanged) and pixels.
    expect: (i32, u32, &'static str),
}

/// One case: the destination cleared, the last error 0xdead, then StretchDIBits; (ret, last
/// error, pixels).
fn run(ctx: &mut Context, dc: gdi32::HDC, dst_bits: u32, c: &Case) -> (i32, u32, String) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        dst_bits,
        &[0; 1024]
    ));
    header(ctx, c.header);
    let src_bits = bits(ctx, c.bits);
    kernel32::set_last_error(0xdead);
    let (d, s) = (c.dst, c.src);
    let ret = gdi32::StretchDIBits(
        ctx, dc, d.0, d.1, d.2, d.3, s.0, s.1, s.2, s.3, src_bits, INFO, c.usage, c.rop,
    );
    (ret, kernel32::last_error(), pixels(ctx, dst_bits))
}

#[test]
fn stretch_dibits_matches_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stretch_dibits_matches_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, dst_bits) = dest(ctx);
            let cases = [
                Case {
                    name: "bu_copy",
                    header: (4, 4, 32, 0),
                    dst: (1, 1, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "17:00040001,18:00040002,19:00040003,20:00040004,33:00030001,34:00030002,35:00030003,36:00030004,49:00020001,50:00020002,51:00020003,52:00020004,65:00010001,66:00010002,67:00010003,68:00010004,",
                    ),
                },
                Case {
                    name: "bu_and",
                    header: (4, 4, 32, 0),
                    dst: (1, 1, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (4, 57005, ""),
                },
                Case {
                    name: "bu_copy_sub",
                    header: (4, 4, 32, 0),
                    dst: (1, 1, 3, 3),
                    src: (1, 1, 3, 3),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "17:00040002,18:00040003,19:00040004,33:00030002,34:00030003,35:00030004,49:00020002,50:00020003,51:00020004,",
                    ),
                },
                Case {
                    name: "bu_and_sub",
                    header: (4, 4, 32, 0),
                    dst: (1, 1, 3, 3),
                    src: (1, 1, 3, 3),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (4, 57005, ""),
                },
                Case {
                    name: "bu_copy_mirror",
                    header: (4, 4, 32, 0),
                    dst: (5, 5, -2, -2),
                    src: (2, 3, -2, -2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "68:00020002,69:00020003,84:00010002,85:00010003,"),
                },
                Case {
                    name: "bu_and_mirror",
                    header: (4, 4, 32, 0),
                    dst: (5, 5, -2, -2),
                    src: (2, 3, -2, -2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (4, 57005, ""),
                },
                Case {
                    name: "td_copy",
                    header: (4, -4, 32, 0),
                    dst: (1, 1, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "17:00010001,18:00010002,19:00010003,20:00010004,33:00020001,34:00020002,35:00020003,36:00020004,49:00030001,50:00030002,51:00030003,52:00030004,65:00040001,66:00040002,67:00040003,68:00040004,",
                    ),
                },
                Case {
                    name: "td_and",
                    header: (4, -4, 32, 0),
                    dst: (1, 1, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (-4, 57005, ""),
                },
                Case {
                    name: "td_copy_sub",
                    header: (4, -4, 32, 0),
                    dst: (1, 1, 3, 3),
                    src: (1, 1, 3, 3),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "17:00010002,18:00010003,19:00010004,33:00020002,34:00020003,35:00020004,49:00030002,50:00030003,51:00030004,",
                    ),
                },
                Case {
                    name: "td_and_sub",
                    header: (4, -4, 32, 0),
                    dst: (1, 1, 3, 3),
                    src: (1, 1, 3, 3),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (-4, 57005, ""),
                },
                Case {
                    name: "td_copy_mirror",
                    header: (4, -4, 32, 0),
                    dst: (5, 5, -2, -2),
                    src: (2, 3, -2, -2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "68:00030002,69:00030003,84:00040002,85:00040003,"),
                },
                Case {
                    name: "td_and_mirror",
                    header: (4, -4, 32, 0),
                    dst: (5, 5, -2, -2),
                    src: (2, 3, -2, -2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCAND,
                    expect: (-4, 57005, ""),
                },
                Case {
                    name: "bu_stretch",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 8, 8),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "0:00040001,1:00040001,2:00040002,3:00040002,4:00040003,5:00040003,6:00040004,7:00040004,16:00040001,17:00040001,18:00040002,19:00040002,20:00040003,21:00040003,22:00040004,23:00040004,32:00030001,33:00030001,34:00030002,35:00030002,36:00030003,37:00030003,38:00030004,39:00030004,48:00030001,49:00030001,50:00030002,51:00030002,52:00030003,53:00030003,54:00030004,55:00030004,64:00020001,65:00020001,66:00020002,67:00020002,68:00020003,69:00020003,70:00020004,71:00020004,80:00020001,81:00020001,82:00020002,83:00020002,84:00020003,85:00020003,86:00020004,87:00020004,96:00010001,97:00010001,98:00010002,99:00010002,100:00010003,101:00010003,102:00010004,103:00010004,112:00010001,113:00010001,114:00010002,115:00010002,116:00010003,117:00010003,118:00010004,119:00010004,",
                    ),
                },
                Case {
                    name: "bu_shrink",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 2, 2),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, ""),
                },
                Case {
                    name: "bu_corner",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 2, 2),
                    src: (0, 0, 2, 2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00020001,1:00020002,16:00010001,17:00010002,"),
                },
                Case {
                    name: "bu_corner_y1",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 2, 2),
                    src: (0, 1, 2, 2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00030001,1:00030002,16:00020001,17:00020002,"),
                },
                Case {
                    name: "bu_one_high",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 1),
                    src: (0, 0, 4, 3),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00000001,1:00000002,2:00000003,3:00000004,"),
                },
                Case {
                    name: "bu_one_high_origin",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 1),
                    src: (0, 0, 4, 1),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00010001,1:00010002,2:00010003,3:00010004,"),
                },
                Case {
                    name: "bu_dst_off",
                    header: (4, 4, 32, 0),
                    dst: (-2, -2, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00020003,1:00020004,16:00010003,17:00010004,"),
                },
                Case {
                    name: "bu_dst_far",
                    header: (4, 4, 32, 0),
                    dst: (20, 20, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, ""),
                },
                Case {
                    name: "bu_src_off",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 4),
                    src: (10, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (0, 57005, ""),
                },
                Case {
                    name: "bu_src_part",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 4),
                    src: (2, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "0:00040003,1:00040004,16:00030003,17:00030004,32:00020003,33:00020004,48:00010003,49:00010004,",
                    ),
                },
                Case {
                    name: "bu_mirror_x",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, -4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00040001,16:00030001,32:00020001,48:00010001,"),
                },
                Case {
                    name: "td_corner",
                    header: (4, -4, 32, 0),
                    dst: (0, 0, 2, 2),
                    src: (0, 0, 2, 2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00010001,1:00010002,16:00020001,17:00020002,"),
                },
                Case {
                    name: "td_corner_y1",
                    header: (4, -4, 32, 0),
                    dst: (0, 0, 2, 2),
                    src: (0, 1, 2, 2),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (4, 57005, "0:00020001,1:00020002,16:00030001,17:00030002,"),
                },
                Case {
                    name: "td_stretch",
                    header: (4, -4, 32, 0),
                    dst: (0, 0, 8, 8),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "0:00010001,1:00010001,2:00010002,3:00010002,4:00010003,5:00010003,6:00010004,7:00010004,16:00010001,17:00010001,18:00010002,19:00010002,20:00010003,21:00010003,22:00010004,23:00010004,32:00020001,33:00020001,34:00020002,35:00020002,36:00020003,37:00020003,38:00020004,39:00020004,48:00020001,49:00020001,50:00020002,51:00020002,52:00020003,53:00020003,54:00020004,55:00020004,64:00030001,65:00030001,66:00030002,67:00030002,68:00030003,69:00030003,70:00030004,71:00030004,80:00030001,81:00030001,82:00030002,83:00030002,84:00030003,85:00030003,86:00030004,87:00030004,96:00040001,97:00040001,98:00040002,99:00040002,100:00040003,101:00040003,102:00040004,103:00040004,112:00040001,113:00040001,114:00040002,115:00040002,116:00040003,117:00040003,118:00040004,119:00040004,",
                    ),
                },
                Case {
                    name: "bu8_copy",
                    header: (4, 4, 8, 0),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S8,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "0:0020100d,1:0020100e,2:0020100f,3:00201010,16:00201009,17:0020100a,18:0020100b,19:0020100c,32:00201005,33:00201006,34:00201007,35:00201008,48:00201001,49:00201002,50:00201003,51:00201004,",
                    ),
                },
                Case {
                    name: "td24_copy",
                    header: (4, -4, 24, 0),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S24,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (
                        4,
                        57005,
                        "0:00010001,1:00010002,2:00010003,3:00010004,16:00020001,17:00020002,18:00020003,19:00020004,32:00030001,33:00030002,34:00030003,35:00030004,48:00040001,49:00040002,50:00040003,51:00040004,",
                    ),
                },
                Case {
                    name: "null_bits",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::Null,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (0, 57005, ""),
                },
                Case {
                    name: "bad_use",
                    header: (4, 4, 32, 0),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 3,
                    rop: SRCCOPY,
                    expect: (0, 87, ""),
                },
                Case {
                    name: "zero_width",
                    header: (0, 4, 32, 0),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (0, 87, ""),
                },
                Case {
                    name: "rle_32bpp",
                    header: (4, 4, 32, 1),
                    dst: (0, 0, 4, 4),
                    src: (0, 0, 4, 4),
                    bits: Bits::S32,
                    usage: 0,
                    rop: SRCCOPY,
                    expect: (0, 87, ""),
                },
            ];
            for c in &cases {
                let (ret, err, px) = run(ctx, dc, dst_bits, c);
                let (e_ret, e_err, e_px) = c.expect;
                assert_eq!(ret, e_ret, "{}: return value", c.name);
                assert_eq!(err, e_err, "{}: last error", c.name);
                assert_eq!(px, e_px, "{}: pixels", c.name);
            }
            let faked = crate::faked::snapshot();
            assert!(
                !faked
                    .iter()
                    .any(|(_, _, w, _)| w.starts_with("StretchDIBits other than")),
                "ROP3 StretchDIBits into a 32-bit bitmap is drawn, not faked"
            );

            // A viewport origin moves the destination (lp_to_dp).
            gdi32::SetViewportOrgEx(ctx, dc, 3, 2, 0);
            let c = Case {
                name: "bu_viewport",
                header: (4, 4, 32, 0),
                dst: (0, 0, 4, 4),
                src: (0, 0, 4, 4),
                bits: Bits::S32,
                usage: 0,
                rop: SRCCOPY,
                expect: (
                    4,
                    57005,
                    "35:00040001,36:00040002,37:00040003,38:00040004,51:00030001,52:00030002,53:00030003,54:00030004,67:00020001,68:00020002,69:00020003,70:00020004,83:00010001,84:00010002,85:00010003,86:00010004,",
                ),
            };
            let (ret, err, px) = run(ctx, dc, dst_bits, &c);
            assert_eq!((ret, err, px.as_str()), c.expect, "bu_viewport");
            gdi32::SetViewportOrgEx(ctx, dc, 0, 0, 0);

            // A header size that is neither a BITMAPCOREHEADER's nor a BITMAPINFOHEADER's.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                dst_bits,
                &[0; 1024]
            ));
            header(ctx, (4, 4, 32, 0));
            ctx.memory.write::<u32>(INFO, 20);
            kernel32::set_last_error(0xdead);
            let ret = gdi32::StretchDIBits(ctx, dc, 0, 0, 4, 4, 0, 0, 4, 4, BITS, INFO, 0, SRCCOPY);
            assert_eq!(
                (ret, kernel32::last_error(), pixels(ctx, dst_bits).as_str()),
                (0, 87, ""),
                "bad_size"
            );

            // An unknown DC.
            header(ctx, (4, 4, 32, 0));
            kernel32::set_last_error(0xdead);
            let ret = gdi32::StretchDIBits(
                ctx,
                gdi32::HDC::from_raw(0x1234),
                0,
                0,
                4,
                4,
                0,
                0,
                4,
                4,
                BITS,
                INFO,
                0,
                SRCCOPY,
            );
            assert_eq!((ret, kernel32::last_error()), (0, 6), "bad_dc");
        },
    );
}

#[test]
fn stretch_dibits_respects_clip_region_for_srccopy_and_rop3() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::stretch_dibits_respects_clip_region_for_srccopy_and_rop3"
        ),
        || {
            const SRCPAINT: u32 = 0x00ee_0086;
            const SRCINVERT: u32 = 0x0066_0046;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, dst_bits) = dest(ctx);

            // Clip to [2, 4) x [2, 4) in the 16x16 destination.
            let rgn = gdi32::CreateRectRgn(ctx, 2, 2, 4, 4);
            assert_ne!(gdi32::SelectClipRgn(ctx, dc, rgn), 0);

            header(ctx, (4, -4, 32, 0));
            let src_bits = bits(ctx, Bits::S32);

            // 1) SRCCOPY into [1, 5) x [1, 5): only pixels inside [2, 4) x [2, 4) are written.
            let sentinel = 0x00aa_55aa_u32;
            let init: Vec<u8> = (0..256).flat_map(|_| sentinel.to_le_bytes()).collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &init));
            let ret =
                gdi32::StretchDIBits(ctx, dc, 1, 1, 4, 4, 0, 0, 4, 4, src_bits, INFO, 0, SRCCOPY);
            assert_eq!(ret, 4);
            for y in 0..6u32 {
                for x in 0..6u32 {
                    let px = ctx.memory.read::<u32>(dst_bits + (y * 16 + x) * 4);
                    if (2..4).contains(&x) && (2..4).contains(&y) {
                        let expected = 0x0001_0000 * y + x;
                        assert_eq!(px, expected, "SRCCOPY inside clip ({x},{y})");
                    } else {
                        assert_eq!(px, sentinel, "SRCCOPY outside clip ({x},{y})");
                    }
                }
            }

            // 2) Non-SRCCOPY ROPs (SRCPAINT and SRCINVERT): pixels outside clip stay untouched.
            for rop in [SRCPAINT, SRCINVERT] {
                assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &init));
                let ret =
                    gdi32::StretchDIBits(ctx, dc, 1, 1, 4, 4, 0, 0, 4, 4, src_bits, INFO, 0, rop);
                assert_eq!(ret, -4);
                for y in 0..6u32 {
                    for x in 0..6u32 {
                        let px = ctx.memory.read::<u32>(dst_bits + (y * 16 + x) * 4);
                        if (2..4).contains(&x) && (2..4).contains(&y) {
                            let src_px = 0x0001_0000 * y + x;
                            let expected = if rop == SRCPAINT {
                                sentinel | src_px
                            } else {
                                sentinel ^ src_px
                            };
                            assert_eq!(px, expected, "rop={rop:#x} inside clip ({x},{y})");
                        } else {
                            assert_eq!(px, sentinel, "rop={rop:#x} outside clip ({x},{y})");
                        }
                    }
                }
            }

            let faked = crate::faked::snapshot();
            assert!(
                !faked
                    .iter()
                    .any(|(_, _, w, _)| w.contains("StretchDIBits on a DC with a clip region")),
                "clip region should no longer be logged as unclipped"
            );

            gdi32::DeleteObject(ctx, rgn);
        },
    );
}
