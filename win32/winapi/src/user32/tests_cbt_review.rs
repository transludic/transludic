//! WH_CBT HCBT_CREATEWND review round 1 (uicbt-fixes): the hook's CREATESTRUCT edits, a refused
//! creation and the caller's menu, a hook that destroys the new window, and the CBT codes not
//! delivered. Expected values from Wine's dlls/win32u/window.c create_window (NtUserCreateWindowEx),
//! cited per test.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WH_CBT: i32 = 5;
const HCBT_CREATEWND: u32 = 3;
const WM_NCCREATE: u32 = 0x0081;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RECTP: u32 = 0x1_0a00;

type Handler = std::rc::Rc<dyn Fn(&mut Context, u32, [u32; 5])>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// ON_CALLBACK running `h`, put back before it runs (a hook's DestroyWindow re-enters).
fn reentrant(h: Handler) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            reentrant(h.clone());
            h(ctx, addr, a);
        }))
    });
}

fn register(ctx: &mut Context) {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"CbtReview\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// A top-level window at 0,0, 100x100, with `menu`.
fn create(ctx: &mut Context, menu: u32) -> u32 {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR + 0x400),
        Ptr::new(0),
        0,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        menu,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

/// Wine: create_window goes on from the hook's CREATESTRUCT: the window rect is cs.x, cs.y,
/// cs.cx, cs.cy (SetRect of new_rects.window), cs.hMenu is the window's menu (set_window_menu),
/// and WM_NCCREATE gets that CREATESTRUCT (lpCreateParams included).
#[test]
fn hook_createstruct_edits_are_applied() {
    in_own_process(
        concat!(module_path!(), "::hook_createstruct_edits_are_applied"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let menu = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let nccreate = std::rc::Rc::new(std::cell::Cell::new([0u32; 12]));
            let (m, nc) = (menu.clone(), nccreate.clone());
            reentrant(std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
                if addr == CALLBACK_3 {
                    if a[0] == HCBT_CREATEWND {
                        let lpcs = ctx.memory.read::<u32>(a[2]);
                        ctx.memory.write::<u32>(lpcs, 0x1234); // lpCreateParams
                        ctx.memory.write::<u32>(lpcs + 8, m.get()); // hMenu
                        ctx.memory.write::<[i32; 4]>(lpcs + 16, [60, 50, 9, 7]); // cy cx y x
                    }
                    ctx.cpu.regs.eax = 0;
                } else {
                    if a[1] == WM_NCCREATE {
                        nc.set(ctx.memory.read::<[u32; 12]>(a[3]));
                    }
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
                }
            }));
            register(ctx);
            menu.set(CreateMenu(ctx));
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            let hwnd = create(ctx, 0);
            assert_ne!(hwnd, 0);
            assert!(GetWindowRect(ctx, HWND::from_raw(hwnd), Ptr::new(RECTP)));
            // The window is the hook's cs, kept within its track sizes (issue 1447): 50 wide is
            // grown to SM_CXMINTRACK (112), as Windows does. Wine: dlls/win32u/window.c
            // NtUserCreateWindowEx clamps cx/cy to get_min_max_info's track sizes after
            // HCBT_CREATEWND; dlls/user32/tests/win.c test_thick_child_size (a 0x0 framed
            // window comes out SM_CXMINTRACK x SM_CYMINTRACK). cs itself keeps 50 (below).
            assert_eq!(ctx.memory.read::<[i32; 4]>(RECTP), [7, 9, 7 + 112, 69]);
            assert_eq!(GetMenu(ctx, HWND::from_raw(hwnd)), menu.get());
            let cs = nccreate.get();
            assert_eq!(cs[0], 0x1234);
            assert_eq!(cs[2], menu.get());
            assert_eq!(cs[4..8], [60, 50, 9, 7]);
        },
    );
}

/// Wine: a hook's refusal frees the new window's handle and returns 0 (free_window_handle):
/// the caller's hMenu is untouched.
#[test]
fn refused_creation_keeps_the_callers_menu() {
    in_own_process(
        concat!(module_path!(), "::refused_creation_keeps_the_callers_menu"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            reentrant(std::rc::Rc::new(|ctx: &mut Context, addr, a| {
                ctx.cpu.regs.eax = if addr == CALLBACK_3 {
                    (a[0] == HCBT_CREATEWND) as u32
                } else {
                    (a[1] == WM_NCCREATE) as u32
                };
            }));
            register(ctx);
            let menu = CreateMenu(ctx);
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            assert_eq!(create(ctx, menu), 0);
            assert!(IsMenu(ctx, menu));
        },
    );
}

