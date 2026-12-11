//! Menus and dialogs after code review (uicov2): the window's menu at creation, the legacy host
//! window's menu, EndDialog's hiding, LoadMenu's string names and the menu depth limit. The
//! expected values come from Wine's implementation, cited per check, never from this
//! implementation's own output.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MF_POPUP: u32 = 0x10;
const MF_BYPOSITION: u32 = 0x400;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn create(ctx: &mut Context, class: u32, style: u32, parent: u32, menu: u32) -> HWND {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        HWND::from_raw(parent),
        menu,
        0x40_0000,
        Ptr::new(0),
    )
}

/// dlls/win32u/window.c NtUserCreateWindowEx: a window that isn't a child gets hMenu as its menu
/// (set_window_menu; a handle that isn't a menu fails the creation); a child's hMenu is its id
/// (GWLP_ID). dlls/user32/menu.c GetMenu reads it back.
#[test]
fn menu_at_creation() {
    in_own_process(concat!(module_path!(), "::menu_at_creation"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let class = cstr(ctx, STR, "static");
        let m = CreateMenu(ctx);
        let top = create(ctx, class, 0x8000_0000, 0, m);
        assert!(!top.is_null());
        assert_eq!(GetMenu(ctx, top), m);
        assert!(
            create(ctx, class, 0x8000_0000, 0, 0x1234).is_null(),
            "not a menu"
        );
        let child = create(ctx, class, 0x4000_0000, top.to_raw(), 77);
        assert!(!child.is_null());
        assert_eq!(GetWindowLongA(ctx, child, -12), 77);
        let plain = create(ctx, class, 0x8000_0000, 0, 0);
        assert_eq!(GetMenu(ctx, plain), 0);
    });
}

/// The legacy host window's CreateWindowEx (no WndInfo) follows NtUserCreateWindowEx: a
/// non-child's hMenu that isn't a menu fails it (ERROR_INVALID_MENU_HANDLE); a menu is kept for
/// GetMenu; a child's hMenu isn't a menu.
#[test]
fn host_window_menu() {
    in_own_process(concat!(module_path!(), "::host_window_menu"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let m = CreateMenu(ctx);
        set_last_error(0);
        assert_eq!(super::menu::host_create_menu(0x8000_0000, 0x1234), Err(()));
        assert_eq!(last_error(), 1401);
        assert_eq!(super::menu::host_create_menu(0x8000_0000, m), Ok(m));
        assert_eq!(super::menu::host_create_menu(0, m), Ok(m), "overlapped");
        assert_eq!(
            super::menu::host_create_menu(0x4000_0000, 0x1234),
            Ok(0),
            "a child: its id"
        );
        assert_eq!(super::menu::host_create_menu(0x8000_0000, 0), Ok(0));
    });
}

/// dlls/win32u/window.c destroy_window: a top-level window's menu is destroyed with it.
#[test]
fn menu_destroyed_with_window() {
    in_own_process(
        concat!(module_path!(), "::menu_destroyed_with_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let class = cstr(ctx, STR, "static");
            let m = CreateMenu(ctx);
            let top = create(ctx, class, 0x8000_0000, 0, m);
            assert!(!top.is_null());
            assert!(DestroyWindow(ctx, top));
            assert!(!IsMenu(ctx, m));
        },
    );
}

/// dlls/user32/class.c CLASS_SetMenuNameA: RegisterClass copies lpszMenuName; the program's
/// buffer changing afterwards doesn't change the class's (GetClassLong(GCL_MENUNAME) reads the
/// copy). An ordinal is kept as is.
#[test]
fn class_menu_name_copied() {
    in_own_process(concat!(module_path!(), "::class_menu_name_copied"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let menu_name = cstr(ctx, STR + 0x100, "MYMENU");
        let name = cstr(ctx, STR + 0x200, "MenuNameClass");
        let wcx = STR + 0x300;
        ctx.memory.write::<[u32; 12]>(
            wcx,
            [
                48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, menu_name, name, 0,
            ],
        );
        assert_ne!(RegisterClassExA(ctx, wcx), 0);
        cstr(ctx, menu_name, "OTHER!");
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, _a| {
                ctx.cpu.regs.eax = 1;
            }))
        });
        let class = cstr(ctx, STR + 0x400, "MenuNameClass");
        // (No MYMENU resource: the window gets no menu; it is still made.)
        let hwnd = create(ctx, class, 0x8000_0000, 0, 0);
        assert!(!hwnd.is_null());
        let copy = GetClassLongA(ctx, hwnd, -8);
        assert_ne!(copy, menu_name);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, copy, 7),
            Some(&b"MYMENU\0"[..])
        );

        let name2 = cstr(ctx, STR + 0x500, "OrdinalMenuClass");
        ctx.memory.write::<[u32; 12]>(
            wcx,
            [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 7, name2, 0],
        );
        assert_ne!(RegisterClassExA(ctx, wcx), 0);
        let class2 = cstr(ctx, STR + 0x600, "OrdinalMenuClass");
        let hwnd2 = create(ctx, class2, 0x8000_0000, 0, 0);
        assert_eq!(GetClassLongA(ctx, hwnd2, -8), 7);
    });
}

