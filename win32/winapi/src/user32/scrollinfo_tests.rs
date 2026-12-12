//! GetScrollInfo (The Longest Journey). Ported from Wine's dlls/user32/tests/scroll.c
//! (scrollbar_test_default's GetScrollInfo checks); the rest takes its expected values from
//! Wine's implementation (dlls/win32u/scroll.c get_scroll_info, dlls/user32/scroll.c
//! GetScrollInfo), cited per test. Each test runs in a process of its own.
// Test code ported from Wine (dlls/user32/tests/scroll.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const SI: u32 = 0x1_0a00;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const SB_HORZ: i32 = 0;
const SB_VERT: i32 = 1;
const SB_CTL: i32 = 2;
const SIF_RANGE: u32 = 0x1;
const SIF_PAGE: u32 = 0x2;
const SIF_POS: u32 = 0x4;
const SIF_TRACKPOS: u32 = 0x10;
const SIF_ALL: u32 = 0x17;
const SBM_GETSCROLLINFO: u32 = 0x00ea;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    ctx
}

/// Window procedures: DefWindowProcA, and SBM_GETSCROLLINFO counted.
fn procs(sbm: std::rc::Rc<std::cell::Cell<u32>>) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if a[1] == SBM_GETSCROLLINFO {
                sbm.set(sbm.get() + 1);
            }
            let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
        }))
    });
}

