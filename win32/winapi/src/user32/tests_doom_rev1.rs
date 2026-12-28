// provenance: clean (recorded rows of a review probe, testdata/doom_rev_gui.wine.txt)
//! UpdateLayeredWindow, DrawStateA and SetMenuDefaultItem against further recorded rows:
//! "# user32: build_module Loaded L"C:\\windows\\system32\\user32.dll" ...: builtin".

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use crate::gdi32::tests_canvas3625::{Canvas, H, W, process};
use crate::gdi32::{self, COLORREF, HDC};
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{picture, row};
use crate::test_util::{CALLBACK_4, CALLBACK_5, ON_CALLBACK, in_own_process};
use crate::user32::*;
use crate::{FromABIParam, HANDLE, Ptr, RECT, Uptr};

const REV: &str = include_str!("testdata/doom_rev_gui.wine.txt");

const NAME: u32 = 0x3f_0400;
const WCX: u32 = 0x3f_0500;
const PT: u32 = 0x3f_0600;
const SZ: u32 = 0x3f_0610;
const P0: u32 = 0x3f_0620;
const BF: u32 = 0x3f_0630;
const RC: u32 = 0x3f_0650;
const TEXT: u32 = 0x3f_0700;
const BITS: u32 = 0x3f_0800;
const INFO: u32 = 0x3f_0c00;
const GWL_EXSTYLE: i32 = -20;
const WS_EX_LAYERED: u32 = 0x0008_0000;

/// The last error as the probe prints it.
fn answer(ctx: &mut Context, result: u32) -> String {
    format!("{result}, error {:x}", GetLastError(ctx))
}

/// A visible 50 x 40 WS_POPUP window at 10,10, layered, and the probe's POINTs and SIZE.
fn layered_window(ctx: &mut Context) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
        }))
    });
    assert!(crate::guest::write_bytes(&mut ctx.memory, NAME, b"rev\0"));
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let w = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        0x9000_0000,
        10,
        10,
        CW::from_abi(50),
        CW::from_abi(40),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!w.is_null(), "setup: the window");
    set_layered(ctx, w, true);
    ctx.memory.write(PT, [5i32, 6]);
    ctx.memory.write(SZ, [W as i32, H as i32]);
    ctx.memory.write(P0, [0i32, 0]);
    ctx.memory.write::<u32>(BF, 0x00ff_0000);
    w
}

fn set_layered(ctx: &mut Context, w: HWND, on: bool) {
    let style = GetWindowLongA(ctx, w, GWL_EXSTYLE);
    let style = if on {
        style | WS_EX_LAYERED
    } else {
        style & !WS_EX_LAYERED
    };
    SetWindowLongA(ctx, w, GWL_EXSTYLE, style);
}

fn update(ctx: &mut Context, w: HWND, source: HDC) -> bool {
    SetLastError(ctx, 0xdead_beef);
    UpdateLayeredWindow(ctx, w, HDC::null(), PT, SZ, source, P0, 0, BF, 2)
}

fn window_rect(ctx: &mut Context, w: HWND) -> String {
    GetWindowRect(ctx, w, Ptr::<RECT>::new(RC));
    let [l, t, r, b]: [i32; 4] = ctx.memory.read(RC);
    format!("  window {l},{t},{r},{b} ")
}

#[test]
fn clearing_the_layered_style_forgets_the_attributes_without_a_call_between() {
    in_own_process(
        concat!(
            module_path!(),
            "::clearing_the_layered_style_forgets_the_attributes_without_a_call_between"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let w = layered_window(ctx);
            SetLayeredWindowAttributes(ctx, w.to_raw(), 0, 100, 2);
            let got = update(ctx, w, c.dc);
            assert_eq!(
                answer(ctx, got.into()),
                row(REV, "UpdateLayeredWindow after the attributes"),
                "setup: refused while the attributes are set"
            );
            // Microsoft (SetLayeredWindowAttributes): "UpdateLayeredWindow calls will fail until
            // the layering style bit is cleared and set again."
            set_layered(ctx, w, false);
            set_layered(ctx, w, true);
            let got = update(ctx, w, c.dc);
            let label = "UpdateLayeredWindow the style cleared and set, no call between";
            assert!(row(REV, label).starts_with("1, "), "setup: the row");
            assert!(got, "{label}: error {:x}", GetLastError(ctx));
        },
    );
}

