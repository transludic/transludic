//! MDI (issue 1472): DefFrameProcA, the MDIClient class, WM_MDICREATE/WM_MDIGETACTIVE/
//! WM_MDIDESTROY and CreateWindowEx's WS_EX_MDICHILD rules. Ported from Wine's
//! dlls/user32/tests/win.c test_mdi (the frame's CreateWindowEx, asserted at win.c:2617) and
//! test_MDI_create (win.c:1860-1888, 2094-2102); expected values from there.

use runtime::Context;
use std::cell::Cell;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WM_CREATE: u32 = 0x0001;
const WM_MDICREATE: u32 = 0x0220;
const WM_MDIDESTROY: u32 = 0x0221;
const WM_MDIGETACTIVE: u32 = 0x0229;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_MDICHILD: u32 = 0x40;
const CW_USEDEFAULT: u32 = 0x8000_0000;
const GWL_STYLE: i32 = -16;
const GWLP_ID: i32 = -12;
const HINST: u32 = 0x40_0000;

const FRAME_CLASS: u32 = 0x1_0000;
const CHILD_CLASS: u32 = 0x1_0020;
const MDICLIENT: u32 = 0x1_0040;
const TITLE: u32 = 0x1_0060;
const WCX: u32 = 0x1_0100;
const CLIENT_CS: u32 = 0x1_0200;
const MDI_CS: u32 = 0x1_0300;
/// The MDICREATESTRUCT lParam the child is created with (Wine's mdi_lParam_test_message).
const CHILD_PARAM: u32 = 0x1234_5678;

thread_local! {
    /// The MDICREATESTRUCT's lParam the child's WM_CREATE saw.
    static CREATE_PARAM: Cell<u32> = const { Cell::new(0) };
}

/// Every window's procedure: DefMDIChildProcA for a child of an MDI client, else (the frame)
/// DefFrameProcA with no client, as Wine's mdi_main_wnd_procA (its mdi_client is never set).
fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            let [hwnd, msg, w, l, _] = a;
            let parent = GetParent(ctx, HWND::from_raw(hwnd)).to_raw();
            ctx.cpu.regs.eax = if super::mdi::is_client(parent) {
                if msg == WM_CREATE {
                    // CREATESTRUCT.lpCreateParams: the MDICREATESTRUCT; its lParam (+32).
                    let mdi_cs = ctx.memory.read::<u32>(l);
                    CREATE_PARAM.with(|c| c.set(ctx.memory.read::<u32>(mdi_cs + 32)));
                }
                DefMDIChildProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l)
            } else {
                DefFrameProcA(
                    ctx,
                    HWND::from_raw(hwnd),
                    HWND::null(),
                    msg.try_into(),
                    w,
                    l,
                )
            };
        }))
    });
    ctx
}