fn window(ctx: &mut Context, class: &str, style: u32, parent: HWND) -> HWND {
    let name = STR + 0x100;
    crate::guest::write_bytes(&mut ctx.memory, name, format!("{class}\0").as_bytes());
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

fn register(ctx: &mut Context) {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"scrollinfo\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// A SCROLLINFO of `cb` bytes asking for `mask`, its other fields 0xdead.
fn ask(ctx: &mut Context, cb: u32, mask: u32) {
    ctx.memory
        .write::<[u32; 7]>(SI, [cb, mask, 0xdead, 0xdead, 0xdead, 0xdead, 0xdead]);
}

fn got(ctx: &Context) -> [u32; 7] {
    ctx.memory.read::<[u32; 7]>(SI)
}

// provenance: wine-data dlls/user32/tests/scroll.c scrollbar_test_default
/// Wine: scroll.c scrollbar_test_default: a window without WS_HSCROLL or WS_VSCROLL has no
/// scroll info (FALSE for both bars) until SetScrollRange of one bar makes both (0..100);
/// with either style both bars have it from creation (DefWindowProc WM_NCCREATE).
#[test]
fn scroll_info_exists_per_style() {
    in_own_process(
        concat!(module_path!(), "::scroll_info_exists_per_style"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            procs(Default::default());
            register(ctx);
            for style in [0, WS_HSCROLL, WS_VSCROLL, WS_HSCROLL | WS_VSCROLL] {
                let h = window(ctx, "scrollinfo", WS_POPUP | style, HWND::null());
                let has = style != 0;
                ask(ctx, 28, SIF_ALL);
                assert_eq!(GetScrollInfo(ctx, h, SB_VERT, SI), has, "style {style:x}");
                ask(ctx, 28, SIF_ALL);
                assert_eq!(GetScrollInfo(ctx, h, SB_HORZ, SI), has, "style {style:x}");
                assert!(SetScrollRange(ctx, h, SB_VERT, 0, 100, false));
                ask(ctx, 28, SIF_ALL);
                assert!(GetScrollInfo(ctx, h, SB_HORZ, SI), "style {style:x}");
                assert_eq!(got(ctx), [28, SIF_ALL, 0, 100, 0, 0, 0]);
                ask(ctx, 28, SIF_ALL);
                assert!(GetScrollInfo(ctx, h, SB_VERT, SI));
            }
        },
    );
}

// provenance: wine-informed dlls/win32u/scroll.c get_scroll_info
/// Wine: get_scroll_info fills only the fMask fields (nTrackPos only for the 28-byte struct,
/// the position when no drag is going on) and is TRUE when fMask asks for any; a cbSize of
/// neither 28 nor 24, or fMask bits outside SIF_ALL|SIF_DISABLENOSCROLL|SIF_RETURNPREV, is
/// FALSE with nothing filled; so is a bar number that is none, or a handle that isn't a window.
#[test]
fn get_scroll_info_fills_the_mask() {
    in_own_process(
        concat!(module_path!(), "::get_scroll_info_fills_the_mask"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            procs(Default::default());
            register(ctx);
            let h = window(ctx, "scrollinfo", WS_POPUP | WS_VSCROLL, HWND::null());
            ctx.memory
                .write::<[u32; 7]>(SI, [28, SIF_ALL, 5, 50, 10, 20, 0]);
            SetScrollInfo(ctx, h, SB_VERT, SI, false);

            ask(ctx, 28, SIF_POS);
            assert!(GetScrollInfo(ctx, h, SB_VERT, SI));
            assert_eq!(got(ctx), [28, SIF_POS, 0xdead, 0xdead, 0xdead, 20, 0xdead]);
            ask(ctx, 28, SIF_RANGE | SIF_PAGE);
            assert!(GetScrollInfo(ctx, h, SB_VERT, SI));
            assert_eq!(
                got(ctx),
                [28, SIF_RANGE | SIF_PAGE, 5, 50, 10, 0xdead, 0xdead]
            );
            ask(ctx, 28, SIF_TRACKPOS);
            assert!(GetScrollInfo(ctx, h, SB_VERT, SI));
            assert_eq!(got(ctx)[6], 20);
            ask(ctx, 24, SIF_TRACKPOS);
            assert!(GetScrollInfo(ctx, h, SB_VERT, SI));
            assert_eq!(got(ctx)[6], 0xdead, "no nTrackPos in a 24-byte SCROLLINFO");
            ask(ctx, 28, 0);
            assert!(!GetScrollInfo(ctx, h, SB_VERT, SI), "nothing asked: FALSE");

            ask(ctx, 20, SIF_ALL);
            assert!(!GetScrollInfo(ctx, h, SB_VERT, SI));
            assert_eq!(got(ctx)[2], 0xdead);
            ask(ctx, 28, 0x20);
            assert!(!GetScrollInfo(ctx, h, SB_VERT, SI));
            ask(ctx, 28, SIF_ALL);
            assert!(!GetScrollInfo(ctx, h, 3, SI), "SB_BOTH");
            ask(ctx, 28, SIF_ALL);
            assert!(!GetScrollInfo(ctx, HWND::from_raw(0x1234), SB_VERT, SI));
        },
    );
}

// provenance: wine-informed dlls/user32/scroll.c GetScrollInfo
/// Wine: dlls/user32/scroll.c GetScrollInfo sends SB_CTL to the window as SBM_GETSCROLLINFO
/// and is TRUE whatever it did; the scroll bar control answers it from its own state
/// (win32u/scroll.c scroll_bar_window_proc -> get_scroll_info SB_CTL), which starts at 0..0.
#[test]
fn sb_ctl_asks_the_control() {
    in_own_process(concat!(module_path!(), "::sb_ctl_asks_the_control"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let sbm = std::rc::Rc::new(std::cell::Cell::new(0));
        procs(sbm.clone());
        register(ctx);
        let top = window(ctx, "scrollinfo", WS_POPUP, HWND::null());
        ask(ctx, 28, SIF_ALL);
        assert!(
            GetScrollInfo(ctx, top, SB_CTL, SI),
            "TRUE whatever the window did"
        );
        assert_eq!(sbm.get(), 1, "SB_CTL is sent to the window");
        assert_eq!(got(ctx)[2], 0xdead, "DefWindowProc fills nothing");

        let bar = window(ctx, "ScrollBar", WS_CHILD, top);
        ask(ctx, 28, SIF_ALL);
        assert!(GetScrollInfo(ctx, bar, SB_CTL, SI));
        assert_eq!(got(ctx), [28, SIF_ALL, 0, 0, 0, 0, 0]);
        ctx.memory
            .write::<[u32; 7]>(SI, [28, SIF_RANGE | SIF_POS, 0, 10, 0, 4, 0]);
        SetScrollInfo(ctx, bar, SB_CTL, SI, false);
        ask(ctx, 28, SIF_ALL);
        assert!(GetScrollInfo(ctx, bar, SB_CTL, SI));
        assert_eq!(got(ctx), [28, SIF_ALL, 0, 10, 0, 4, 4]);
    });
}
