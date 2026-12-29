//! The Longest Journey's user32 gaps: CreateIcon, RealChildWindowFromPoint (and
//! ChildWindowFromPoint/Ex, the same search), CreateMDIWindowA/W. Wine's conformance tests for
//! these need what isn't here (GetIconInfo's bitmaps, an MDI client, group boxes'
//! HTTRANSPARENT hit test), so the expected values come from Wine's implementation, cited per
//! test, apart from the checks ported from dlls/user32/tests/cursoricon.c test_CreateIcon.
// Test code ported from Wine (dlls/user32/tests/cursoricon.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const BITS: u32 = 0x1_2000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_EX_TRANSPARENT: u32 = 0x20;
const CWP_ALL: u32 = 0;
const CWP_SKIPINVISIBLE: u32 = 1;
const CWP_SKIPDISABLED: u32 = 2;
const CWP_SKIPTRANSPARENT: u32 = 4;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// The window procedure for every test window: DefWindowProcA.
fn def_proc() {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, addr, a| {
            assert_eq!(addr, CALLBACK_4);
            let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
            ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
        }))
    });
}

fn class(ctx: &mut Context) {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"TljGaps\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

fn create(ctx: &mut Context, ex: u32, style: u32, rect: [i32; 4], parent: u32) -> u32 {
    let [x, y, w, h] = rect;
    let hwnd = CreateWindowExA(
        ctx,
        ex,
        Ptr::new(STR),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        HWND::from_raw(parent),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw();
    assert_ne!(hwnd, 0);
    hwnd
}

// provenance: wine-data dlls/user32/tests/cursoricon.c test_CreateIcon
/// Wine: cursoricon.c test_CreateIcon: a 1-bpp and a display-depth icon from AND/XOR planes are
/// created (non-NULL); dlls/user32/cursoricon.c CreateIcon is CreateIconIndirect of them, a
/// handle of its own each. DestroyIcon of one is TRUE.
#[test]
fn create_icon_gives_distinct_handles() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_icon_gives_distinct_handles"),
        create_icon_gives_distinct_handles_body,
    );
}

fn create_icon_gives_distinct_handles_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let bits: Vec<u8> = (0..1024u32).map(|i| (111 * i) as u8).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, BITS, &bits));
    let mono = CreateIcon(ctx, 0, 16, 16, 1, 1, BITS, BITS + 16 * 16 / 8);
    assert_ne!(mono, 0);
    let color = CreateIcon(ctx, 0, 16, 16, 1, 32, BITS, BITS);
    assert_ne!(color, 0);
    assert_ne!(mono, color);
    // Not one of LoadIconA's handles (0xc_0000 | id).
    assert_ne!(mono & 0xffff_0000, 0xc_0000);
    assert_eq!(DestroyIcon(ctx, mono), 1);
}

/// Wine: dlls/win32u/window.c NtUserChildWindowFromPointEx (RealChildWindowFromPoint is it
/// with CWP_SKIPTRANSPARENT | CWP_SKIPINVISIBLE; ChildWindowFromPoint with CWP_ALL): a point
/// outside the parent's client area is NULL, as is a parent that isn't a window; else the
/// first child in z-order (the first created on top) whose rect has the point and that the
/// flags don't skip, or the parent itself. Disabled children aren't skipped by
/// RealChildWindowFromPoint. (Windows also skips group boxes and HTTRANSPARENT children there,
/// user32/tests/win.c test_child_window_from_point's todo_wine rows; Wine doesn't, nor we.)
#[test]
fn child_window_from_point() {
    in_own_process(concat!(module_path!(), "::child_window_from_point"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        def_proc();
        class(ctx);
        let parent = create(ctx, 0, WS_POPUP | WS_VISIBLE, [100, 100, 200, 200], 0);
        let cover = [0, 0, 100, 100];
        let invisible = create(ctx, 0, WS_CHILD, cover, parent);
        let transparent = create(ctx, WS_EX_TRANSPARENT, WS_CHILD | WS_VISIBLE, cover, parent);
        let disabled = create(ctx, 0, WS_CHILD | WS_VISIBLE | WS_DISABLED, cover, parent);
        let plain = create(ctx, 0, WS_CHILD | WS_VISIBLE, cover, parent);

        // (Client coordinates.)
        assert_eq!(
            RealChildWindowFromPoint(ctx, parent, crate::point_arg(50, 50)),
            disabled
        );
        assert_eq!(
            ChildWindowFromPoint(ctx, parent, crate::point_arg(50, 50)),
            invisible
        );
        assert_eq!(
            ChildWindowFromPointEx(ctx, parent, crate::point_arg(50, 50), CWP_ALL),
            invisible
        );
        assert_eq!(
            ChildWindowFromPointEx(ctx, parent, crate::point_arg(50, 50), CWP_SKIPINVISIBLE),
            transparent
        );
        let skip_all = CWP_SKIPINVISIBLE | CWP_SKIPDISABLED | CWP_SKIPTRANSPARENT;
        assert_eq!(
            ChildWindowFromPointEx(ctx, parent, crate::point_arg(50, 50), skip_all),
            plain
        );
        // A rect's right and bottom edges are outside it (PtInRect).
        assert_eq!(
            RealChildWindowFromPoint(ctx, parent, crate::point_arg(100, 50)),
            parent
        );
        // In the client area but on no child: the parent.
        assert_eq!(
            RealChildWindowFromPoint(ctx, parent, crate::point_arg(150, 150)),
            parent
        );
        // Outside the client area, or no window: NULL.
        assert_eq!(
            RealChildWindowFromPoint(ctx, parent, crate::point_arg(200, 50)),
            0
        );
        assert_eq!(
            RealChildWindowFromPoint(ctx, parent, crate::point_arg(-1, 50)),
            0
        );
        assert_eq!(
            RealChildWindowFromPoint(ctx, 0, crate::point_arg(50, 50)),
            0
        );
        assert_eq!(
            RealChildWindowFromPoint(ctx, 0x0bad_0000, crate::point_arg(50, 50)),
            0
        );
    });
}

/// Wine: dlls/user32/mdi.c CreateMDIWindowA/W are CreateWindowEx(WS_EX_MDICHILD, ...), which
/// (dlls/user32/win.c WIN_CreateWindowEx) is NULL when the parent isn't an MDI client, as this
/// frame isn't: NULL, and no window is made (tests_mdi.rs has an MDI client's).
#[test]
fn create_mdi_window_needs_an_mdi_client() {
    in_own_process(
        concat!(module_path!(), "::create_mdi_window_needs_an_mdi_client"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            def_proc();
            class(ctx);
            let frame = create(ctx, 0, WS_POPUP | WS_VISIBLE, [0, 0, 300, 300], 0);
            let a = CreateMDIWindowA(ctx, STR, 0, 0, 0, 0, 100, 100, frame, 0x40_0000, 0);
            assert_eq!(a, 0);
            let wide: Vec<u8> = "TljGaps\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, STR + 0x100, &wide);
            let w = CreateMDIWindowW(ctx, STR + 0x100, 0, 0, 0, 0, 100, 100, frame, 0x40_0000, 0);
            assert_eq!(w, 0);
            // The frame has no children.
            assert_eq!(
                ChildWindowFromPoint(ctx, frame, crate::point_arg(50, 50)),
                frame
            );
        },
    );
}
