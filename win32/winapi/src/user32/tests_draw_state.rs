// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! DrawStateA against doom30.wine.txt's rows "DrawState ...".

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use crate::HANDLE;
use crate::Uptr;
use crate::gdi32::tests_canvas3625::{Canvas, process};
use crate::gdi32::{self, COLORREF};
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{DOOM, picture, row};
use crate::test_util::{CALLBACK_5, ON_CALLBACK, in_own_process};
use crate::user32::DrawStateA;

const MONO_BITS: u32 = 0x3f_0200;
const TEXT: u32 = 0x3f_0300;

const DST_COMPLEX: u32 = 0;
const DST_TEXT: u32 = 1;
const DST_BITMAP: u32 = 4;
const DSS_UNION: u32 = 0x10;
const DSS_DISABLED: u32 = 0x20;
const DSS_MONO: u32 = 0x80;

/// The probe's `col`: 8 x 8 blue with a white square inside.
fn colour_bitmap(ctx: &mut Context, c: &Canvas) -> HANDLE {
    let bitmap = gdi32::CreateCompatibleBitmap(ctx, c.dc, 8, 8);
    let m = gdi32::CreateCompatibleDC(ctx, HANDLE::null());
    let old = gdi32::SelectObject(ctx, m, bitmap);
    let blue = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 255));
    let white = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 255, 255));
    gdi32::fill::fill_rect_with(&mut ctx.memory, m, blue, (0, 0, 8, 8), 13);
    gdi32::fill::fill_rect_with(&mut ctx.memory, m, white, (2, 2, 6, 6), 13);
    gdi32::SelectObject(ctx, m, old);
    gdi32::DeleteDC(ctx, m);
    bitmap
}

#[allow(clippy::too_many_arguments)]
fn draw(
    ctx: &mut Context,
    c: &Canvas,
    brush: HANDLE,
    f: u32,
    lparam: u32,
    wparam: u32,
    size: (i32, i32),
    flags: u32,
) -> (u32, u32) {
    c.clear(ctx);
    SetLastError(ctx, 0xdead_beef);
    let got = DrawStateA(
        ctx,
        c.dc,
        brush,
        f,
        Uptr(lparam.into()),
        Uptr(wparam.into()),
        3,
        2,
        size.0,
        size.1,
        flags,
    );
    (got, GetLastError(ctx))
}

/// The row's "result, error xx" line.
fn answer((got, error): (u32, u32)) -> String {
    let error = if error == 0xdead_beef {
        "deadbeef".to_string()
    } else {
        format!("{error:x}")
    };
    format!("{got}, error {error}")
}

/// Where a picture isn't white.
fn marks<S: AsRef<str>>(picture: &[S]) -> Vec<(usize, usize)> {
    let mut at = Vec::new();
    for (y, line) in picture.iter().enumerate() {
        for (x, ch) in line.as_ref().chars().enumerate() {
            if ch != '.' {
                at.push((x, y));
            }
        }
    }
    at
}

#[test]
fn draw_state_bitmaps_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::draw_state_bitmaps_as_recorded"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let col = colour_bitmap(ctx, &c).to_raw();
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let none = HANDLE::null();
            for (label, brush, size, flags) in [
                ("DrawState bitmap", none, (0, 0), DST_BITMAP),
                ("DrawState bitmap, size 5,5", none, (5, 5), DST_BITMAP),
                (
                    "DrawState bitmap mono red",
                    red,
                    (8, 8),
                    DST_BITMAP | DSS_MONO,
                ),
                (
                    "DrawState bitmap union",
                    none,
                    (8, 8),
                    DST_BITMAP | DSS_UNION,
                ),
            ] {
                let got = draw(ctx, &c, brush, 0, col, 0, size, flags);
                assert_eq!(answer(got), row(DOOM, label), "{label}");
                assert_eq!(c.picture(ctx), picture(DOOM, label), "{label}");
            }

            // The recording's shadow colour isn't one of the picture's letters: compare the places.
            let label = "DrawState bitmap disabled";
            let got = draw(ctx, &c, none, 0, col, 0, (8, 8), DST_BITMAP | DSS_DISABLED);
            assert_eq!(answer(got), row(DOOM, label));
            assert_eq!(marks(&c.picture(ctx)), marks(&picture(DOOM, label)));

            let mb = [
                0xff, 0, 0x81, 0, 0xbd, 0, 0xa5, 0, 0xa5, 0, 0xbd, 0, 0x81, 0, 0xff, 0,
            ];
            assert!(crate::guest::write_bytes(&mut ctx.memory, MONO_BITS, &mb));
            let mono = gdi32::CreateBitmap(ctx, 8, 8, 1, 1, MONO_BITS).to_raw();
            let label = "DrawState monochrome bitmap";
            let got = draw(ctx, &c, none, 0, mono, 0, (8, 8), DST_BITMAP);
            assert_eq!(answer(got), row(DOOM, label));
            assert_eq!(c.picture(ctx), picture(DOOM, label));

            let label = "DrawState bitmap NULL";
            let got = draw(ctx, &c, none, 0, 0, 0, (8, 8), DST_BITMAP);
            assert_eq!(answer(got), row(DOOM, label));
            assert_eq!(c.picture(ctx), picture(DOOM, label));
        },
    );
}