fn register(ctx: &mut Context, name: u32) {
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, HINST, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

fn create(ctx: &mut Context, ex: u32, class: u32, style: u32, parent: HWND, param: u32) -> HWND {
    CreateWindowExA(
        ctx,
        ex,
        Ptr::new(class),
        Ptr::new(TITLE),
        style,
        0,
        0,
        CW::from_abi(300),
        CW::from_abi(200),
        parent,
        0,
        HINST,
        Ptr::new(param),
    )
}

fn setup(ctx: &mut Context) -> (HWND, HWND) {
    crate::guest::write_bytes(&mut ctx.memory, FRAME_CLASS, b"MDI_parent_Class\0");
    crate::guest::write_bytes(&mut ctx.memory, CHILD_CLASS, b"MDI_child_Class_1\0");
    crate::guest::write_bytes(&mut ctx.memory, MDICLIENT, b"mdiclient\0");
    crate::guest::write_bytes(&mut ctx.memory, TITLE, b"MDI child\0");
    register(ctx, FRAME_CLASS);
    register(ctx, CHILD_CLASS);
    // win.c:2611-2617: the frame (its procedure DefFrameProcA) is created.
    let frame = create(
        ctx,
        0,
        FRAME_CLASS,
        WS_CAPTION | WS_SYSMENU,
        HWND::null(),
        0,
    );
    assert!(
        !frame.is_null(),
        "the MDI frame (DefFrameProcA) was not created"
    );
    // CLIENTCREATESTRUCT: hWindowMenu 0, idFirstChild 1 (win.c:2624-2625).
    ctx.memory.write::<[u32; 2]>(CLIENT_CS, [0, 1]);
    let client = create(ctx, 0, MDICLIENT, WS_CHILD, frame, CLIENT_CS);
    assert!(!client.is_null(), "MDI client creation failed");
    (frame, client)
}

/// Wine: dlls/user32/tests/win.c test_mdi (win.c:2611-2617): DefFrameProcA answers the frame's
/// WM_NCCREATE as DefWindowProcA, so its CreateWindowEx succeeds.
#[test]
fn def_frame_proc_creates_the_frame() {
    in_own_process(
        concat!(module_path!(), "::def_frame_proc_creates_the_frame"),
        || {
            let mut ctx = context();
            setup(&mut ctx);
        },
    );
}

/// Wine: dlls/user32/tests/win.c test_MDI_create (win.c:1871-1888): WM_MDICREATE makes a
/// visible child with the first id, whose WM_CREATE gets an MDICREATESTRUCT with the caller's
/// lParam; WM_MDIGETACTIVE is that child; WM_MDIDESTROY destroys it.
#[test]
fn mdi_create_activate_destroy() {
    in_own_process(
        concat!(module_path!(), "::mdi_create_activate_destroy"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (_frame, client) = setup(ctx);
            // MDICREATESTRUCTA: szClass, szTitle, hOwner, x, y, cx, cy, style, lParam.
            ctx.memory.write::<[u32; 9]>(
                MDI_CS,
                [
                    CHILD_CLASS,
                    TITLE,
                    HINST,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    0,
                    CHILD_PARAM,
                ],
            );
            let child = SendMessageA(ctx, client, WM_MDICREATE, 0, MDI_CS);
            assert_ne!(child, 0, "MDI child creation failed");
            let child_h = HWND::from_raw(child);
            assert_eq!(
                CREATE_PARAM.with(Cell::get),
                CHILD_PARAM,
                "wrong mdi_cs->lParam"
            );
            assert_eq!(GetWindowLongA(ctx, child_h, GWLP_ID), 1, "wrong child id");
            let style = GetWindowLongA(ctx, child_h, GWL_STYLE);
            assert_eq!(style & (WS_CHILD | WS_VISIBLE), WS_CHILD | WS_VISIBLE);
            let active = SendMessageA(ctx, client, WM_MDIGETACTIVE, 0, 0);
            assert_eq!(active, child, "WM_MDIGETACTIVE should be the visible child");
            SendMessageA(ctx, client, WM_MDIDESTROY, child, 0);
            assert!(!IsWindow(ctx, child_h), "WM_MDIDESTROY failed");
            assert_eq!(SendMessageA(ctx, client, WM_MDIGETACTIVE, 0, 0), 0);
        },
    );
}

/// Wine: dlls/user32/tests/win.c test_MDI_create (win.c:2094-2102): WS_EX_MDICHILD with a
/// parent that isn't an MDI client fails; CreateMDIWindowA likewise.
#[test]
fn mdi_child_needs_an_mdi_client() {
    in_own_process(
        concat!(module_path!(), "::mdi_child_needs_an_mdi_client"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (frame, client) = setup(ctx);
            let child = create(ctx, WS_EX_MDICHILD, CHILD_CLASS, WS_CHILD, frame, 0);
            assert!(
                child.is_null(),
                "WS_EX_MDICHILD with a non-client parent should fail"
            );
            let w = CreateMDIWindowA(
                ctx,
                CHILD_CLASS,
                TITLE,
                0,
                0,
                0,
                100,
                100,
                frame.to_raw(),
                HINST,
                0,
            );
            assert_eq!(w, 0);
            // With the client as parent it works, and WS_POPUP is dropped (win.c:1900-1915,
            // the client without MDIS_ALLCHILDSTYLES).
            let c = CreateMDIWindowA(
                ctx,
                CHILD_CLASS,
                TITLE,
                WS_POPUP,
                0,
                0,
                100,
                100,
                client.to_raw(),
                HINST,
                0,
            );
            assert_ne!(c, 0, "MDI child creation failed");
            let style = GetWindowLongA(ctx, HWND::from_raw(c), GWL_STYLE);
            assert_eq!(style & (WS_POPUP | WS_CHILD), WS_CHILD);
        },
    );
}

/// Wine: dlls/user32/mdi.c MDI_CalcDefaultChildPos (lines 235-257), its INT arithmetic: nstagger
/// = height / (3 * spacing); size = client - nstagger * spacing; position = spacing *
/// (total % (nstagger + 1)). Expected values worked from that formula; out-of-range values wrap
/// as Wine's 32-bit int arithmetic does on x86 (and a zero divisor gives 0, not a fault).
#[test]
fn mdi_default_child_pos_staggers_as_wine() {
    use super::mdi::stagger_pos;
    // spacing 21 (e.g. SM_CYCAPTION 19 + SM_CYFRAME 3 - 1), client 600x400: nstagger 400/63 = 6.
    assert_eq!(stagger_pos(21, 600, 400, 0), [0, 0, 474, 274]);
    assert_eq!(stagger_pos(21, 600, 400, 3), [63, 63, 474, 274]);
    // total wraps at nstagger + 1 = 7.
    assert_eq!(stagger_pos(21, 600, 400, 8), [21, 21, 474, 274]);
    // A client lower than 3 * spacing: no stagger, the whole client.
    assert_eq!(stagger_pos(21, 100, 50, 5), [0, 0, 100, 50]);
    // Extreme values wrap (no panic): width i32::MIN + 5 minus 1 * 21.
    assert_eq!(
        stagger_pos(21, i32::MIN + 5, 63, 1),
        [21, 21, i32::MAX - 15, 42]
    );
    // A degenerate spacing of 0: the divisor is 0, no stagger.
    assert_eq!(stagger_pos(0, 10, 10, 3), [0, 0, 10, 10]);
    // i32::MAX spacing: 3 * spacing wraps to i32::MAX - 2 (as Wine's int multiply).
    assert_eq!(
        stagger_pos(i32::MAX, 10, i32::MAX, 1),
        [i32::MAX, i32::MAX, 10i32.wrapping_sub(i32::MAX), 0]
    );
}
