//! RegisterClass's hbrBackground given as a system color value, COLOR_x + 1, erases with system
//! color x (issue 1601: it took color x + 1, and values past COLOR_BTNHIGHLIGHT + 1 erased
//! nothing). Wine: dlls/win32u/defwnd.c (WM_ERASEBKGND: a brush value up to COLOR_MENUBAR + 1 is
//! get_sys_color_brush(value - 1)); the colors are GetSysColor's.

use crate::{
    Ptr,
    gdi32::COLORREF,
    test_util::{CALLBACK_4, context_of, in_own_process},
    user32::*,
};

const WCX: u32 = 0x1_0900;
const NAME: u32 = 0x1_0a00;
const COLOR_WINDOW: u32 = 5;
const COLOR_3DDKSHADOW: u32 = 21;
const COLOR_MENUBAR: u32 = 30;

/// The legacy class's background after RegisterClassA with `hbr`, and GetSysColor(`index`).
fn background_and_sys_color(hbr: u32, index: u32) -> (String, String) {
    let mut ctx = context_of(0x20000);
    let ctx = &mut ctx;
    ctx.memory.write(NAME, *b"Bg\0\0");
    let wc: [u32; 10] = [0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, hbr, 0, NAME];
    ctx.memory.write(WCX, wc);
    RegisterClassA(ctx, Ptr::new(WCX));
    let got = state()
        .wndclass
        .borrow()
        .as_ref()
        .and_then(|c| c.background.as_ref().map(|b| b.0));
    let c = GetSysColor(ctx, index as i32);
    let want = COLORREF::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8);
    (format!("{got:?}"), format!("{:?}", Some(want)))
}

#[test]
fn color_window_plus_one_is_color_window() {
    in_own_process(
        concat!(module_path!(), "::color_window_plus_one_is_color_window"),
        || {
            let (got, want) = background_and_sys_color(COLOR_WINDOW + 1, COLOR_WINDOW);
            assert_eq!(got, want);
        },
    );
}

#[test]
fn color_3ddkshadow_plus_one_is_color_3ddkshadow() {
    in_own_process(
        concat!(
            module_path!(),
            "::color_3ddkshadow_plus_one_is_color_3ddkshadow"
        ),
        || {
            let (got, want) = background_and_sys_color(COLOR_3DDKSHADOW + 1, COLOR_3DDKSHADOW);
            assert_eq!(got, want);
        },
    );
}

#[test]
fn color_menubar_plus_one_is_color_menubar() {
    in_own_process(
        concat!(module_path!(), "::color_menubar_plus_one_is_color_menubar"),
        || {
            let (got, want) = background_and_sys_color(COLOR_MENUBAR + 1, COLOR_MENUBAR);
            assert_eq!(got, want);
        },
    );
}