/// The probe's state_proc: a green rectangle one pixel inside; FALSE when lData is 99.
fn state_proc(seen: Rc<RefCell<Vec<[u32; 5]>>>) {
    ON_CALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move |ctx, _, args| {
            seen.borrow_mut().push(args);
            let [dc, data, _, cx, cy] = args;
            let dc = HANDLE::from_raw(dc);
            let org = gdi32::lock().dcs.get(dc).map(|d| d.mapping.vport_org);
            if let Some((ox, oy)) = org {
                let green = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 255, 0));
                let rect = (ox + 1, oy + 1, ox + cx as i32 - 1, oy + cy as i32 - 1);
                gdi32::fill::fill_rect_with(&mut ctx.memory, dc, green, rect, 13);
                gdi32::DeleteObject(ctx, green);
            }
            ctx.cpu.regs.eax = u32::from(data != 99);
        }))
    });
}

#[test]
fn draw_state_complex_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::draw_state_complex_as_recorded"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let seen = Rc::new(RefCell::new(Vec::new()));
            state_proc(seen.clone());
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let none = HANDLE::null();

            for (label, data, size) in [
                ("DrawState complex", 5, (9, 8)),
                ("DrawState complex, callback FALSE", 99, (9, 8)),
                ("DrawState complex, size 0", 5, (0, 0)),
            ] {
                let got = draw(ctx, &c, none, CALLBACK_5, data, 6, size, DST_COMPLEX);
                assert_eq!(answer(got), row(DOOM, label), "{label}");
                assert_eq!(c.picture(ctx), picture(DOOM, label), "{label}");
            }
            // Twice called (not for size 0), on the program's own DC, its origin put back after.
            let calls = seen.borrow().clone();
            assert_eq!(
                calls,
                [[c.dc.to_raw(), 5, 6, 9, 8], [c.dc.to_raw(), 99, 6, 9, 8]]
            );
            assert_eq!(
                gdi32::lock().dcs.get(c.dc).map(|d| d.mapping.vport_org),
                Some((0, 0))
            );

            // Windows' dithering of green isn't ours (see DrawStateA): the recording's pixels are
            // among ours, and ours are within the rectangle that was filled.
            for (label, brush, flags) in [
                ("DrawState complex disabled", none, DSS_DISABLED),
                ("DrawState complex mono red", red, DSS_MONO),
            ] {
                seen.borrow_mut().clear();
                let got = draw(
                    ctx,
                    &c,
                    brush,
                    CALLBACK_5,
                    5,
                    6,
                    (9, 8),
                    DST_COMPLEX | flags,
                );
                assert_eq!(answer(got), row(DOOM, label), "{label}");
                let calls = seen.borrow().clone();
                assert_eq!(calls.len(), 1, "{label}");
                assert_ne!(calls[0][0], c.dc.to_raw(), "{label}");
                assert_eq!(&calls[0][1..], [5, 6, 9, 8], "{label}");
                let ours = marks(&c.picture(ctx));
                let theirs = marks(&picture(DOOM, label));
                assert!(theirs.iter().all(|p| ours.contains(p)), "{label}");
                assert!(
                    ours.iter()
                        .all(|&(x, y)| (4..=11).contains(&x) && (3..=9).contains(&y)),
                    "{label}"
                );
            }

            let label = "DrawState complex without callback";
            let got = draw(ctx, &c, none, 0, 5, 6, (9, 8), DST_COMPLEX);
            assert_eq!(answer(got), row(DOOM, label));
            assert_eq!(c.picture(ctx), picture(DOOM, label));

            seen.borrow_mut().clear();
            SetLastError(ctx, 0xdead_beef);
            let got = DrawStateA(
                ctx,
                HANDLE::null(),
                none,
                CALLBACK_5,
                Uptr(5),
                Uptr(6),
                3,
                2,
                9,
                8,
                DST_COMPLEX,
            );
            let error = GetLastError(ctx);
            assert_eq!(answer((got, error)), row(DOOM, "DrawState NULL dc"));
            assert_eq!(seen.borrow()[0][0], 0);
        },
    );
}