#[test]
fn update_layered_window_sends_no_messages() {
    in_own_process(
        concat!(module_path!(), "::update_layered_window_sends_no_messages"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let w = layered_window(ctx);
            let seen = Rc::new(RefCell::new(Vec::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move |ctx, _, args| {
                    s.borrow_mut().push(args[1]);
                    ctx.cpu.regs.eax = 0;
                }))
            });
            assert!(update(ctx, w, c.dc), "setup: the call succeeds");
            let messages = seen.borrow().clone();
            let rect = window_rect(ctx, w);
            assert!(
                REV.lines().any(|l| l.starts_with(&rect)),
                "setup: the window moved: {rect}"
            );
            // Under the row "messages of a move and size:" the recording has none.
            assert_eq!(messages, [0u32; 0], "message numbers");
        },
    );
}

#[test]
fn a_size_past_the_source_bitmap_fails_after_the_window_was_sized() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_size_past_the_source_bitmap_fails_after_the_window_was_sized"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let w = layered_window(ctx);
            ctx.memory.write(SZ, [60i32, 50]);
            let label = "UpdateLayeredWindow size over the bitmap's";
            let got = update(ctx, w, c.dc);
            assert_eq!(answer(ctx, got.into()), row(REV, label), "{label}");
            let rect = window_rect(ctx, w);
            assert_eq!(rect, "  window 5,6,65,56 ");
            assert!(REV.lines().any(|l| l.starts_with(&rect)), "setup: the row");
        },
    );
}

/// DrawStateA at 3,2 on a canvas of one colour, against the row's result and picture.
#[allow(clippy::too_many_arguments)]
fn draw_and_compare(
    ctx: &mut Context,
    c: &Canvas,
    back: u32,
    label: &str,
    brush: HANDLE,
    data: u32,
    size: i32,
    flags: u32,
) {
    for i in 0..W * H {
        ctx.memory.write::<u32>(c.bits + i * 4, back);
    }
    SetLastError(ctx, 0xdead_beef);
    let got = DrawStateA(
        ctx,
        c.dc,
        brush,
        CALLBACK_5,
        Uptr(data.into()),
        Uptr(0),
        3,
        2,
        size,
        if size == 9 { 8 } else { size },
        flags,
    );
    let label = format!("DrawState {label}");
    assert_eq!(answer(ctx, got), row(REV, &label), "{label}");
    assert_eq!(c.picture(ctx), picture(REV, &label), "{label}");
}

#[test]
fn a_disabled_drawing_whose_callback_fails_leaves_the_dc_alone() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_disabled_drawing_whose_callback_fails_leaves_the_dc_alone"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            // The probe's DRAWSTATEPROC: a rectangle one pixel inside; FALSE for lData 99.
            ON_CALLBACK.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(|ctx, _, args| {
                    let [dc, data, _, cx, cy] = args;
                    let black = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 0));
                    let rect = (1, 1, cx as i32 - 1, cy as i32 - 1);
                    let dc = HANDLE::from_raw(dc);
                    gdi32::fill::fill_rect_with(&mut ctx.memory, dc, black, rect, 13);
                    ctx.cpu.regs.eax = u32::from(data != 99);
                }))
            });
            draw_and_compare(
                ctx,
                &c,
                0xff_ffff,
                "complex disabled, callback FALSE",
                HANDLE::null(),
                99,
                9,
                0x20,
            );
        },
    );
}

#[test]
fn a_dithered_picture_keeps_the_background_between_its_pixels() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_dithered_picture_keeps_the_background_between_its_pixels"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let bits = [
                0xff, 0, 0x81, 0, 0xbd, 0, 0xa5, 0, 0xa5, 0, 0xbd, 0, 0x81, 0, 0xff, 0,
            ];
            assert!(crate::guest::write_bytes(&mut ctx.memory, BITS, &bits));
            let bitmap = gdi32::CreateBitmap(ctx, 8, 8, 1, 1, BITS).to_raw();
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            // DST_BITMAP with DSS_MONO, then with DSS_UNION, on blue.
            for (label, brush, flags) in [
                ("black and white bitmap mono red on blue", red, 0x84),
                ("black and white bitmap union on blue", HANDLE::null(), 0x14),
            ] {
                draw_and_compare(ctx, &c, 0xff, label, brush, bitmap, 8, flags);
            }
        },
    );
}