/// Wine: after the hook, create_window's get_win_ptr(hwnd) fails for a window the hook
/// destroyed: NULL, and no WM_NCCREATE. The same for a dialog (made by CreateWindowEx in Wine).
#[test]
fn hook_destroying_the_window_fails_creation() {
    in_own_process(
        concat!(
            module_path!(),
            "::hook_destroying_the_window_fails_creation"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let nccreates = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let n = nccreates.clone();
            reentrant(std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
                if addr == CALLBACK_3 {
                    if a[0] == HCBT_CREATEWND {
                        DestroyWindow(ctx, HWND::from_raw(a[1]));
                    }
                    ctx.cpu.regs.eax = 0;
                } else {
                    let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                    if a[1] == WM_NCCREATE {
                        n.set(n.get() + 1);
                    }
                    ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                }
            }));
            register(ctx);
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            assert_eq!(create(ctx, 0), 0);
            assert_eq!(nccreates.get(), 0);
            assert!(create_dialog(ctx, 0, CALLBACK_4, 0, false, Some(1)).is_null());
        },
    );
}

/// WH_CBT codes other than HCBT_CREATEWND, HCBT_DESTROYWND, HCBT_SYSCOMMAND and HCBT_ACTIVATE
/// (SETFOCUS, MINMAX, MOVESIZE...) are never delivered: installing a WH_CBT hook says so.
#[test]
fn undelivered_cbt_codes_are_reported() {
    in_own_process(
        concat!(module_path!(), "::undelivered_cbt_codes_are_reported"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|s| s.2.contains("(no HCBT_SETFOCUS")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

/// Wine: dlls/user32/tests/win.c cbt_hook_proc (HCBT_CREATEWND): during the hook the window's
/// GWL_STYLE is the CREATESTRUCT's style without WS_VISIBLE, and GW_HWNDPREV and GW_HWNDNEXT
/// are 0 (dlls/win32u/window.c NtUserCreateWindowEx: style = cs.style & ~WS_VISIBLE, and
/// server/window.c create_window keeps it on the parent's unlinked list until after
/// WM_NCCREATE). Once made, the window is shown and linked: a child below its siblings, a
/// top-level window above the others.
#[test]
fn hook_sees_window_hidden_and_unlinked() {
    in_own_process(
        concat!(module_path!(), "::hook_sees_window_hidden_and_unlinked"),
        || {
            const WS_CHILD: u32 = 0x4000_0000;
            const WS_VISIBLE: u32 = 0x1000_0000;
            const GWL_STYLE: i32 = -16;
            const GW_HWNDNEXT: u32 = 2;
            const GW_HWNDPREV: u32 = 3;
            let mut ctx = context();
            let ctx = &mut ctx;
            // (lpcs->style, GWL_STYLE, GW_HWNDPREV, GW_HWNDNEXT) seen by the hook.
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<[u32; 4]>::new()));
            let s = seen.clone();
            reentrant(std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
                if addr == CALLBACK_3 {
                    if a[0] == HCBT_CREATEWND {
                        let lpcs = ctx.memory.read::<u32>(a[2]);
                        let h = HWND::from_raw(a[1]);
                        s.borrow_mut().push([
                            ctx.memory.read::<u32>(lpcs + 32),
                            GetWindowLongA(ctx, h, GWL_STYLE),
                            GetWindow(ctx, a[1], GW_HWNDPREV),
                            GetWindow(ctx, a[1], GW_HWNDNEXT),
                        ]);
                    }
                    ctx.cpu.regs.eax = 0;
                } else {
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
                }
            }));
            register(ctx);
            let make = |ctx: &mut Context, style: u32, parent: u32| {
                CreateWindowExA(
                    ctx,
                    0,
                    Ptr::new(STR + 0x400),
                    Ptr::new(0),
                    style,
                    0,
                    0,
                    CW::from_abi(100),
                    CW::from_abi(100),
                    HWND::from_raw(parent),
                    0,
                    0x40_0000,
                    Ptr::new(0),
                )
                .to_raw()
            };
            let top1 = make(ctx, WS_VISIBLE, 0);
            let child1 = make(ctx, WS_CHILD | WS_VISIBLE, top1);
            assert!(top1 != 0 && child1 != 0);
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            let child2 = make(ctx, WS_CHILD | WS_VISIBLE, top1);
            let top2 = make(ctx, WS_VISIBLE, 0);
            assert!(child2 != 0 && top2 != 0);
            let seen = seen.borrow();
            assert_eq!(seen.len(), 2);
            for (i, [cs_style, style, prev, next]) in seen.iter().copied().enumerate() {
                assert_eq!(cs_style & WS_VISIBLE, WS_VISIBLE, "window {i}: cs style");
                assert_eq!(style, cs_style & !WS_VISIBLE, "window {i}: GWL_STYLE");
                assert_eq!((prev, next), (0, 0), "window {i}: GW_HWNDPREV/NEXT");
            }
            assert!(IsWindowVisible(ctx, HWND::from_raw(child2)));
            assert!(IsWindowVisible(ctx, HWND::from_raw(top2)));
            assert_eq!(GetWindow(ctx, child2, GW_HWNDPREV), child1);
            assert_eq!(GetWindow(ctx, top2, GW_HWNDNEXT), top1);
        },
    );
}
