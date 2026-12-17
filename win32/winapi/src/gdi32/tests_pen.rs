//! Pens' LOGPEN / EXTLOGPEN, CreatePenIndirect and ExtCreatePen. Ported from Wine's
//! dlls/gdi32/tests/pen.c test_logpen (cosmetic pens: CreatePenIndirect, CreatePen and
//! ExtCreatePen, lines 96-310); expected values are that test's.

use crate::gdi32::{self, COLORREF, GetStockObjectArg, HGDIOBJ};

const OBJ_PEN: u32 = 1;
const OBJ_EXTPEN: u32 = 11;
const PS_SOLID: u32 = 0;
const PS_NULL: u32 = 5;
const PS_INSIDEFRAME: u32 = 6;
const PS_USERSTYLE: u32 = 7;
const PS_ALTERNATE: u32 = 8;
const PS_GEOMETRIC: u32 = 0x1_0000;
const BS_SOLID: u32 = 0;
const HS_CROSS: u32 = 4;
const ERROR_INVALID_PARAMETER: u32 = 87;
/// sizeof(LOGPEN), sizeof(EXTLOGPEN) and offsetof(EXTLOGPEN, elpStyleEntry) on 32-bit Windows.
const LOGPEN: u32 = 16;
const EXTLOGPEN: u32 = 28;
const ELP_HEAD: u32 = 24;

const BUF: u32 = 0x20_0000;
const LB: u32 = 0x20_1000;
const USER_STYLE: u32 = 0x20_1100;

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

/// pen.c's table: style, width, colour, and the style, width and colour GetObject answers.
const PENS: [(u32, i32, u32, u32, u32, u32); 11] = [
    (
        PS_SOLID,
        -123,
        rgb(0x12, 0x34, 0x56),
        PS_SOLID,
        123,
        rgb(0x12, 0x34, 0x56),
    ),
    (
        PS_SOLID,
        0,
        rgb(0x12, 0x34, 0x56),
        PS_SOLID,
        0,
        rgb(0x12, 0x34, 0x56),
    ),
    (
        PS_SOLID,
        123,
        rgb(0x12, 0x34, 0x56),
        PS_SOLID,
        123,
        rgb(0x12, 0x34, 0x56),
    ),
    (1, 123, rgb(0x12, 0x34, 0x56), 1, 123, rgb(0x12, 0x34, 0x56)),
    (2, 123, rgb(0x12, 0x34, 0x56), 2, 123, rgb(0x12, 0x34, 0x56)),
    (3, 123, rgb(0x12, 0x34, 0x56), 3, 123, rgb(0x12, 0x34, 0x56)),
    (4, 123, rgb(0x12, 0x34, 0x56), 4, 123, rgb(0x12, 0x34, 0x56)),
    (PS_NULL, -123, rgb(0x12, 0x34, 0x56), PS_NULL, 1, 0),
    (
        PS_INSIDEFRAME,
        123,
        rgb(0x12, 0x34, 0x56),
        PS_INSIDEFRAME,
        123,
        rgb(0x12, 0x34, 0x56),
    ),
    (
        PS_USERSTYLE,
        123,
        rgb(0x12, 0x34, 0x56),
        PS_SOLID,
        123,
        rgb(0x12, 0x34, 0x56),
    ),
    (
        PS_ALTERNATE,
        123,
        rgb(0x12, 0x34, 0x56),
        PS_SOLID,
        123,
        rgb(0x12, 0x34, 0x56),
    ),
];

fn words(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4 * n).expect("readable");
    b.chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn put(ctx: &mut runtime::Context, addr: u32, w: &[u32]) {
    let v: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &v));
}

fn fill_b0(ctx: &mut runtime::Context) {
    assert!(crate::guest::fill(&mut ctx.memory, BUF, 128, 0xb0));
}

fn get_object(ctx: &mut runtime::Context, h: HGDIOBJ, n: i32, out: u32) -> u32 {
    gdi32::GetObjectW(ctx, h, n, out)
}