#[test]
fn draw_state_text_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::draw_state_text_as_recorded"),
        || {
            let ctx = &mut process();
            crate::gdi32::font::use_wine_fonts();
            let c = Canvas::new(ctx);
            assert!(crate::guest::write_bytes(&mut ctx.memory, TEXT, b"ab\0\0"));
            let none = HANDLE::null();
            for (label, at, flags) in [
                ("DrawState text \"\"", TEXT + 3, DST_TEXT),
                ("DrawState text ab", TEXT, DST_TEXT),
                ("DrawState text NULL", 0, DST_TEXT),
                ("DrawState type 7", TEXT, 7),
            ] {
                let got = draw(ctx, &c, none, 0, at, 0, (0, 0), flags);
                assert_eq!(answer(got), row(DOOM, label), "{label}");
                assert_eq!(marks(&c.picture(ctx)).is_empty(), got.0 == 0, "{label}");
            }
            // The other looks give TRUE, not the height, and draw something too.
            for flags in [DSS_DISABLED, DSS_MONO, DSS_UNION] {
                let got = draw(ctx, &c, none, 0, TEXT, 0, (0, 0), DST_TEXT | flags);
                assert_eq!(got, (1, 0xdead_beef), "{flags:x}");
                assert!(!marks(&c.picture(ctx)).is_empty(), "{flags:x}");
            }
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn draw_state_passes_a_64_bit_callers_values() {
    use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
    in_own_process(
        concat!(
            module_path!(),
            "::draw_state_passes_a_64_bit_callers_values"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let got = call_win64(
                ctx,
                crate::user32::DrawStateA_win64,
                &[
                    c.dc.to_raw().into(),
                    0,
                    CALLBACK_64.into(),
                    0x1111_2222_3333_4444,
                    0x5555_6666_7777_8888,
                    3,
                    2,
                    9,
                    8,
                    DST_COMPLEX.into(),
                ],
            );
            assert_eq!(got as u32, 1);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 8), 0x1111_2222_3333_4444);
            assert_eq!(ctx.memory.read::<u64>(SEEN_64 + 16), 0x5555_6666_7777_8888);
        },
    );
}

/// The dither starts at the picture's corner, wherever that is (doom_rev2.wine.txt).
#[test]
fn a_union_pictures_dither_moves_with_it() {
    const REV2: &str = include_str!("testdata/doom_rev2.wine.txt");
    in_own_process(
        concat!(module_path!(), "::a_union_pictures_dither_moves_with_it"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                MONO_BITS,
                &[0; 16]
            ));
            let bitmap = gdi32::CreateBitmap(ctx, 8, 8, 1, 1, MONO_BITS).to_raw();
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let none = HANDLE::null();
            for (label, brush, x, flags, viewport) in [
                ("union at 3,2", none, 3, 0, 0),
                ("union at 4,2", none, 4, 0, 0),
                ("mono and union at 4,2", red, 4, DSS_MONO, 0),
                ("union at 3,2, viewport 1,0", none, 3, 0, 1),
            ] {
                gdi32::SetViewportOrgEx(ctx, c.dc, viewport, 0, 0);
                c.clear(ctx);
                SetLastError(ctx, 0xdead_beef);
                let flags = DST_BITMAP | DSS_UNION | flags;
                let bitmap = Uptr(bitmap.into());
                let got = DrawStateA(ctx, c.dc, brush, 0, bitmap, Uptr(0), x, 2, 8, 8, flags);
                let got = (got, GetLastError(ctx));
                assert_eq!(answer(got), row(REV2, label), "{label}");
                assert_eq!(c.picture(ctx), picture(REV2, label), "{label}");
            }
        },
    );
}