#[test]
fn an_icon_is_drawn_in_its_own_size() {
    in_own_process(
        concat!(module_path!(), "::an_icon_is_drawn_in_its_own_size"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            // Both bitmaps all 0: a black square.
            assert!(crate::guest::write_bytes(&mut ctx.memory, BITS, &[0; 256]));
            let big = CreateIcon(ctx, 0, 32, 32, 1, 1, BITS, BITS + 128);
            let small = CreateIcon(ctx, 0, 16, 16, 1, 1, BITS, BITS + 128);
            assert!(big != 0 && small != 0, "setup: the icons");
            for (label, icon, size) in [
                ("icon of 32, size 0", big, 0),
                ("icon of 32, size 8,8", big, 8),
                ("icon of 16, size 8,8", small, 8),
            ] {
                draw_and_compare(ctx, &c, 0xff_ffff, label, HANDLE::null(), icon, size, 3);
            }
        },
    );
}

#[test]
fn a_text_in_a_special_look_gives_true_not_its_height() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_text_in_a_special_look_gives_true_not_its_height"
        ),
        || {
            let ctx = &mut process();
            gdi32::font::use_wine_fonts();
            let c = Canvas::new(ctx);
            assert!(crate::guest::write_bytes(&mut ctx.memory, TEXT, b"ab\0"));
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            for (label, flags) in [
                ("ab", 1),
                ("ab disabled", 0x21),
                ("ab mono", 0x81),
                ("ab union", 0x11),
            ] {
                c.clear(ctx);
                SetLastError(ctx, 0xdead_beef);
                let text = Uptr(TEXT.into());
                let got = DrawStateA(ctx, c.dc, red, 0, text, Uptr(0), 3, 2, 0, 0, flags);
                let want = row(REV, &format!("DrawState text {label}"));
                assert_eq!(answer(ctx, got), want, "{label}");
            }
        },
    );
}

#[test]
fn a_drawing_without_a_dc_fails_before_the_callback() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_drawing_without_a_dc_fails_before_the_callback"
        ),
        || {
            let ctx = &mut process();
            let called = Rc::new(RefCell::new(0));
            let c = called.clone();
            ON_CALLBACK.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move |ctx, _, _| {
                    *c.borrow_mut() += 1;
                    ctx.cpu.regs.eax = 1;
                }))
            });
            SetLastError(ctx, 0xdead_beef);
            let (none, no_dc) = (HANDLE::null(), HDC::null());
            let (data, more) = (Uptr(5), Uptr(6));
            let got = DrawStateA(ctx, no_dc, none, CALLBACK_5, data, more, 3, 2, 9, 8, 0x20);
            // (The row has no callback line before it.)
            assert_eq!(*called.borrow(), 0, "the callback was called");
            assert_eq!(answer(ctx, got), row(REV, "DrawState NULL dc, disabled"));
        },
    );
}

#[test]
fn every_item_with_the_id_becomes_a_default_item() {
    in_own_process(
        concat!(
            module_path!(),
            "::every_item_with_the_id_becomes_a_default_item"
        ),
        || {
            let ctx = &mut process();
            assert!(crate::guest::write_bytes(&mut ctx.memory, TEXT, b"a\0"));
            let m = CreateMenu(ctx);
            for id in [10, 10, 11] {
                AppendMenuA(ctx, m, 0, id, TEXT);
            }
            SetLastError(ctx, 0xdead_beef);
            let got = SetMenuDefaultItem(ctx, m, 10, 0);
            let label = "SetMenuDefaultItem id 10, two items have it";
            assert_eq!(answer(ctx, got.into()), row(REV, label));
            for position in 0..3 {
                // MENUITEMINFOA: cbSize, fMask MIIM_STATE; fState at 12.
                ctx.memory.write::<[u8; 48]>(INFO, [0; 48]);
                ctx.memory.write::<u32>(INFO, 48);
                ctx.memory.write::<u32>(INFO + 4, 1);
                assert!(GetMenuItemInfoA(ctx, m, position, true, INFO), "setup");
                let state = ctx.memory.read::<u32>(INFO + 12);
                let label = format!("  state of item {position}");
                assert_eq!(format!("{state:x}"), row(REV, &label), "{label}");
            }
        },
    );
}
