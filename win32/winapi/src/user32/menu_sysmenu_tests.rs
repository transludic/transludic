//! GetSystemMenu: Wine's dlls/user32/tests/menu.c system-menu checks (test_menu_ownerdraw /
//! test_system_menu: 508, 1080-1123) against dlls/win32u/menu.c NtUserGetSystemMenu,
//! get_sys_menu and copy_sys_popup.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MII: u32 = 0x1_2000;
const SC_CLOSE: u32 = 0xf060;
const SC_RESTORE: u32 = 0xf120;
const SC_TASKLIST: u32 = 0xf130;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const MF_BYPOSITION: u32 = 0x400;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn window(ctx: &mut Context, style: u32, class_style: u32) -> HWND {
    // A class name per call: a second RegisterClassEx of one name fails (ERROR_CLASS_ALREADY_EXISTS).
    thread_local!(static CALLS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) });
    let n = CALLS.with(|c| {
        let n = c.get();
        c.set(n.wrapping_add(1));
        n
    });
    let mut name = *b"SysMenuClass0\0";
    name[12] = b'0' + n % 10;
    crate::guest::write_bytes(&mut ctx.memory, STR, &name);
    let wcx = STR + 0x100;
    ctx.memory.write::<[u32; 12]>(
        wcx,
        [
            48,
            class_style,
            CALLBACK_4,
            0,
            0,
            0x40_0000,
            0,
            0,
            0,
            0,
            STR,
            0,
        ],
    );
    assert_ne!(RegisterClassExA(ctx, wcx), 0);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == 0x0081);
        }))
    });
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(200),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// The MENUITEMINFOA of `id` (by command) for `mask`, from fType on: [fType, fState, wID,
/// hSubMenu, hbmpChecked, hbmpUnchecked, dwItemData, dwTypeData, cch, hbmpItem, -].
fn item(ctx: &mut Context, menu: u32, id: u32, mask: u32) -> Option<[u32; 11]> {
    ctx.memory.write::<u32>(MII, 48);
    ctx.memory.write::<u32>(MII + 4, mask);
    for i in 2..12 {
        ctx.memory.write::<u32>(MII + 4 * i, 0x8181_8181);
    }
    ctx.memory.write::<u32>(MII + 36, STR + 0x400);
    ctx.memory.write::<u32>(MII + 40, 0x40);
    if !GetMenuItemInfoA(ctx, menu, id, false, MII) {
        return None;
    }
    let mut w = [0u32; 11];
    for (i, v) in w.iter_mut().enumerate() {
        *v = ctx.memory.read::<u32>(MII + 8 + 4 * i as u32);
    }
    Some(w)
}

/// A WS_SYSMENU window has a system menu (style MNS_CHECKORBMP); Restore is a string item,
/// enabled, with HBMMENU_POPUP_RESTORE; Close has HBMMENU_POPUP_CLOSE and is the default
/// item; the same popup comes back each time; revert answers 0 and the next call builds a
/// fresh one. A window without WS_SYSMENU has none.
#[test]
fn system_menu() {
    in_own_process(concat!(module_path!(), "::system_menu"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = window(ctx, WS_SYSMENU | WS_VISIBLE, 0);
        let sys = GetSystemMenu(ctx, hwnd, false);
        assert_ne!(sys, 0);
        assert!(IsMenu(ctx, sys));
        assert_eq!(GetSystemMenu(ctx, hwnd, false), sys);
        assert_eq!(GetMenuItemCount(ctx, sys), 7);

        ctx.memory.write::<[u32; 7]>(MII, [28, 0x10, 0, 0, 0, 0, 0]);
        assert!(GetMenuInfo(ctx, sys, MII));
        assert_eq!(ctx.memory.read::<u32>(MII + 8), 0x0400_0000);

        // fMask MIIM_STATE | MIIM_ID | MIIM_TYPE | MIIM_DATA (1093-1108).
        let r = item(ctx, sys, SC_RESTORE, 0x1 | 0x2 | 0x10 | 0x20).unwrap();
        assert_eq!(r[0] & !0x6000, 0, "a string item");
        assert_eq!(r[1], 0, "enabled");
        assert_eq!(r[2], SC_RESTORE);
        assert_eq!(r[3], 0);
        assert_eq!(r[6], 0);
        assert_ne!(r[8], 0, "cch");
        assert_eq!(r[9], 9, "HBMMENU_POPUP_RESTORE");
        let c = item(ctx, sys, SC_CLOSE, 0x80 | 0x1).unwrap();
        assert_eq!(c[9], 8, "HBMMENU_POPUP_CLOSE");
        assert_eq!(c[1] & 0x1000, 0x1000, "MFS_DEFAULT");

        // SC_TASKLIST by command "exists" for ModifyMenu (Wine menu.c 559/564).
        crate::guest::write_bytes(&mut ctx.memory, STR + 0x200, b"x\0");
        assert!(ModifyMenuA(
            ctx,
            sys,
            SC_TASKLIST,
            0,
            SC_TASKLIST,
            STR + 0x200
        ));
        assert!(!ModifyMenuA(
            ctx,
            sys,
            40,
            MF_BYPOSITION,
            SC_TASKLIST,
            STR + 0x200
        ));

        assert_eq!(GetSystemMenu(ctx, hwnd, true), 0);
        assert!(!IsMenu(ctx, sys));
        let again = GetSystemMenu(ctx, hwnd, false);
        assert_ne!(again, 0);
        assert!(DestroyWindow(ctx, hwnd));
        assert!(!IsMenu(ctx, again), "destroyed with the window");

        let plain = window(ctx, WS_VISIBLE, 0);
        assert_eq!(GetSystemMenu(ctx, plain, false), 0);
    });
}

/// A CS_NOCLOSE class's system menu has no Close (get_sys_menu).
#[test]
fn no_close_class() {
    in_own_process(concat!(module_path!(), "::no_close_class"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = window(ctx, WS_SYSMENU, 0x200);
        let sys = GetSystemMenu(ctx, hwnd, false);
        assert_ne!(sys, 0);
        assert!(item(ctx, sys, SC_CLOSE, 0x2).is_none());
        assert!(item(ctx, sys, SC_RESTORE, 0x2).is_some());
    });
}
