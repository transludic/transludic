//! The window tree: parents and owners as CreateWindowEx sets them, and GetAncestor,
//! GetParent, GetWindow(GW_OWNER) and GetWindowLong(GWL_HWNDPARENT) answering them; and
//! DestroyWindow taking a window's children and owned windows with it.
// provenance: wine-data dlls/user32/tests/win.c test_parent_owner, check_parents (its cases and expected values, attribution only)

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_DESTROY: u32 = 0x0002;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const GWL_STYLE: i32 = -16;
const GWL_HWNDPARENT: i32 = -8;
const GA_PARENT: u32 = 1;
const GA_ROOT: u32 = 2;
const GA_ROOTOWNER: u32 = 3;
const GW_OWNER: u32 = 4;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_TLW_WITH_WSCHILD: u32 = 1406;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 2]>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// The window procedure: records (hwnd, msg); WM_NCCREATE answers TRUE, the rest 0.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push([a[0], a[1]]);
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
        }))
    });
}

fn register(ctx: &mut Context) {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"ToolWindowClass\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// create_tool_window: CreateWindowExA of ToolWindowClass with `style` under `parent`.
fn create(ctx: &mut Context, style: u32, parent: u32) -> u32 {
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
}

/// Wine's check_parents: GA_PARENT, GWL_HWNDPARENT, GetParent, GW_OWNER, GA_ROOT, GA_ROOTOWNER.
#[track_caller]
fn check_parents(ctx: &mut Context, hwnd: u32, want: [u32; 6]) {
    let h = HWND::from_raw(hwnd);
    let got = [
        GetAncestor(ctx, h, GA_PARENT).to_raw(),
        GetWindowLongA(ctx, h, GWL_HWNDPARENT),
        GetParent(ctx, h).to_raw(),
        GetWindow(ctx, hwnd, GW_OWNER),
        GetAncestor(ctx, h, GA_ROOT).to_raw(),
        GetAncestor(ctx, h, GA_ROOTOWNER).to_raw(),
    ];
    assert_eq!(got, want, "window {hwnd:#x}");
}

fn set_style(ctx: &mut Context, hwnd: u32, style: u32) {
    SetWindowLongA(ctx, HWND::from_raw(hwnd), GWL_STYLE, style);
}

/// Wine's test_parent_owner (dlls/user32/tests/win.c): each combination of style and parent.
#[test]
fn parents_and_owners_as_wine() {
    in_own_process(
        concat!(module_path!(), "::parents_and_owners_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx);
            let desktop = GetDesktopWindow(ctx).to_raw();
            let main = create(ctx, 0, 0);
            assert_ne!(main, 0);
            let child = create(ctx, WS_CHILD, main);
            assert_ne!(child, 0);

            // A child without a parent fails.
            set_last_error(0xdead_beef);
            assert_eq!(create(ctx, WS_CHILD, 0), 0);
            assert_eq!(last_error(), ERROR_TLW_WITH_WSCHILD);

            check_parents(ctx, desktop, [0; 6]);

            // A child.
            let t = create(ctx, WS_CHILD, main);
            check_parents(ctx, t, [main, main, main, 0, main, main]);
            set_style(ctx, t, 0);
            check_parents(ctx, t, [main, main, 0, 0, main, t]);
            set_style(ctx, t, WS_POPUP);
            check_parents(ctx, t, [main, main, 0, 0, main, t]);
            set_style(ctx, t, WS_POPUP | WS_CHILD);
            check_parents(ctx, t, [main, main, 0, 0, main, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A child of the desktop.
            let t = create(ctx, WS_CHILD, desktop);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            set_style(ctx, t, WS_POPUP);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            set_style(ctx, t, 0);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A child of a child.
            let t = create(ctx, WS_CHILD, child);
            check_parents(ctx, t, [child, child, child, 0, main, main]);
            set_style(ctx, t, 0);
            check_parents(ctx, t, [child, child, 0, 0, main, t]);
            set_style(ctx, t, WS_POPUP);
            check_parents(ctx, t, [child, child, 0, 0, main, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A top-level window, not owned.
            let t = create(ctx, 0, 0);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            set_style(ctx, t, WS_POPUP);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            set_style(ctx, t, WS_CHILD);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // An owned top-level window.
            let t = create(ctx, 0, main);
            check_parents(ctx, t, [desktop, main, 0, main, t, t]);
            set_style(ctx, t, WS_POPUP);
            check_parents(ctx, t, [desktop, main, main, main, t, main]);
            set_style(ctx, t, WS_CHILD);
            check_parents(ctx, t, [desktop, main, desktop, main, t, desktop]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A popup, not owned.
            let t = create(ctx, WS_POPUP, 0);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            set_style(ctx, t, WS_CHILD);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            set_style(ctx, t, 0);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // An owned popup.
            let t = create(ctx, WS_POPUP, main);
            check_parents(ctx, t, [desktop, main, main, main, t, main]);
            set_style(ctx, t, WS_CHILD);
            check_parents(ctx, t, [desktop, main, desktop, main, t, desktop]);
            set_style(ctx, t, 0);
            check_parents(ctx, t, [desktop, main, 0, main, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // Owned by a child: owned by its top-level window.
            let t = create(ctx, 0, child);
            check_parents(ctx, t, [desktop, main, 0, main, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A popup owned by the desktop: not owned.
            let t = create(ctx, WS_POPUP, desktop);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A popup owned by a child: owned by its top-level window.
            let t = create(ctx, WS_POPUP, child);
            check_parents(ctx, t, [desktop, main, main, main, t, main]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A WS_CHILD popup, not owned, then owned: the same as WS_POPUP alone (Wine:
            // NtUserCreateWindowEx tests (style & (WS_CHILD|WS_POPUP)) == WS_CHILD).
            let t = create(ctx, WS_POPUP | WS_CHILD, 0);
            assert_ne!(t, 0);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));
            let t = create(ctx, WS_POPUP | WS_CHILD, main);
            check_parents(ctx, t, [desktop, main, main, main, t, main]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));
        },
    );
}

/// GetAncestor of something that isn't a window (Wine: NtUserGetAncestor): GA_PARENT is 0 with
/// ERROR_INVALID_WINDOW_HANDLE; GA_ROOT is 0 with no last error (list_window_parents fails at
/// get_win_ptr, which sets none); GA_ROOTOWNER returns the handle as it is
/// (GetParent of it is 0); an unknown flag is 0.
#[test]
fn get_ancestor_of_a_non_window() {
    in_own_process(
        concat!(module_path!(), "::get_ancestor_of_a_non_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let bad = HWND::from_raw(0x1234_5678);
            for (flag, err) in [
                (GA_PARENT, ERROR_INVALID_WINDOW_HANDLE),
                (GA_ROOT, 0xdead_beef),
            ] {
                set_last_error(0xdead_beef);
                assert_eq!(GetAncestor(ctx, bad, flag).to_raw(), 0, "{flag}");
                assert_eq!(last_error(), err, "{flag}");
            }
            assert_eq!(GetAncestor(ctx, bad, GA_ROOTOWNER), bad);
            assert_eq!(GetAncestor(ctx, bad, 4).to_raw(), 0);
            // Creating under it fails.
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx);
            set_last_error(0xdead_beef);
            assert_eq!(create(ctx, WS_CHILD, bad.to_raw()), 0);
            assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        },
    );
}

/// DestroyWindow (Wine: NtUserDestroyWindow): the windows it owns go first, then WM_DESTROY
/// reaches it and then its children, and WM_NCDESTROY its children and then it. None of them is
/// a window afterwards.
#[test]
fn destroy_window_takes_children_and_owned_windows() {
    in_own_process(
        concat!(
            module_path!(),
            "::destroy_window_takes_children_and_owned_windows"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx);
            // (The first top-level window becomes the host window, which stays a window after
            // DestroyWindow: issue 1296. The tree under test is the second one.)
            let _host = create(ctx, 0, 0);
            let main = create(ctx, 0, 0);
            let child = create(ctx, WS_CHILD, main);
            let grandchild = create(ctx, WS_CHILD, child);
            let owned = create(ctx, WS_POPUP, main);
            calls.borrow_mut().clear();
            assert!(DestroyWindow(ctx, HWND::from_raw(main)));
            let order: Vec<[u32; 2]> = calls
                .borrow()
                .iter()
                .copied()
                .filter(|&[_, m]| m == WM_DESTROY || m == WM_NCDESTROY)
                .collect();
            assert_eq!(
                order,
                [
                    [owned, WM_DESTROY],
                    [owned, WM_NCDESTROY],
                    [main, WM_DESTROY],
                    [child, WM_DESTROY],
                    [grandchild, WM_DESTROY],
                    [grandchild, WM_NCDESTROY],
                    [child, WM_NCDESTROY],
                    [main, WM_NCDESTROY],
                ]
            );
            for h in [main, child, grandchild, owned] {
                assert!(!IsWindow(ctx, HWND::from_raw(h)), "{h:#x}");
            }
            // Wine: dlls/win32u/window.c user_destroy_window: a stale handle, and the desktop,
            // fail with ERROR_ACCESS_DENIED.
            for h in [main, GetDesktopWindow(ctx).to_raw()] {
                set_last_error(0xdead_beef);
                assert!(!DestroyWindow(ctx, HWND::from_raw(h)), "{h:#x}");
                assert_eq!(last_error(), ERROR_ACCESS_DENIED, "{h:#x}");
            }
        },
    );
}

/// SetWindowLong(GWL_HWNDPARENT): Wine's test_parent_owner "parent changes". A child's parent
/// changes (the desktop makes it top-level); a top-level window's owner changes, unless the new
/// owner is the window itself, one it owns, or no window: then 0, nothing changes, and no last
/// error (server set_window_owner, called with wine_server_call, which sets none).
#[test]
fn hwndparent_changes_as_wine() {
    in_own_process(
        concat!(module_path!(), "::hwndparent_changes_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx);
            let desktop = GetDesktopWindow(ctx).to_raw();
            let main = create(ctx, 0, 0);
            let main2 = create(ctx, 0, 0);
            let child = create(ctx, WS_CHILD, main);
            let set = |ctx: &mut Context, t: u32, v: u32| {
                SetWindowLongA(ctx, HWND::from_raw(t), GWL_HWNDPARENT, v)
            };

            // Not on the desktop.
            assert_eq!(set(ctx, desktop, main2), 0);
            check_parents(ctx, desktop, [0; 6]);

            // A child window.
            let t = create(ctx, WS_CHILD, main);
            assert_eq!(set(ctx, t, main2), main);
            check_parents(ctx, t, [main2, main2, main2, 0, main2, main2]);
            assert_eq!(set(ctx, t, child), main2);
            check_parents(ctx, t, [child, child, child, 0, main, main]);
            assert_eq!(set(ctx, t, desktop), child);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            // Now a child of the desktop: GWL_HWNDPARENT sets the owner. Itself is refused.
            set_last_error(0xdead_beef);
            assert_eq!(set(ctx, t, t), 0);
            assert_eq!(last_error(), 0xdead_beef);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            assert_eq!(set(ctx, t, child), 0);
            check_parents(ctx, t, [desktop, child, desktop, child, t, desktop]);
            assert_eq!(set(ctx, t, 0), child);
            check_parents(ctx, t, [desktop, 0, desktop, 0, t, desktop]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A top-level window, not owned.
            let t = create(ctx, 0, 0);
            assert_eq!(set(ctx, t, main2), 0);
            check_parents(ctx, t, [desktop, main2, 0, main2, t, t]);
            assert_eq!(set(ctx, t, child), main2);
            check_parents(ctx, t, [desktop, child, 0, child, t, t]);
            assert_eq!(set(ctx, t, 0), child);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));

            // A popup, not owned.
            let t = create(ctx, WS_POPUP, 0);
            assert_eq!(set(ctx, t, main2), 0);
            check_parents(ctx, t, [desktop, main2, main2, main2, t, main2]);
            assert_eq!(set(ctx, t, child), main2);
            check_parents(ctx, t, [desktop, child, child, child, t, main]);
            assert_eq!(set(ctx, t, 0), child);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);

            // An owner cycle is refused (server set_window_owner: "make sure owner is not a
            // successor of window"), as is an owner that names no window.
            let owned = create(ctx, WS_POPUP, t);
            set_last_error(0xdead_beef);
            assert_eq!(set(ctx, t, owned), 0);
            assert_eq!(last_error(), 0xdead_beef);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            set_last_error(0xdead_beef);
            assert_eq!(set(ctx, t, 0x1234_5678), 0);
            assert_eq!(last_error(), 0xdead_beef);
            check_parents(ctx, t, [desktop, 0, 0, 0, t, t]);
            assert!(DestroyWindow(ctx, HWND::from_raw(t)));
        },
    );
}