#[test]
fn logpen_cosmetic_pens() {
    crate::test_util::in_own_process(concat!(module_path!(), "::logpen_cosmetic_pens"), || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let ctx = &mut ctx;
        let null_pen = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::NULL_PEN));
        for (i, &(style, width, color, ret_style, ret_width, ret_color)) in PENS.iter().enumerate()
        {
            let lp = |ctx: &runtime::Context| words(ctx, BUF, 4);
            let want = [ret_style, ret_width, 0, ret_color];

            // CreatePenIndirect (pen.c 96-112).
            put(ctx, LB, &[style, width as u32, 11, color]);
            let h = gdi32::CreatePenIndirect(ctx, LB);
            assert!(!h.is_null(), "{i}");
            assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_PEN, "{i}");
            fill_b0(ctx);
            assert_eq!(get_object(ctx, h, LOGPEN as i32, BUF), LOGPEN, "{i}");
            assert_eq!(lp(ctx), want, "{i}");
            gdi32::DeleteObject(ctx, h);

            // CreatePen (pen.c 116-182).
            let h = gdi32::CreatePen(ctx, style, width, COLORREF(color));
            assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_PEN, "{i}");
            assert_eq!(get_object(ctx, h, 0, 0), LOGPEN, "{i}");
            fill_b0(ctx);
            assert_eq!(get_object(ctx, h, 4, BUF), 0, "{i}");
            assert_eq!(get_object(ctx, h, LOGPEN as i32 * 4, BUF), LOGPEN, "{i}");
            assert_eq!(get_object(ctx, h, EXTLOGPEN as i32 * 2, BUF), LOGPEN, "{i}");
            fill_b0(ctx);
            assert_eq!(get_object(ctx, h, LOGPEN as i32, BUF), LOGPEN, "{i}");
            assert_eq!(lp(ctx), want, "{i}");
            fill_b0(ctx);
            let size = get_object(ctx, h, EXTLOGPEN as i32, BUF);
            if style == PS_NULL {
                assert_eq!(h, null_pen, "{i}");
                assert_eq!(size, EXTLOGPEN, "{i}");
                // elpPenStyle, elpWidth 0, elpBrushStyle, elpColor, elpHatch, elpNumEntries.
                assert_eq!(
                    words(ctx, BUF, 6),
                    [ret_style, 0, BS_SOLID, ret_color, 0, 0],
                    "{i}"
                );
            } else {
                assert_eq!(size, LOGPEN, "{i}");
                assert_eq!(lp(ctx), want, "{i}");
            }
            gdi32::DeleteObject(ctx, h);

            // Cosmetic pens from ExtCreatePen (pen.c 185-310).
            put(ctx, LB, &[BS_SOLID, color, HS_CROSS]);
            put(ctx, USER_STYLE, &[0xabc, 0xdef]);
            let mut h = gdi32::ExtCreatePen(ctx, style, width as u32, LB, 2, USER_STYLE);
            if style != PS_USERSTYLE {
                assert!(h.is_null(), "{i}");
                assert_eq!(
                    crate::kernel32::GetLastError(ctx),
                    ERROR_INVALID_PARAMETER,
                    "{i}"
                );
                h = gdi32::ExtCreatePen(ctx, style, width as u32, LB, 0, 0);
                if style != PS_NULL {
                    assert!(h.is_null(), "{i}");
                    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
                    h = gdi32::ExtCreatePen(ctx, style, 1, LB, 0, 0);
                }
            } else {
                assert!(h.is_null(), "{i}");
                assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
                h = gdi32::ExtCreatePen(ctx, style, 1, LB, 2, USER_STYLE);
            }
            if style == PS_INSIDEFRAME || style > PS_ALTERNATE {
                assert!(h.is_null(), "{i}");
                continue;
            }
            assert!(!h.is_null(), "{i}");
            if style == PS_NULL {
                assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_PEN, "{i}");
                assert_eq!(h, null_pen, "{i}");
            } else {
                assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_EXTPEN, "{i}");
            }
            let full = match style {
                PS_NULL => LOGPEN,
                PS_USERSTYLE => ELP_HEAD + 8,
                _ => ELP_HEAD,
            };
            assert_eq!(get_object(ctx, h, 0, 0), full, "{i}");
            fill_b0(ctx);
            assert_eq!(get_object(ctx, h, 4, BUF), 0, "{i}");
            assert_eq!(get_object(ctx, h, 128, BUF), full, "{i}");
            let elp = words(ctx, BUF, 8);
            match style {
                PS_NULL => {
                    assert_eq!(elp[..4], want, "{i}");
                    assert_eq!(get_object(ctx, h, EXTLOGPEN as i32, BUF), EXTLOGPEN, "{i}");
                    // elpPenStyle, elpWidth (0 here), elpBrushStyle, elpColor, elpHatch,
                    // elpNumEntries.
                    assert_eq!(words(ctx, BUF, 6), [PS_NULL, 0, BS_SOLID, 0, 0, 0], "{i}");
                    continue;
                }
                PS_USERSTYLE => {
                    assert_eq!(elp[4..8], [HS_CROSS, 2, 0xabc, 0xdef], "{i}");
                }
                _ => assert_eq!(elp[4..6], [HS_CROSS, 0], "{i}"),
            }
            assert_eq!(elp[..4], [style, 1, BS_SOLID, ret_color], "{i}");
            gdi32::DeleteObject(ctx, h);
        }
    });
}