/// dlls/user32/dialog.c EndDialog hides the dialog with SetWindowPos(SWP_HIDEWINDOW |
/// SWP_NOACTIVATE): no WM_SHOWWINDOW and no WM_ACTIVATE reach it.
#[test]
fn end_dialog_hides_quietly() {
    in_own_process(
        concat!(module_path!(), "::end_dialog_hides_quietly"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u32>::new()));
            let s2 = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    s2.borrow_mut().push(a[1]);
                    ctx.cpu.regs.eax = 1;
                }))
            });
            let dlg = CreateDialogParamA(ctx, 0x40_0000, 0, HWND::null(), CALLBACK_4, 0);
            assert!(!dlg.is_null());
            ShowWindow(ctx, dlg, 5);
            seen.borrow_mut().clear();
            assert!(EndDialog(ctx, dlg, 1));
            assert!(!IsWindowVisible(ctx, dlg));
            let msgs = seen.borrow();
            assert!(!msgs.contains(&0x18), "WM_SHOWWINDOW: {msgs:x?}");
            assert!(!msgs.contains(&0x06), "WM_ACTIVATE: {msgs:x?}");
        },
    );
}

/// dlls/kernelbase/loader.c get_res_nameW with RtlUnicodeStringToInteger (base 10): "#5",
/// "#12abc" (digits up to the first non-digit), "# 12" (white space skipped) and "#abc" or "#"
/// (no digits: 0) are ids, here with no such menu (ERROR_RESOURCE_NAME_NOT_FOUND); a value with
/// a high word ("#70000", "#-1") is ERROR_INVALID_PARAMETER.
#[test]
fn load_menu_names() {
    in_own_process(concat!(module_path!(), "::load_menu_names"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        for name in ["#5", "#12abc", "# 12", "#abc", "#"] {
            set_last_error(0);
            let n = cstr(ctx, STR, name);
            assert_eq!(LoadMenuA(ctx, 0x40_0000, n), 0, "{name}");
            assert_eq!(last_error(), 1814, "{name}");
        }
        for name in ["#70000", "#-1"] {
            set_last_error(0);
            let n = cstr(ctx, STR, name);
            assert_eq!(LoadMenuA(ctx, 0x40_0000, n), 0, "{name}");
            assert_eq!(last_error(), 87, "{name}");
        }
    });
}

/// dlls/win32u/menu.c set_menu_item_info: a popup whose hierarchy is deeper than MAXMENUDEPTH
/// (30) or loops is refused (FALSE; inserted, the item is removed; modified, it keeps no
/// submenu).
#[test]
fn menu_depth_limit() {
    in_own_process(concat!(module_path!(), "::menu_depth_limit"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let m = CreatePopupMenu(ctx);
        assert!(!AppendMenuA(ctx, m, MF_POPUP, m, 0), "a menu inside itself");
        assert_eq!(GetMenuItemCount(ctx, m), 0);

        let c: Vec<u32> = (0..40).map(|_| CreatePopupMenu(ctx)).collect();
        let mut ok = Vec::new();
        for k in (0..39).rev() {
            ok.push((k, AppendMenuA(ctx, c[k], MF_POPUP, c[k + 1], 0)));
        }
        for (k, r) in ok {
            // depth(c[k + 1]) is 39 - k while the chain holds: the insert at k = 8 (depth 31)
            // fails; c[8] stays empty, so the ones above it nest shallowly again.
            assert_eq!(r, k != 8, "level {k}");
        }

        // ModifyMenu making a loop: FALSE, and the item is no popup afterwards.
        let a = CreatePopupMenu(ctx);
        let b = CreatePopupMenu(ctx);
        assert!(AppendMenuA(ctx, a, MF_POPUP, b, 0));
        let t = cstr(ctx, STR, "x");
        assert!(AppendMenuA(ctx, b, 0, 1, t));
        assert!(!ModifyMenuA(ctx, b, 0, MF_BYPOSITION | MF_POPUP, a, t));
        assert_eq!(GetSubMenu(ctx, b, 0), 0);
    });
}
