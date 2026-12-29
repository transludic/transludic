//! The menu bar's layout (issue 1439): GetMenuBarInfo, GetMenuItemRect and MenuItemFromPoint
//! for a window's menu, whose items sit on the one SM_CYMENU line above the client area.
//! Ported from Wine's dlls/user32/tests/menu.c test_getmenubarinfo and test_GetMenuItemRect.
//! The whole bar's rcBar (item 0) takes Windows' value, which Wine marks todo_wine: from the
//! first item's left and top to the window's right less the same margin, the items' height.

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const TEXT: u32 = 0x1_0100;
const WCX: u32 = 0x1_1000;
const MBI: u32 = 0x1_2000;
const RC: u32 = 0x1_2100;
const PT: u32 = 0x1_2200;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const OBJID_MENU: i32 = -3;
const OBJID_CLIENT: i32 = -4;
const MF_STRING: u32 = 0;
const MF_POPUP: u32 = 0x10;
const DEADBEEF: u32 = 0xdead_beef;

fn text(ctx: &mut runtime::Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn rect(ctx: &runtime::Context, at: u32) -> [i32; 4] {
    ctx.memory.read(at)
}

/// GetMenuBarInfo into MBI (cbSize `size`): the result, rcBar and hMenu.
fn bar_info(
    ctx: &mut runtime::Context,
    hwnd: HWND,
    id: i32,
    item: i32,
    size: u32,
) -> (bool, [i32; 4], u32) {
    ctx.memory
        .write::<[u32; 8]>(MBI, [size, 0, 0, 0, 0, 0, 0, 0]);
    let ok = GetMenuBarInfo(ctx, hwnd, id, item, MBI);
    (ok, rect(ctx, MBI + 4), ctx.memory.read::<u32>(MBI + 20))
}

fn item_rect(ctx: &mut runtime::Context, hwnd: HWND, menu: u32, item: u32) -> Option<[i32; 4]> {
    GetMenuItemRect(ctx, hwnd, menu, item, Ptr::new(RC)).then(|| rect(ctx, RC))
}

fn last_error() -> u32 {
    crate::kernel32::last_error()
}

#[test]
fn menu_bar_layout() {
    in_own_process(concat!(module_path!(), "::menu_bar_layout"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
                let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
            }))
        });
        text(ctx, NAME, "menubar");
        let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME, 0];
        ctx.memory.write(WCX, wcx);
        assert_ne!(RegisterClassExA(ctx, WCX), 0);
        // A top-level window's client area is at the screen origin here (wnd.rs client_offset,
        // faked: the host window is the screen), so the window goes where Windows would put its
        // client area there too: then the window rect and ClientToScreen agree, as on Windows.
        ctx.memory.write::<[i32; 4]>(RC, [0; 4]);
        assert!(AdjustWindowRectEx(ctx, RC, WS_OVERLAPPEDWINDOW, true, 0));
        let [fx, fy, _, _] = rect(ctx, RC);
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(NAME),
            Ptr::new(0),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            fx,
            fy,
            CW::from_abi(300),
            CW::from_abi(200),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        assert!(!hwnd.is_null());

        // No menu: FALSE, the error untouched.
        crate::kernel32::set_last_error(DEADBEEF);
        assert!(!bar_info(ctx, hwnd, OBJID_MENU, 0, 32).0);
        assert_eq!(last_error(), DEADBEEF);

        let hmenu = CreateMenu(ctx);
        assert!(SetMenu(ctx, hwnd, hmenu));
        crate::kernel32::set_last_error(DEADBEEF);
        assert!(!bar_info(ctx, hwnd, OBJID_CLIENT, 0, 32).0);
        assert_eq!(last_error(), 1401); // ERROR_INVALID_MENU_HANDLE: not a popup menu window
        crate::kernel32::set_last_error(DEADBEEF);
        assert!(!bar_info(ctx, hwnd, OBJID_MENU, -1, 32).0);
        assert_eq!(last_error(), DEADBEEF);
        assert!(!bar_info(ctx, hwnd, OBJID_MENU, 0, 1000).0);
        assert_eq!(last_error(), 87); // ERROR_INVALID_PARAMETER
        crate::kernel32::set_last_error(DEADBEEF);
        assert!(!bar_info(ctx, hwnd, 123, 0, 32).0);
        assert_eq!(last_error(), DEADBEEF);
        // An empty bar: an empty rcBar.
        assert_eq!(
            bar_info(ctx, hwnd, OBJID_MENU, 0, 32),
            (true, [0; 4], hmenu)
        );

        let popup = CreatePopupMenu(ctx);
        let t = text(ctx, TEXT, "sub");
        AppendMenuA(ctx, popup, MF_STRING, 7, t);
        let t = text(ctx, TEXT, "item 1");
        assert!(AppendMenuA(ctx, hmenu, MF_STRING, 100, t));
        let t = text(ctx, TEXT + 0x40, "&Menu");
        assert!(AppendMenuA(ctx, hmenu, MF_STRING | MF_POPUP, popup, t));
        assert!(SetMenu(ctx, hwnd, hmenu));
        crate::kernel32::set_last_error(DEADBEEF);
        assert!(!bar_info(ctx, hwnd, OBJID_MENU, 200, 32).0);
        assert_eq!(last_error(), DEADBEEF);

        assert!(GetWindowRect(ctx, hwnd, Ptr::new(RC)));
        let w = rect(ctx, RC);
        ctx.memory.write::<[i32; 2]>(PT, [0, 0]);
        assert!(ClientToScreen(ctx, hwnd, PT));
        let [cx, cy]: [i32; 2] = ctx.memory.read(PT);
        let caption = GetSystemMetrics(ctx, 33) + GetSystemMetrics(ctx, 4); // SM_CYFRAME + SM_CYCAPTION
        let r0 = item_rect(ctx, hwnd, hmenu, 0).expect("GetMenuItemRect 0");
        assert_eq!(r0[0], cx, "item 0 starts at the client area's left");
        assert!(
            r0[2] <= w[2] && r0[2] > r0[0],
            "item 0 {r0:?} in window {w:?}"
        );
        assert!(
            (r0[1] - (w[1] + caption)).abs() <= 1,
            "item 0 top {r0:?}, window {w:?}"
        );
        assert!(
            (r0[3] - (cy - 1)).abs() <= 1,
            "item 0 bottom {r0:?}, client top {cy}"
        );
        let r1 = item_rect(ctx, hwnd, hmenu, 1).expect("GetMenuItemRect 1");
        assert_eq!(
            (r1[0], r1[1], r1[3]),
            (r0[2], r0[1], r0[3]),
            "item 1 follows item 0"
        );
        assert!(r1[2] > r1[0]);
        assert!(item_rect(ctx, hwnd, hmenu, 2).is_none());

        // The whole bar (Windows' rcBar), and each item's.
        let (ok, bar, h) = bar_info(ctx, hwnd, OBJID_MENU, 0, 32);
        assert!(ok);
        assert_eq!(h, hmenu);
        assert_eq!(bar, [r0[0], r0[1], w[2] - r0[0] + w[0], r0[3]]);
        assert_eq!(bar_info(ctx, hwnd, OBJID_MENU, 2, 32), (true, r1, hmenu));

        // A popup menu that isn't shown: an empty rect at the client area's origin.
        assert_eq!(item_rect(ctx, hwnd, popup, 0), Some([cx, cy, cx, cy]));

        // MenuItemFromPoint: the item under a screen point, -1 for none.
        assert_eq!(
            MenuItemFromPoint(ctx, hwnd, hmenu, crate::point_arg(r1[0], r1[1])),
            1
        );
        assert_eq!(
            MenuItemFromPoint(ctx, hwnd, hmenu, crate::point_arg(r0[0] + 1, r0[1] + 1)),
            0
        );
        assert_eq!(
            MenuItemFromPoint(ctx, hwnd, hmenu, crate::point_arg(cx + 1, cy + 50)),
            -1
        );
        assert!(DestroyWindow(ctx, hwnd));
    });
}