/// Geometric pens from ExtCreatePen (pen.c 312-420): any width; PS_INSIDEFRAME allowed,
/// PS_ALTERNATE refused; BS_NULL is the stock NULL_PEN.
#[test]
fn ext_create_pen_geometric() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ext_create_pen_geometric"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            let color = rgb(0x12, 0x34, 0x56);
            put(ctx, LB, &[BS_SOLID, color, HS_CROSS]);
            let h = gdi32::ExtCreatePen(ctx, PS_GEOMETRIC | PS_INSIDEFRAME, 123, LB, 0, 0);
            assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_EXTPEN);
            assert_eq!(get_object(ctx, h, 128, BUF), ELP_HEAD);
            assert_eq!(
                words(ctx, BUF, 6),
                [
                    PS_GEOMETRIC | PS_INSIDEFRAME,
                    123,
                    BS_SOLID,
                    color,
                    HS_CROSS,
                    0
                ]
            );
            assert!(gdi32::ExtCreatePen(ctx, PS_GEOMETRIC | PS_ALTERNATE, 123, LB, 0, 0).is_null());
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            put(ctx, LB, &[1, color, 0]); // BS_NULL
            let h = gdi32::ExtCreatePen(ctx, PS_GEOMETRIC, 3, LB, 0, 0);
            assert_eq!(
                h,
                gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::NULL_PEN))
            );
        },
    );
}

/// The stock pens' LOGPENs (Wine: dlls/win32u/gdiobj.c init_gdi_objects: white and black
/// PS_SOLID width 0, NULL_PEN PS_NULL width 1 colour 0).
#[test]
fn stock_pen_logpens() {
    crate::test_util::in_own_process(concat!(module_path!(), "::stock_pen_logpens"), || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let ctx = &mut ctx;
        for (which, want) in [
            (GetStockObjectArg::WHITE_PEN, [PS_SOLID, 0, 0, 0xff_ffff]),
            (GetStockObjectArg::BLACK_PEN, [PS_SOLID, 0, 0, 0]),
            (GetStockObjectArg::NULL_PEN, [PS_NULL, 1, 0, 0]),
        ] {
            let h = gdi32::GetStockObject(ctx, Ok(which));
            fill_b0(ctx);
            assert_eq!(get_object(ctx, h, LOGPEN as i32, BUF), LOGPEN);
            assert_eq!(words(ctx, BUF, 4), want, "{which:?}");
        }
    });
}

