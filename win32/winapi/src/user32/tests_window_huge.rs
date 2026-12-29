//! Windows larger than any canvas (issue 3659): CreateWindowEx, SetWindowPos and MoveWindow keep
//! the sizes they are given, and nothing ends the program for lack of memory. Expected values are
//! the child and popup rows of testdata/user32_64_windows.wine.txt (the sizes and positions are
//! the same in the 64-bit recording, which differs in how WM_SIZE and WM_MOVE pack them). Not
//! checked here: the overlapped rows (they follow the screen's tracking size) and the WINDOWPOS
//! and WM_SIZE columns.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const RC: u32 = 0x1_0400;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_SHOWWINDOW: u32 = 0x40;
const STILL: u32 = SWP_NOZORDER | SWP_NOACTIVATE;
const RECORDING: &str = include_str!("testdata/user32_64_windows.wine.txt");

fn setup() -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    ctx
}

fn create(ctx: &mut Context, style: u32, [x, y, cx, cy]: [i32; 4], parent: HWND) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(cx as u32),
        CW::from_abi(cy as u32),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// "left,top-right,bottom" and "window=w,h client=w,h", as the recording prints them.
fn rects(ctx: &mut Context, h: HWND) -> (String, String) {
    assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
    let [l, t, r, b]: [i32; 4] = ctx.memory.read(RC);
    assert!(GetClientRect(ctx, h, Ptr::new(RC)));
    let [_, _, cw, ch]: [i32; 4] = ctx.memory.read(RC);
    (
        format!("rect={l},{t}-{r},{b}"),
        format!(
            "window={},{} client={cw},{ch}",
            r.wrapping_sub(l),
            b.wrapping_sub(t)
        ),
    )
}

#[test]
fn sizes_and_positions_recorded() {
    in_own_process(
        concat!(module_path!(), "::sizes_and_positions_recorded"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let parent = create(ctx, WS_POPUP, [0, 0, 200, 200], HWND::null());
            let mut checked = 0;
            for row in RECORDING.lines() {
                let mut words = row.split(' ');
                let (Some(what), Some(second)) = (words.next(), words.next()) else {
                    continue;
                };
                let Some((kind, call)) = what.split_once('.') else {
                    continue;
                };
                let (style, owner) = match kind {
                    "child" => (WS_CHILD, parent),
                    "popup" => (WS_POPUP, HWND::null()),
                    _ => continue,
                };
                let at = second == "at";
                let number = if at { words.next() } else { Some(second) };
                let Some(n) = number.and_then(|n| n.parse::<i32>().ok()) else {
                    continue;
                };
                let h = create(ctx, style, [0, 0, 50, 50], owner);
                let made = match (call, at) {
                    ("createwindow", false) => Some(create(ctx, style, [0, 0, n, n], owner)),
                    ("createwindow", true) => Some(create(ctx, style, [n, n, 50, 50], owner)),
                    ("setwindowpos", false) => {
                        assert!(SetWindowPos(ctx, h, 0, 0, 0, n, n, SWP_NOMOVE | STILL));
                        None
                    }
                    ("setwindowpos", true) => {
                        assert!(SetWindowPos(ctx, h, 0, n, n, 0, 0, SWP_NOSIZE | STILL));
                        None
                    }
                    ("movewindow", false) => {
                        assert!(MoveWindow(ctx, h, 0, 0, n, n, false));
                        None
                    }
                    _ => panic!("unknown row: {row}"),
                };
                let (rect, size) = rects(ctx, made.unwrap_or(h));
                let got = if at { rect } else { size };
                assert!(row.contains(&got), "{got}, recorded: {row}");
                if let Some(made) = made {
                    assert!(DestroyWindow(ctx, made));
                }
                assert!(DestroyWindow(ctx, h));
                checked += 1;
            }
            // child and popup: 8 sizes by 3 calls, 7 places by 2 calls.
            assert_eq!(checked, 2 * (8 * 3 + 7 * 2));
        },
    );
}

/// "huge visible popup" and "huge child shown": a window with no possible canvas stays a window
/// that can be drawn on, and has its pixels again once it is small.
#[test]
fn visible_huge_window() {
    in_own_process(concat!(module_path!(), "::visible_huge_window"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let h = create(ctx, WS_POPUP | WS_VISIBLE, [0, 0, 50, 50], HWND::null());
        let brush =
            crate::gdi32::CreateSolidBrush(ctx, crate::gdi32::COLORREF::from_rgb(0xff, 0, 0));
        let all = RC + 0x20;
        for (field, v) in (0u32..).zip([0i32, 0, 32767, 32767]) {
            ctx.memory.write::<i32>(all + 4 * field, v);
        }
        for (side, drawn) in [(50, true), (32767, false), (50, true)] {
            let flags = SWP_NOMOVE | STILL | SWP_SHOWWINDOW;
            assert!(SetWindowPos(ctx, h, 0, 0, 0, side, side, flags));
            assert_eq!(
                rects(ctx, h).1,
                format!("window={side},{side} client={side},{side}")
            );
            let dc = GetDC(ctx, h);
            assert!(!dc.is_null());
            FillRect(ctx, dc, Ptr::new(all), brush.to_raw());
            let pixel = crate::gdi32::GetPixel(ctx, dc, 10, 10);
            if drawn {
                assert_eq!(pixel, 0x0000_00ff, "side {side}");
            }
            ReleaseDC(ctx, h, dc);
        }
        assert!(DestroyWindow(ctx, h));
    });
}
