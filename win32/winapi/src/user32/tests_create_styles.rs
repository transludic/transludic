//! The styles the window manager adds (issue 1448). Expected values from Wine's test,
//! dlls/user32/tests/win.c test_window_styles (5229-5281) and check_window_style (5155-5227):
//! CreateWindowEx gives a top-level window WS_CLIPSIBLINGS, and WS_CAPTION unless it's
//! WS_POPUP; WS_EX_WINDOWEDGE follows WS_EX_DLGMODALFRAME, or WS_DLGFRAME/WS_THICKFRAME without
//! WS_EX_STATICEDGE (and a non-child, non-popup's frame). SetWindowLong(GWL_EXSTYLE) applies the
//! WINDOWEDGE rule again, and SetWindowLong(GWL_STYLE) keeps a top-level's WS_CLIPSIBLINGS. (The
//! WS_EX_LAYERED rows are left out: layered windows are another lane's.)

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_DLGFRAME: u32 = 0x0040_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_EX_DLGMODALFRAME: u32 = 0x1;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const WS_EX_WINDOWEDGE: u32 = 0x100;
const WS_EX_STATICEDGE: u32 = 0x2_0000;
const WS_EX_APPWINDOW: u32 = 0x4_0000;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

fn create(ctx: &mut runtime::Context, ex: u32, style: u32, parent: HWND) -> HWND {
    let h = CreateWindowExA(
        ctx,
        ex,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(0),
        CW::from_abi(0),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// check_window_style's WS_EX_WINDOWEDGE expectation after a SetWindowLong.
fn edge(style: u32, ex: u32) -> u32 {
    if ex & WS_EX_DLGMODALFRAME != 0
        || (style & (WS_DLGFRAME | WS_THICKFRAME) != 0 && ex & WS_EX_STATICEDGE == 0)
    {
        ex | WS_EX_WINDOWEDGE
    } else {
        ex & !WS_EX_WINDOWEDGE
    }
}

#[test]
fn added_styles() {
    in_own_process(concat!(module_path!(), "::added_styles"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
        let (clip, cap, we, se) = (
            WS_CLIPSIBLINGS,
            WS_CAPTION,
            WS_EX_WINDOWEDGE,
            WS_EX_STATICEDGE,
        );
        #[rustfmt::skip]
        let tests: &[(u32, u32, u32, u32)] = &[
            (0, 0, clip | cap, we),
            (WS_DLGFRAME, 0, clip | cap, we),
            (WS_THICKFRAME, 0, WS_THICKFRAME | clip | cap, we),
            (WS_DLGFRAME, se, clip | cap, we | se),
            (WS_THICKFRAME, se, WS_THICKFRAME | clip | cap, we | se),
            (WS_OVERLAPPEDWINDOW, 0, clip | WS_OVERLAPPEDWINDOW, we),
            (WS_CHILD, 0, WS_CHILD, 0),
            (WS_CHILD | WS_DLGFRAME, 0, WS_CHILD | WS_DLGFRAME, we),
            (WS_CHILD | WS_THICKFRAME, 0, WS_CHILD | WS_THICKFRAME, we),
            (WS_CHILD | WS_DLGFRAME, se, WS_CHILD | WS_DLGFRAME, se),
            (WS_CHILD | WS_THICKFRAME, se, WS_CHILD | WS_THICKFRAME, se),
            (WS_CHILD | cap, 0, WS_CHILD | cap, we),
            (WS_CHILD | cap | WS_SYSMENU, 0, WS_CHILD | cap | WS_SYSMENU, we),
            (WS_CHILD, we, WS_CHILD, 0),
            (WS_CHILD, WS_EX_DLGMODALFRAME, WS_CHILD, we | WS_EX_DLGMODALFRAME),
            (WS_CHILD, WS_EX_DLGMODALFRAME | se, WS_CHILD, se | we | WS_EX_DLGMODALFRAME),
            (WS_CHILD | WS_POPUP, 0, WS_CHILD | WS_POPUP | clip, 0),
            (WS_CHILD | WS_POPUP | WS_DLGFRAME, 0, WS_CHILD | WS_POPUP | WS_DLGFRAME | clip, we),
            (WS_CHILD | WS_POPUP | WS_THICKFRAME, 0, WS_CHILD | WS_POPUP | WS_THICKFRAME | clip, we),
            (WS_CHILD | WS_POPUP | WS_DLGFRAME, se, WS_CHILD | WS_POPUP | WS_DLGFRAME | clip, se),
            (WS_CHILD | WS_POPUP | WS_THICKFRAME, se, WS_CHILD | WS_POPUP | WS_THICKFRAME | clip, se),
            (WS_CHILD | WS_POPUP, WS_EX_APPWINDOW, WS_CHILD | WS_POPUP | clip, WS_EX_APPWINDOW),
            (WS_CHILD | WS_POPUP, we, WS_CHILD | WS_POPUP | clip, 0),
            (0, WS_EX_TOOLWINDOW, clip | cap, we | WS_EX_TOOLWINDOW),
            (WS_POPUP, 0, WS_POPUP | clip, 0),
            (WS_POPUP, we, WS_POPUP | clip, 0),
            (WS_POPUP | WS_DLGFRAME, 0, WS_POPUP | WS_DLGFRAME | clip, we),
            (WS_POPUP | WS_THICKFRAME, 0, WS_POPUP | WS_THICKFRAME | clip, we),
            (WS_POPUP | WS_DLGFRAME, se, WS_POPUP | WS_DLGFRAME | clip, se),
            (WS_POPUP | WS_THICKFRAME, se, WS_POPUP | WS_THICKFRAME | clip, se),
            (cap, se, clip | cap, se | we),
            (0, WS_EX_APPWINDOW, clip | cap, WS_EX_APPWINDOW | we),
        ];
        for &(style_in, ex_in, style_out, ex_out) in tests {
            let what = format!("style {style_in:#x} exstyle {ex_in:#x}");
            // check_window_style: a WS_CHILD window's parent is a top-level window.
            let parent = if style_in & WS_CHILD != 0 {
                create(ctx, 0, WS_POPUP, HWND::null())
            } else {
                HWND::null()
            };
            let h = create(ctx, ex_in, style_in, parent);
            assert_eq!(
                GetWindowLongA(ctx, h, GWL_STYLE),
                style_out,
                "{what}: style"
            );
            assert_eq!(
                GetWindowLongA(ctx, h, GWL_EXSTYLE),
                ex_out,
                "{what}: ex style"
            );

            SetWindowLongA(ctx, h, GWL_EXSTYLE, ex_in);
            let style = GetWindowLongA(ctx, h, GWL_STYLE);
            assert_eq!(style, style_out, "{what}: style after GWL_EXSTYLE");
            let ex = GetWindowLongA(ctx, h, GWL_EXSTYLE);
            assert_eq!(ex, edge(style, ex_in), "{what}: GWL_EXSTYLE set");

            SetWindowLongA(ctx, h, GWL_STYLE, style_in);
            let style = GetWindowLongA(ctx, h, GWL_STYLE);
            let top_level = style_in & (WS_CHILD | WS_POPUP) != WS_CHILD;
            let want = if top_level { style_in | clip } else { style_in };
            assert_eq!(style, want, "{what}: GWL_STYLE set");
            let ex = GetWindowLongA(ctx, h, GWL_EXSTYLE);
            assert_eq!(ex, edge(style, ex_in), "{what}: ex style after GWL_STYLE");

            assert!(DestroyWindow(ctx, h));
            if !parent.is_null() {
                assert!(DestroyWindow(ctx, parent));
            }
        }
    });
}

/// SetWindowLong(GWL_EXSTYLE) neither sets nor clears WS_EX_TOPMOST: only SetWindowPos does
/// (Wine: dlls/win32u/window.c set_window_long; test: dlls/user32/tests/win.c test_shell_window,
/// "SetWindowExStyle(hwnd1, WS_EX_TOPMOST)").
#[test]
fn exstyle_keeps_topmost() {
    in_own_process(concat!(module_path!(), "::exstyle_keeps_topmost"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
        const WS_EX_TOPMOST: u32 = 0x8;
        let h = create(ctx, 0, WS_POPUP, HWND::null());
        SetWindowLongA(ctx, h, GWL_EXSTYLE, WS_EX_TOPMOST);
        assert_eq!(GetWindowLongA(ctx, h, GWL_EXSTYLE) & WS_EX_TOPMOST, 0);
        // SWP_NOSIZE | SWP_NOMOVE to HWND_TOPMOST.
        assert!(SetWindowPos(ctx, h, 0xffff_ffff, 0, 0, 0, 0, 0x3));
        assert_eq!(
            GetWindowLongA(ctx, h, GWL_EXSTYLE) & WS_EX_TOPMOST,
            WS_EX_TOPMOST
        );
        SetWindowLongA(ctx, h, GWL_EXSTYLE, 0);
        assert_eq!(
            GetWindowLongA(ctx, h, GWL_EXSTYLE) & WS_EX_TOPMOST,
            WS_EX_TOPMOST
        );
        assert!(DestroyWindow(ctx, h));
    });
}