/// GetObject of a pen into a buffer in the null page: 0, ERROR_NOACCESS (gdi32 tests gdiobj.c
/// 87-91); LineTo with the stock NULL_PEN draws nothing (Wine: dibdrv null_pen_lines) into a
/// white 8x8 top-down 32-bit DIB section.
#[test]
fn null_page_buffer_and_null_pen_line() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::null_page_buffer_and_null_pen_line"),
        || {
            const INFO: u32 = 0x20_2000;
            const BITS_OUT: u32 = 0x20_3000;
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let black = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::BLACK_PEN));
            crate::kernel32::SetLastError(ctx, 0);
            assert_eq!(get_object(ctx, black, 0x1000, 16), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), 998);

            put(ctx, INFO, &[40, 8, 8u32.wrapping_neg()]);
            ctx.memory.write::<[u16; 2]>(INFO + 12, [1, 32]);
            put(ctx, INFO + 16, &[0; 6]);
            let dib = gdi32::CreateDIBSection(
                ctx,
                gdi32::HDC::null(),
                crate::Ptr::new(INFO),
                0,
                crate::Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!dib.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            assert!(crate::guest::fill(&mut ctx.memory, bits, 256, 0xff));
            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            gdi32::SelectObject(ctx, hdc, dib);
            let null = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::NULL_PEN));
            gdi32::SelectObject(ctx, hdc, null);
            assert!(gdi32::LineTo(ctx, hdc, 7, 0));
            assert_eq!(words(ctx, bits, 8), [0xffff_ffff; 8]);
        },
    );
}

/// ExtCreatePen with BS_DIBPATTERNPT validates the packed DIB (Wine: dlls/win32u/dib.c
/// copy_packed_dib -> bitmapinfo_from_user_bitmapinfo, failure is NtGdiExtCreatePen's
/// `invalid`, ERROR_INVALID_PARAMETER). The good case is Wine's dlls/gdi32/tests/pen.c
/// test_logpen BS_DIBPATTERNPT arm (16x16 32-bit BI_RGB, DIB_PAL_COLORS, PS_DOT|PS_GEOMETRIC 3).
#[test]
fn ext_create_pen_dib_pattern_validates_header() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::ext_create_pen_dib_pattern_validates_header"
        ),
        || {
            const BS_DIBPATTERNPT: u32 = 6;
            const DIB_PAL_COLORS: u32 = 1;
            const PS_DOT: u32 = 2;
            const DIB: u32 = 0x20_2000;
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            // 40 zero bytes: biSize 0 is neither a core nor an info header.
            put(ctx, DIB, &[0; 10]);
            put(ctx, LB, &[BS_DIBPATTERNPT, DIB_PAL_COLORS, DIB]);
            crate::kernel32::set_last_error(0);
            let h = gdi32::ExtCreatePen(ctx, PS_DOT | PS_GEOMETRIC, 3, LB, 0, 0);
            assert!(h.is_null());
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            // biPlanes 0 (is_valid_dib_format).
            put(ctx, DIB, &[40, 16, 16, 32 << 16, 0, 0, 0, 0, 0, 0]);
            crate::kernel32::set_last_error(0);
            assert!(gdi32::ExtCreatePen(ctx, PS_DOT | PS_GEOMETRIC, 3, LB, 0, 0).is_null());
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            // A valid header with usage past DIB_PAL_INDICES.
            put(ctx, DIB, &[40, 16, 16, 1 | (32 << 16), 0, 0, 0, 0, 0, 0]);
            put(ctx, LB, &[BS_DIBPATTERNPT, 3, DIB]);
            crate::kernel32::set_last_error(0);
            assert!(gdi32::ExtCreatePen(ctx, PS_DOT | PS_GEOMETRIC, 3, LB, 0, 0).is_null());
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            // Wine's test: accepted, EXTLOGPEN {style, 3, BS_DIBPATTERNPT, 0, hatch, 0}.
            put(ctx, LB, &[BS_DIBPATTERNPT, DIB_PAL_COLORS, DIB]);
            let h = gdi32::ExtCreatePen(ctx, PS_DOT | PS_GEOMETRIC, 3, LB, 0, 0);
            assert_eq!(gdi32::GetObjectType(ctx, h), OBJ_EXTPEN);
            assert_eq!(get_object(ctx, h, 128, BUF), ELP_HEAD);
            assert_eq!(
                words(ctx, BUF, 6),
                [PS_DOT | PS_GEOMETRIC, 3, BS_DIBPATTERNPT, 0, DIB, 0]
            );
        },
    );
}
