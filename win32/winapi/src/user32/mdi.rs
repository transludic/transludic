// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// TranslateMDISysAccel follows Wine's dlls/user32/mdi.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/mdi.c:
//   Copyright 1994, Bob Amstadt
//   Copyright 1995,1996 Alex Korobka
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! MDI, the multiple-document interface: the MDIClient class's window procedure,
//! DefFrameProcA/W, DefMDIChildProcA/W, CreateMDIWindowA/W and CreateWindowEx's WS_EX_MDICHILD
//! rules (issue 1472: DefFrameProc was missing, so an MDI frame's WM_NCCREATE got 0 from the soft
//! stub and its CreateWindowEx returned NULL).
//!
//! Mostly our own structure, written from Wine's behaviour (dlls/user32/mdi.c, cited per
//! function; `TranslateMDISysAccel` is marked `wine-port`).
//! Each client's state (Wine's MDICLIENTINFO) is host-side, keyed by the client window, made at
//! its WM_NCCREATE and dropped at its WM_DESTROY.
//!
//! Differences from Wine, each logged with faked! where it is reached:
//! - only an MDI client is sent WM_PARENTNOTIFY (its children's WM_CREATE and WM_DESTROY, which
//!   is how the client tracks them, as in Wine); other parents get none from CreateWindowEx and
//!   DestroyWindow yet;
//! - no scroll bars are recalculated (CalcChildScroll, ScrollChildren);
//! - WM_MDICASCADE, WM_MDITILE and WM_MDIICONARRANGE arrange nothing;
//! - "More Windows..." opens no dialog;
//! - a maximized child's system-menu item on the frame's menu bar shows no icon.
// provenance-file: wine-informed dlls/user32/mdi.c dlls/user32/win.c

use super::{HWND, WM};
use crate::RECT;
use runtime::Context;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The MDIClient class's window procedure (A and W share one, as the other modelled controls).
pub const MDICLIENT_PROC: u32 = 0xfafa_0013;

pub(crate) const WS_EX_MDICHILD: u32 = 0x0000_0040;
const MDIS_ALLCHILDSTYLES: u32 = 0x0001;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const WS_CAPTION: u32 = 0x00c0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
const WS_EX_NOPARENTNOTIFY: u32 = 0x0000_0004;

const WM_CREATE: u32 = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_SETFOCUS: u32 = 0x0007;
const WM_SETVISIBLE: u32 = 0x0009;
const WM_SETREDRAW: u32 = 0x000b;
const WM_SETTEXT: u32 = 0x000c;
const WM_CLOSE: u32 = 0x0010;
const WM_SHOWWINDOW: u32 = 0x0018;
const WM_CHILDACTIVATE: u32 = 0x0022;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_MDICALCCHILDSCROLL: u32 = 0x003f;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const WM_NCACTIVATE: u32 = 0x0086;
const WM_SYSCHAR: u32 = 0x0106;
const WM_COMMAND: u32 = 0x0111;
const WM_SYSCOMMAND: u32 = 0x0112;
const WM_HSCROLL: u32 = 0x0114;
const WM_VSCROLL: u32 = 0x0115;
const WM_MENUCHAR: u32 = 0x0120;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_PARENTNOTIFY: u32 = 0x0210;
const WM_NEXTMENU: u32 = 0x0213;
const WM_MDICREATE: u32 = 0x0220;
const WM_MDIDESTROY: u32 = 0x0221;
const WM_MDIACTIVATE: u32 = 0x0222;
const WM_MDIRESTORE: u32 = 0x0223;
const WM_MDINEXT: u32 = 0x0224;
const WM_MDIMAXIMIZE: u32 = 0x0225;
const WM_MDITILE: u32 = 0x0226;
const WM_MDICASCADE: u32 = 0x0227;
const WM_MDIICONARRANGE: u32 = 0x0228;
const WM_MDIGETACTIVE: u32 = 0x0229;
const WM_MDISETMENU: u32 = 0x0230;
const WM_MDIREFRESHMENU: u32 = 0x0234;

const SC_SIZE: u32 = 0xf000;
const SC_MOVE: u32 = 0xf010;
const SC_MINIMIZE: u32 = 0xf020;
const SC_MAXIMIZE: u32 = 0xf030;
const SC_NEXTWINDOW: u32 = 0xf040;
const SC_PREVWINDOW: u32 = 0xf050;
const SC_CLOSE: u32 = 0xf060;
const SC_KEYMENU: u32 = 0xf100;
const SC_RESTORE: u32 = 0xf120;

const SIZE_MINIMIZED: u32 = 1;
const SIZE_MAXIMIZED: u32 = 2;

const SW_HIDE: u32 = 0;
const SW_SHOWNORMAL: u32 = 1;
const SW_MAXIMIZE: u32 = 3;
const SW_SHOWNOACTIVATE: u32 = 4;
const SW_RESTORE: u32 = 9;

const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_FRAMECHANGED: u32 = 0x0020;
const SWP_SHOWWINDOW: u32 = 0x0040;
const HWND_TOP: u32 = 0;
const HWND_BOTTOM: u32 = 1;

const GW_HWNDNEXT: u32 = 2;
const GW_OWNER: u32 = 4;
const GW_CHILD: u32 = 5;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GWLP_ID: i32 = -12;
const GCL_STYLE: i32 = -26;
const CS_NOCLOSE: u32 = 0x0200;

const MF_GRAYED: u32 = 0x0001;
const MF_DISABLED: u32 = 0x0002;
const MF_BITMAP: u32 = 0x0004;
const MF_CHECKED: u32 = 0x0008;
const MF_POPUP: u32 = 0x0010;
const MF_BYPOSITION: u32 = 0x0400;
const MF_SEPARATOR: u32 = 0x0800;
const MF_HELP: u32 = 0x4000;
const MF_BYCOMMAND: u32 = 0;
const MF_STRING: u32 = 0;
// HBMMENU_* (winuser.h): the menu bar's MDI buttons.
const HBMMENU_MBAR_RESTORE: u32 = 2;
const HBMMENU_MBAR_MINIMIZE: u32 = 3;
const HBMMENU_MBAR_CLOSE: u32 = 5;
const HBMMENU_MBAR_CLOSE_D: u32 = 6;

const VK_SPACE: u32 = 0x20;
const VK_LEFT: u32 = 0x25;
const VK_RIGHT: u32 = 0x27;
const MNC_CLOSE: u32 = 1;

/// Wine: dlls/user32/mdi.c MDI_MOREWINDOWSLIMIT: the Window menu lists this many children, then
/// "More Windows...".
const MORE_WINDOWS_LIMIT: u32 = 9;
/// Wine: dlls/user32/mdi.c MDI_MAXTITLELENGTH.
const MAX_TITLE_LENGTH: usize = 0xa1;

/// An MDI client's state (Wine: dlls/user32/mdi.c MDICLIENTINFO).
#[derive(Clone, Default)]
struct Client {
    /// The children, in creation order (Wine's child[]: added at their WM_PARENTNOTIFY).
    children: Vec<u32>,
    maximized: u32,
    active: u32,
    frame_menu: u32,
    window_menu: u32,
    id_first: u32,
    frame_title: Option<Vec<u16>>,
    total_created: u32,
    /// MDIF_NEEDUPDATE: a WM_MDICALCCHILDSCROLL is posted and not yet handled.
    need_update: bool,
    /// SB_xxx + 1 of the scroll bars to recalculate; 0 none.
    sb_recalc: u32,
}

/// The MDI clients' states, by client window. Never held across a message: the procedures
/// call back in.
static CLIENTS: Mutex<BTreeMap<u32, Client>> = Mutex::new(BTreeMap::new());

fn clients() -> std::sync::MutexGuard<'static, BTreeMap<u32, Client>> {
    CLIENTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A copy of `client`'s state, if it is an MDI client (Wine: NtUserGetMDIClientInfo).
fn info(client: u32) -> Option<Client> {
    clients().get(&client).cloned()
}

/// Run `f` on `client`'s state.
fn with<R>(client: u32, f: impl FnOnce(&mut Client) -> R) -> Option<R> {
    clients().get_mut(&client).map(f)
}

/// Whether `hwnd` is an MDI client (it has run the MDIClient procedure's WM_NCCREATE).
pub(crate) fn is_client(hwnd: u32) -> bool {
    clients().contains_key(&hwnd)
}

fn h(raw: u32) -> HWND {
    HWND::from_raw(raw)
}

fn raw_msg(msg: &Result<WM, u32>) -> u32 {
    match msg {
        Ok(m) => message_number(m),
        Err(r) => *r,
    }
}

fn message_number(m: &WM) -> u32 {
    match m {
        WM::ACTIVATE => 0x6,
        WM::SETFOCUS => 0x7,
        WM::PAINT => 0xf,
        WM::QUIT => 0x12,
        WM::SHOWWINDOW => 0x18,
        WM::ACTIVATEAPP => 0x1c,
        WM::KEYDOWN => 0x100,
        WM::KEYUP => 0x101,
        WM::CHAR => 0x102,
        WM::SYSKEYDOWN => 0x104,
        WM::SYSKEYUP => 0x105,
        WM::TIMER => 0x113,
        WM::MOUSEMOVE => 0x200,
        WM::LBUTTONDOWN => 0x201,
        WM::LBUTTONUP => 0x202,
        WM::RBUTTONDOWN => 0x204,
        WM::RBUTTONUP => 0x205,
        WM::MBUTTONDOWN => 0x207,
        WM::MBUTTONUP => 0x208,
        WM::MOUSEWHEEL => 0x20a,
    }
}

fn def_window_proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    if wide {
        super::DefWindowProcW(ctx, h(hwnd), msg.try_into(), w, l)
    } else {
        super::DefWindowProcA(ctx, h(hwnd), msg.try_into(), w, l)
    }
}

fn style(ctx: &mut Context, hwnd: u32) -> u32 {
    super::GetWindowLongW(ctx, h(hwnd), GWL_STYLE)
}

fn ex_style(ctx: &mut Context, hwnd: u32) -> u32 {
    super::GetWindowLongW(ctx, h(hwnd), GWL_EXSTYLE)
}

fn parent(ctx: &mut Context, hwnd: u32) -> u32 {
    super::GetParent(ctx, h(hwnd)).to_raw()
}

fn send(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> u32 {
    super::wnd::send_message(ctx, hwnd, msg, w, l)
}

fn set_window_pos(ctx: &mut Context, hwnd: u32, after: u32, flags: u32) {
    super::SetWindowPos(ctx, h(hwnd), after, 0, 0, 0, 0, flags);
}

fn show(ctx: &mut Context, hwnd: u32, cmd: u32) {
    super::ShowWindow(ctx, h(hwnd), cmd);
}

fn is_zoomed(ctx: &mut Context, hwnd: u32) -> bool {
    hwnd != 0 && super::IsZoomed(ctx, h(hwnd))
}

/// A window's text, as WM_GETTEXT has it (Wine: NtUserInternalGetWindowText).
fn window_text(hwnd: u32) -> Vec<u16> {
    super::lock()
        .windows
        .texts
        .get(&hwnd)
        .cloned()
        .unwrap_or_default()
}

/// The window's system-menu popup (Wine: NtUserGetWindowSysSubMenu). (Made here when the window
/// has WS_SYSMENU and none yet, as GetSystemMenu does; Wine returns 0 then.)
fn sys_sub_menu(ctx: &mut Context, hwnd: u32) -> u32 {
    super::GetSystemMenu(ctx, h(hwnd), false)
}

// --- The client's helpers ---

/// Wine: dlls/user32/mdi.c MDI_PostUpdate: WM_MDICALCCHILDSCROLL posted once until handled.
fn post_update(ctx: &mut Context, client: u32, recalc: u32) {
    let post = with(client, |ci| {
        ci.sb_recalc = recalc;
        !std::mem::replace(&mut ci.need_update, true)
    })
    .unwrap_or(false);
    if post {
        super::PostMessageA(ctx, h(client), WM_MDICALCCHILDSCROLL, 0, 0);
    }
}

/// Wine: dlls/user32/mdi.c is_close_enabled: the class has no CS_NOCLOSE and the system menu's
/// SC_CLOSE item, if there is a system menu, isn't disabled or grayed.
fn is_close_enabled(ctx: &mut Context, hwnd: u32, sys_menu: u32) -> bool {
    if super::GetClassLongW(ctx, h(hwnd), GCL_STYLE) & CS_NOCLOSE != 0 {
        return false;
    }
    let sys_menu = if sys_menu == 0 {
        super::GetSystemMenu(ctx, h(hwnd), false)
    } else {
        sys_menu
    };
    if sys_menu != 0 {
        let state = super::GetMenuState(ctx, sys_menu, SC_CLOSE, MF_BYCOMMAND);
        if state == u32::MAX || state & (MF_DISABLED | MF_GRAYED) != 0 {
            return false;
        }
    }
    true
}

/// Wine: dlls/user32/mdi.c MDI_GetWindow: the next (or, `next` false, the last) visible,
/// enabled, unowned sibling of `hwnd` after it in z-order, wrapping round; `mask` adds styles
/// that rule a window out.
fn get_window(ctx: &mut Context, client: u32, hwnd: u32, next: bool, mask: u32) -> u32 {
    let mask = mask | WS_DISABLED | WS_VISIBLE;
    let hwnd = if hwnd == 0 {
        info(client).map_or(0, |ci| ci.active)
    } else {
        hwnd
    };
    if hwnd == 0 {
        return 0;
    }
    let p = parent(ctx, hwnd);
    let mut list = Vec::new();
    let mut c = super::GetWindow(ctx, p, GW_CHILD);
    while c != 0 && list.len() < 0x1_0000 {
        list.push(c);
        c = super::GetWindow(ctx, c, GW_HWNDNEXT);
    }
    let at = list.iter().position(|&c| c == hwnd);
    let (after, before) = match at {
        Some(i) => (
            list.get(i.saturating_add(1)..).unwrap_or_default(),
            list.get(..i).unwrap_or_default(),
        ),
        None => (&[][..], list.as_slice()),
    };
    let mut last = 0;
    for &c in after.iter().chain(before) {
        if super::GetWindow(ctx, c, GW_OWNER) != 0 || style(ctx, c) & mask != WS_VISIBLE {
            continue;
        }
        last = c;
        if next {
            break;
        }
    }
    last
}

/// Wine: dlls/user32/mdi.c MDI_SwitchActiveChild: `to` brought to the top (activated unless
/// `activate` is false); a maximized active child is restored first and `to` maximized.
fn switch_active_child(ctx: &mut Context, client: u32, to: u32, activate: bool) {
    let prev = info(client).map_or(0, |ci| ci.active);
    if to == prev {
        return;
    }
    if is_zoomed(ctx, prev) && style(ctx, to) & WS_MAXIMIZEBOX != 0 {
        send(ctx, prev, WM_SETREDRAW, 0, 0);
        show(ctx, prev, SW_RESTORE);
        send(ctx, prev, WM_SETREDRAW, 1, 0);
        set_window_pos(ctx, to, HWND_TOP, SWP_NOMOVE | SWP_NOSIZE);
        show(ctx, to, SW_MAXIMIZE);
    }
    let flags = SWP_NOMOVE | SWP_NOSIZE | if activate { 0 } else { SWP_NOACTIVATE };
    set_window_pos(ctx, to, HWND_TOP, flags);
}

/// Wine: dlls/user32/mdi.c MDI_ChildActivate: `child` (0 for none) becomes the active child;
/// the old one gets WM_NCACTIVATE(FALSE) and WM_MDIACTIVATE, the new one WM_NCACTIVATE(TRUE)
/// and focus when the frame is active, then WM_MDIACTIVATE.
fn child_activate(ctx: &mut Context, client: u32, child: u32) -> u32 {
    let Some(ci) = info(client) else { return 0 };
    if ci.active == child {
        return 0;
    }
    let frame = parent(ctx, client);
    let frame_active = super::GetActiveWindow(ctx).to_raw() == frame;
    let prev = ci.active;
    if prev != 0 {
        send(ctx, prev, WM_NCACTIVATE, 0, 0);
        send(ctx, prev, WM_MDIACTIVATE, prev, child);
    }
    switch_active_child(ctx, client, child, false);
    with(client, |ci| ci.active = child);
    refresh_menu(ctx, client);
    if frame_active {
        send(ctx, child, WM_NCACTIVATE, 1, 0);
        // (Focus already on the client: Windows sends WM_SETFOCUS itself.)
        if super::SetFocus(ctx, h(client)).to_raw() == client {
            send(ctx, client, WM_SETFOCUS, client, 0);
        }
    }
    send(ctx, child, WM_MDIACTIVATE, prev, child);
    1
}

/// Wine: dlls/user32/mdi.c MDIDestroyChild: `child` taken out of the client's list; the next
/// child activated (WM_MDIDESTROY) or the child hidden; destroyed when `destroy`.
fn destroy_child(ctx: &mut Context, client: u32, child: u32, destroy: bool) -> u32 {
    let Some(ci) = info(client) else { return 0 };
    if child == ci.active {
        let next = get_window(ctx, client, child, true, 0);
        if destroy && next != 0 {
            switch_active_child(ctx, client, next, true);
        } else {
            show(ctx, child, SW_HIDE);
            if info(client).is_some_and(|ci| ci.maximized == child) {
                let frame = parent(ctx, client);
                restore_frame_menu(ctx, frame, child);
                with(client, |ci| ci.maximized = 0);
                update_frame_text(ctx, frame, client, true, None);
            }
            if destroy {
                child_activate(ctx, client, 0);
            }
        }
    }
    with(client, |ci| ci.children.retain(|&c| c != child));
    if destroy {
        send(ctx, client, WM_MDIREFRESHMENU, 0, 0);
        let p = parent(ctx, child);
        post_update(ctx, p, 3);
        super::DestroyWindow(ctx, h(child));
    }
    0
}

/// Wine: dlls/user32/mdi.c MDI_RefreshMenu: the Window menu's child entries (after its last
/// separator whose next item has the first child id) replaced by a separator and "&<n> <title>"
/// for each visible child, the active one checked, each child's id set to its entry's; past
/// nine, "More Windows...". The frame menu is returned.
fn refresh_menu(ctx: &mut Context, client: u32) -> u32 {
    let Some(ci) = info(client) else { return 0 };
    let menu = ci.window_menu;
    if menu == 0 || !super::menu::is_menu(menu) {
        return 0;
    }
    let count = u32::try_from(super::GetMenuItemCount(ctx, menu)).unwrap_or(0);
    for i in 0..count {
        let state = super::GetMenuState(ctx, menu, i, MF_BYPOSITION);
        if state != u32::MAX
            && state & MF_SEPARATOR != 0
            && super::GetMenuItemID(ctx, menu, i.wrapping_add(1) as i32) == ci.id_first
        {
            while super::RemoveMenu(ctx, menu, i, MF_BYPOSITION) {}
            break;
        }
    }
    let mut visible = 0u32;
    for &child in &ci.children {
        if style(ctx, child) & WS_VISIBLE == 0 {
            continue;
        }
        let id = ci.id_first.wrapping_add(visible);
        if visible == MORE_WINDOWS_LIMIT {
            // Wine: dlls/user32/user32.rc IDS_MDI_MOREWINDOWS.
            let text: Vec<u16> = "&More Windows...".encode_utf16().collect();
            super::menu::insert_item(menu, u32::MAX, MF_STRING | MF_BYPOSITION, id, Some(text));
            break;
        }
        if visible == 0 {
            // (Visio expects the separator's id to be 0: Wine's comment.)
            super::menu::insert_item(menu, u32::MAX, MF_SEPARATOR | MF_BYPOSITION, 0, None);
        }
        // UINT and WCHAR in Wine (MDI_RefreshMenu): wrapping (bounded by MORE_WINDOWS_LIMIT).
        visible = visible.wrapping_add(1);
        super::SetWindowLongW(ctx, h(child), GWLP_ID, id);
        let digit = u16::from(b'0').wrapping_add(visible as u16);
        let mut text: Vec<u16> = vec![u16::from(b'&'), digit, 32];
        text.extend(window_text(child).into_iter().take(MAX_TITLE_LENGTH - 4));
        super::menu::insert_item(menu, u32::MAX, MF_STRING | MF_BYPOSITION, id, Some(text));
        if child == ci.active {
            super::CheckMenuItem(ctx, menu, id, MF_CHECKED);
        }
    }
    ci.frame_menu
}

/// Wine: dlls/user32/mdi.c MDISetMenu (WM_MDISETMENU): the frame's menu and the Window menu
/// replaced; the old frame menu returned when it changed.
fn set_menu(ctx: &mut Context, client: u32, frame_menu: u32, window_menu: u32) -> u32 {
    let frame = parent(ctx, client);
    if (frame_menu != 0 && !super::menu::is_menu(frame_menu))
        || (window_menu != 0 && !super::menu::is_menu(window_menu))
    {
        return 0;
    }
    let Some(ci) = info(client) else { return 0 };
    if frame_menu != 0 {
        if frame_menu == ci.frame_menu {
            return frame_menu;
        }
        if ci.maximized != 0 {
            restore_frame_menu(ctx, frame, ci.maximized);
        }
    }
    if window_menu != 0 && window_menu != ci.window_menu {
        if ci.window_menu != 0 && !ci.children.is_empty() {
            // The old Window menu's entries removed (refreshed with no children), then the new
            // one filled.
            let children = with(client, |ci| std::mem::take(&mut ci.children)).unwrap_or_default();
            refresh_menu(ctx, client);
            with(client, |ci| {
                ci.window_menu = window_menu;
                ci.children = children;
            });
        } else {
            with(client, |ci| ci.window_menu = window_menu);
        }
        refresh_menu(ctx, client);
    }
    if frame_menu != 0 {
        super::SetMenu(ctx, h(frame), frame_menu);
        let Some(ci) = info(client) else { return 0 };
        if frame_menu != ci.frame_menu {
            with(client, |ci| ci.frame_menu = frame_menu);
            if ci.maximized != 0 {
                augment_frame_menu(ctx, frame, ci.maximized);
            }
            return ci.frame_menu;
        }
    }
    0
}

/// Wine: dlls/user32/mdi.c MDI_AugmentFrameMenu: a maximized child's system menu at the front
/// of the frame's menu bar and its close, restore and minimize buttons at the end.
fn augment_frame_menu(ctx: &mut Context, frame: u32, child: u32) -> bool {
    let menu = super::GetMenu(ctx, h(frame));
    if menu == 0 {
        return false;
    }
    let sys_popup = super::GetSystemMenu(ctx, h(child), false);
    if sys_popup == 0 {
        return false;
    }
    let close = if is_close_enabled(ctx, child, sys_popup) {
        HBMMENU_MBAR_CLOSE
    } else {
        HBMMENU_MBAR_CLOSE_D
    };
    let buttons = MF_HELP | MF_BITMAP | MF_BYPOSITION;
    super::menu::insert_bitmap_item(menu, u32::MAX, buttons, SC_CLOSE, close);
    super::menu::insert_bitmap_item(menu, u32::MAX, buttons, SC_RESTORE, HBMMENU_MBAR_RESTORE);
    super::menu::insert_bitmap_item(menu, u32::MAX, buttons, SC_MINIMIZE, HBMMENU_MBAR_MINIMIZE);
    // Wine draws the child's small icon into a bitmap for the item; it has no bitmap here.
    crate::faked::faked!(
        "user32",
        "MDI: a maximized child's system-menu item on the frame's menu bar has no icon"
    );
    if !super::menu::insert_bitmap_item(menu, 0, MF_BYPOSITION | MF_BITMAP | MF_POPUP, sys_popup, 0)
    {
        return false;
    }
    for sc in [SC_SIZE, SC_MOVE, SC_MAXIMIZE] {
        super::EnableMenuItem(ctx, sys_popup, sc, MF_BYCOMMAND | MF_GRAYED);
    }
    super::DrawMenuBar(ctx, h(frame));
    true
}

/// Wine: dlls/user32/mdi.c MDI_RestoreFrameMenu: what augment_frame_menu added taken off the
/// frame's menu bar, if its last item is one of the buttons.
fn restore_frame_menu(ctx: &mut Context, frame: u32, _child: u32) -> bool {
    let menu = super::GetMenu(ctx, h(frame));
    if menu == 0 {
        return false;
    }
    let last = super::GetMenuItemCount(ctx, menu).wrapping_sub(1);
    let id = super::GetMenuItemID(ctx, menu, last);
    if id != SC_RESTORE && id != SC_CLOSE {
        return false;
    }
    super::RemoveMenu(ctx, menu, 0, MF_BYPOSITION);
    for sc in [SC_CLOSE, SC_RESTORE, SC_MINIMIZE] {
        super::DeleteMenu(ctx, menu, sc, MF_BYCOMMAND);
    }
    super::DrawMenuBar(ctx, h(frame));
    true
}

/// Wine: dlls/user32/mdi.c MDI_UpdateFrameText: the frame's title kept (`title`, else the
/// frame's text the first time), and the frame's text set to it, with " - [<child title>]" while
/// a child is maximized.
fn update_frame_text(
    ctx: &mut Context,
    frame: u32,
    client: u32,
    repaint: bool,
    title: Option<Vec<u16>>,
) {
    let Some(ci) = info(client) else { return };
    let title = match title {
        Some(t) => Some(t),
        None if ci.frame_title.is_none() => {
            let mut t = window_text(frame);
            t.truncate(MAX_TITLE_LENGTH);
            Some(t)
        }
        None => None,
    };
    if let Some(t) = &title {
        with(client, |ci| ci.frame_title = Some(t.clone()));
    }
    let Some(ci) = info(client) else { return };
    let text = match &ci.frame_title {
        Some(frame_title) => {
            let mut text: Vec<u16> = frame_title
                .iter()
                .copied()
                .take(MAX_TITLE_LENGTH - 1)
                .collect();
            if ci.maximized != 0 && frame_title.len().saturating_add(6) < MAX_TITLE_LENGTH {
                let child = window_text(ci.active);
                if !child.is_empty() {
                    let room = MAX_TITLE_LENGTH.saturating_sub(frame_title.len().saturating_add(6));
                    text.extend(" - [".encode_utf16());
                    text.extend(child.into_iter().take(room));
                    text.push(u16::from(b']'));
                }
            }
            text
        }
        None => Vec::new(),
    };
    // (DefWindowProcW's WM_SETTEXT: the window's text.)
    super::lock().windows.texts.insert(frame, text);
    if repaint {
        set_window_pos(
            ctx,
            frame,
            0,
            SWP_FRAMECHANGED | SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

/// Wine: dlls/user32/mdi.c MDI_ChildGetMinMaxInfo: a maximized child fills its client: the
/// client's client area grown by the child's frame.
fn child_min_max_info(ctx: &mut Context, client: u32, child: u32, mmi: u32) {
    let (cw, ch) = super::wnd::client_size(client).unwrap_or((0, 0));
    let rect = RECT {
        left: 0,
        top: 0,
        right: cw,
        bottom: ch,
    };
    let (s, ex) = (style(ctx, child), ex_style(ctx, child));
    let r = super::wnd::adjust_window_rect(rect, s, false, ex);
    // ptMaxSize, then ptMaxPosition.
    ctx.memory.write::<[i32; 4]>(
        mmi.wrapping_add(8),
        [
            r.right.wrapping_sub(r.left),
            r.bottom.wrapping_sub(r.top),
            r.left,
            r.top,
        ],
    );
}

/// Wine: dlls/user32/mdi.c MDI_CalcDefaultChildPos (from CreateWindow: `total` from the client):
/// a new child's staggered position and its size, and its id.
fn default_child_pos(ctx: &mut Context, client: u32) -> ([i32; 4], u32) {
    use super::misc::system_metric;
    const SM_CYCAPTION: u32 = 4;
    const SM_CYFRAME: u32 = 33;
    let ci = info(client).unwrap_or_default();
    let total = ci.total_created as i32;
    let id = ci.id_first.wrapping_add(ci.children.len() as u32);
    // INT arithmetic in Wine, so wrapping (x86 two's complement) rather than a panic.
    let spacing = system_metric(SM_CYCAPTION)
        .wrapping_add(system_metric(SM_CYFRAME))
        .wrapping_sub(1);
    let _ = ctx;
    let (cw, ch) = super::wnd::client_size(client).unwrap_or((0, 0));
    (stagger_pos(spacing, cw, ch, total), id)
}

/// Wine: dlls/user32/mdi.c MDI_CalcDefaultChildPos (lines 252-256): `[x, y, cx, cy]` for the
/// `total`-th child of a `cw` x `ch` client. Wine's INT arithmetic wraps as on x86; where Wine
/// would divide by zero (a 0 spacing or nstagger of -1) there is no stagger.
pub(crate) fn stagger_pos(spacing: i32, cw: i32, ch: i32, total: i32) -> [i32; 4] {
    let nstagger = ch.checked_div(spacing.wrapping_mul(3)).unwrap_or(0);
    let shrink = nstagger.wrapping_mul(spacing);
    let cx = cw.wrapping_sub(shrink);
    let cy = ch.wrapping_sub(shrink);
    let xy = spacing.wrapping_mul(total.checked_rem(nstagger.wrapping_add(1)).unwrap_or(0));
    [xy, xy, cx, cy]
}

// --- CreateWindowEx and DestroyWindow ---

/// CreateWindowEx with WS_EX_MDICHILD. Wine: dlls/user32/win.c WIN_CreateWindowEx: NULL unless
/// the parent is an MDI client; the CREATESTRUCT's lpCreateParams becomes an MDICREATESTRUCT of
/// the arguments as passed; the style fixed (MDIS_ALLCHILDSTYLES: WS_POPUP refused, else
/// WS_CHILD | WS_CLIPSIBLINGS added; without it the full overlapped child style); a maximized
/// visible sibling restored; CW_USEDEFAULT (and a 0 size) staggered; the id the next free one.
/// Then dlls/win32u/window.c NtUserCreateWindowEx: a visible child refreshes the Window menu
/// and is brought to the top with SWP_SHOWWINDOW, which activates it (WM_CHILDACTIVATE).
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_child(
    ctx: &mut Context,
    ex_style: u32,
    class: u32,
    name: u32,
    mut style: u32,
    xywh: [i32; 4],
    parent: u32,
    hinstance: u32,
    param: u32,
    wide: bool,
) -> Option<HWND> {
    const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
    if !is_client(parent) {
        log::warn!("CreateWindowEx: WS_EX_MDICHILD, but parent {parent:#x} isn't an MDI client");
        return Some(HWND::null());
    }
    // The MDICREATESTRUCT on the guest stack (szClass, szTitle, hOwner, x, y, cx, cy, style,
    // lParam): what the caller passed.
    let saved_esp = ctx.cpu.regs.esp;
    let mdi_cs = saved_esp.wrapping_sub(0x40) & !0xf;
    let [x, y, cx, cy] = xywh;
    ctx.memory.write::<[u32; 9]>(
        mdi_cs,
        [
            class, name, hinstance, x as u32, y as u32, cx as u32, cy as u32, style, param,
        ],
    );
    if super::GetWindowLongW(ctx, h(parent), GWL_STYLE) & MDIS_ALLCHILDSTYLES != 0 {
        if style & WS_POPUP != 0 {
            log::warn!("CreateWindowEx: WS_POPUP with MDIS_ALLCHILDSTYLES isn't allowed");
            return Some(HWND::null());
        }
        style |= WS_CHILD | WS_CLIPSIBLINGS;
    } else {
        style &= !WS_POPUP;
        style |= WS_CHILD
            | WS_VISIBLE
            | WS_CLIPSIBLINGS
            | WS_CAPTION
            | WS_SYSMENU
            | WS_THICKFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX;
    }
    let top = super::GetWindow(ctx, parent, GW_CHILD);
    if top != 0 && style & WS_VISIBLE != 0 && is_zoomed(ctx, top) {
        if style & WS_MAXIMIZE != 0 {
            send(ctx, top, WM_SETREDRAW, 0, 0);
            show(ctx, top, SW_SHOWNORMAL);
            send(ctx, top, WM_SETREDRAW, 1, 0);
        } else {
            show(ctx, top, SW_SHOWNORMAL);
        }
    }
    let ([px, py, pcx, pcy], id) = default_child_pos(ctx, parent);
    let (x, y) = if x == CW_USEDEFAULT { (px, py) } else { (x, y) };
    let cx = if cx == CW_USEDEFAULT || cx == 0 {
        pcx
    } else {
        cx
    };
    let cy = if cy == CW_USEDEFAULT || cy == 0 {
        pcy
    } else {
        cy
    };
    ctx.cpu.regs.esp = mdi_cs;
    let hwnd = super::wnd::create_window_ex_plain(
        ctx,
        ex_style,
        class,
        name,
        style,
        [x, y, cx, cy],
        parent,
        id,
        hinstance,
        mdi_cs,
        wide,
    );
    ctx.cpu.regs.esp = saved_esp;
    let child = hwnd.map_or(0, |w| w.to_raw());
    if child != 0 && style & WS_VISIBLE != 0 && super::wnd::is_window(child) {
        send(ctx, parent, WM_MDIREFRESHMENU, 0, 0);
        // (ShowWindow doesn't activate a child: Wine's comment.)
        set_window_pos(
            ctx,
            child,
            HWND_TOP,
            SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
    hwnd
}

/// A child of an MDI client was created (after its WM_CREATE): the client is sent
/// WM_PARENTNOTIFY(WM_CREATE), as Wine's send_parent_notify does for every parent; that is how
/// it tracks its children. Other parents get none here yet.
pub(crate) fn created(ctx: &mut Context, hwnd: u32) {
    parent_notify(ctx, hwnd, WM_CREATE);
}

/// A child of an MDI client is being destroyed (DestroyWindow, after HCBT_DESTROYWND): the
/// client is sent WM_PARENTNOTIFY(WM_DESTROY) (Wine: dlls/win32u/window.c NtUserDestroyWindow).
pub(crate) fn destroying(ctx: &mut Context, hwnd: u32) {
    parent_notify(ctx, hwnd, WM_DESTROY);
}

fn parent_notify(ctx: &mut Context, hwnd: u32, event: u32) {
    let Some((style, ex, parent)) =
        super::wnd::with_window(h(hwnd), |w| (w.style, w.ex_style, w.parent))
    else {
        return;
    };
    if style & (WS_CHILD | WS_POPUP) != WS_CHILD || ex & WS_EX_NOPARENTNOTIFY != 0 {
        return;
    }
    if !is_client(parent) {
        return;
    }
    crate::faked::faked!(
        "user32",
        "WM_PARENTNOTIFY: sent to an MDI client only (its children's creation and destruction), no other parent"
    );
    send(ctx, parent, WM_PARENTNOTIFY, event, hwnd);
}

// --- The MDIClient window procedure ---

/// Wine: dlls/user32/mdi.c MDIClientWndProc_common.
pub(crate) fn proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    let Some(ci) = info(hwnd) else {
        if msg == WM_NCCREATE {
            clients().insert(hwnd, Client::default());
        }
        return def_window_proc(ctx, hwnd, msg, w, l, wide);
    };
    match msg {
        WM_CREATE => {
            // The CREATESTRUCT's lpCreateParams: a CLIENTCREATESTRUCT (hWindowMenu,
            // idFirstChild). (Wine reads it unchecked; a NULL one is taken as zeros here.)
            let cs = super::layout::read_createstruct(ctx, l).unwrap_or_default();
            let [ccs, _, _, frame, ..] = cs.map(|v| v as u32);
            let [window_menu, id_first] = if ccs == 0 {
                [0, 0]
            } else {
                ctx.memory.read::<[u32; 2]>(ccs)
            };
            let frame_menu = super::GetMenu(ctx, h(frame));
            with(hwnd, |ci| {
                *ci = Client {
                    window_menu,
                    id_first,
                    frame_menu,
                    ..Client::default()
                }
            });
            0
        }
        WM_DESTROY => {
            if ci.maximized != 0 {
                let frame = parent(ctx, hwnd);
                restore_frame_menu(ctx, frame, ci.maximized);
            }
            with(hwnd, |ci| ci.children.clear());
            refresh_menu(ctx, hwnd);
            clients().remove(&hwnd);
            0
        }
        WM_MDIACTIVATE => {
            if ci.active != w {
                set_window_pos(ctx, w, 0, SWP_NOSIZE | SWP_NOMOVE);
            }
            0
        }
        WM_MDICASCADE | WM_MDITILE | WM_MDIICONARRANGE => {
            crate::faked::faked!(
                "user32",
                "MDI: WM_MDICASCADE/WM_MDITILE/WM_MDIICONARRANGE arrange no children"
            );
            0
        }
        WM_MDICREATE => {
            if l == 0 {
                return 0;
            }
            let [class, title, owner, x, y, cx, cy, style, param] = ctx.memory.read::<[u32; 9]>(l);
            super::create_window_ex(
                ctx,
                WS_EX_MDICHILD,
                class,
                title,
                style,
                [x as i32, y as i32, cx as i32, cy as i32],
                hwnd,
                0,
                owner,
                param,
                wide,
            )
            .map_or(0, |c| c.to_raw())
        }
        WM_MDIDESTROY => destroy_child(ctx, hwnd, w, true),
        WM_MDIGETACTIVE => {
            if l != 0 {
                let zoomed = is_zoomed(ctx, ci.active);
                ctx.memory.write::<u32>(l, u32::from(zoomed));
            }
            ci.active
        }
        WM_MDIMAXIMIZE => {
            show(ctx, w, SW_MAXIMIZE);
            0
        }
        WM_MDINEXT => {
            // lParam non-zero: the previous window.
            let from = if w != 0 { w } else { ci.active };
            let next = get_window(ctx, hwnd, from, l == 0, 0);
            switch_active_child(ctx, hwnd, next, true);
            if l == 0 {
                set_window_pos(
                    ctx,
                    from,
                    HWND_BOTTOM,
                    SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
                );
            }
            def_window_proc(ctx, hwnd, msg, w, l, wide)
        }
        WM_MDIRESTORE => {
            show(ctx, w, SW_SHOWNORMAL);
            0
        }
        WM_MDISETMENU => set_menu(ctx, hwnd, w, l),
        WM_MDIREFRESHMENU => refresh_menu(ctx, hwnd),
        WM_VSCROLL | WM_HSCROLL => {
            crate::faked::faked!(
                "user32",
                "MDI: the client's scroll bars scroll no children (ScrollChildren)"
            );
            0
        }
        WM_SETFOCUS => {
            if ci.active != 0 && !super::IsIconic(ctx, h(ci.active)) {
                super::SetFocus(ctx, h(ci.active));
            }
            0
        }
        WM_NCACTIVATE => {
            if ci.active != 0 {
                send(ctx, ci.active, msg, w, l);
            }
            def_window_proc(ctx, hwnd, msg, w, l, wide)
        }
        WM_PARENTNOTIFY => {
            match w & 0xffff {
                WM_CREATE => {
                    if ex_style(ctx, l) & WS_EX_MDICHILD != 0 {
                        with(hwnd, |ci| {
                            ci.total_created = ci.total_created.wrapping_add(1);
                            ci.children.push(l);
                        });
                    }
                }
                WM_LBUTTONDOWN => {
                    let (x, y) = (l as u16 as i16 as i32, (l >> 16) as u16 as i16 as i32);
                    let child = super::ChildWindowFromPoint(ctx, hwnd, x, y);
                    if child != 0 && child != hwnd && child != ci.active {
                        set_window_pos(ctx, child, 0, SWP_NOSIZE | SWP_NOMOVE);
                    }
                }
                WM_DESTROY => return destroy_child(ctx, hwnd, l, false),
                _ => {}
            }
            0
        }
        WM_SIZE => {
            if ci.active != 0 && is_zoomed(ctx, ci.active) {
                let rect = RECT {
                    left: 0,
                    top: 0,
                    right: (l & 0xffff) as i32,
                    bottom: (l >> 16) as i32,
                };
                let (s, ex) = (style(ctx, ci.active), ex_style(ctx, ci.active));
                let r = super::wnd::adjust_window_rect(rect, s, false, ex);
                super::MoveWindow(
                    ctx,
                    h(ci.active),
                    r.left,
                    r.top,
                    r.right.wrapping_sub(r.left),
                    r.bottom.wrapping_sub(r.top),
                    true,
                );
            } else {
                post_update(ctx, hwnd, 3);
            }
            def_window_proc(ctx, hwnd, msg, w, l, wide)
        }
        WM_MDICALCCHILDSCROLL => {
            if ci.need_update && ci.sb_recalc != 0 {
                crate::faked::faked!(
                    "user32",
                    "MDI: the client's scroll bars aren't recalculated (CalcChildScroll)"
                );
                with(hwnd, |ci| {
                    ci.sb_recalc = 0;
                    ci.need_update = false;
                });
            }
            0
        }
        WM_NCDESTROY => {
            clients().remove(&hwnd);
            def_window_proc(ctx, hwnd, msg, w, l, wide)
        }
        _ => def_window_proc(ctx, hwnd, msg, w, l, wide),
    }
}

// --- DefFrameProc ---

/// Wine: dlls/user32/mdi.c DefFrameProcW.
fn frame_proc(
    ctx: &mut Context,
    hwnd: u32,
    client: u32,
    msg: u32,
    w: u32,
    l: u32,
    wide: bool,
) -> u32 {
    let Some(ci) = info(client) else {
        return def_window_proc(ctx, hwnd, msg, w, l, wide);
    };
    match msg {
        WM_COMMAND => {
            let id = w & 0xffff;
            let count = ci.children.len() as u32;
            if id < ci.id_first || id >= ci.id_first.wrapping_add(count) {
                // A system command for a maximized child (its buttons on the frame's menu bar).
                if id.wrapping_sub(0xf000) & 0xf00f != 0 || ci.maximized == 0 {
                    return def_window_proc(ctx, hwnd, msg, w, l, wide);
                }
                let forward = match id {
                    SC_CLOSE => is_close_enabled(ctx, ci.active, 0),
                    SC_SIZE | SC_MOVE | SC_MINIMIZE | SC_MAXIMIZE | SC_NEXTWINDOW
                    | SC_PREVWINDOW | SC_RESTORE => true,
                    _ => false,
                };
                if forward {
                    return send(ctx, ci.maximized, WM_SYSCOMMAND, w, l);
                }
            } else {
                if id.wrapping_sub(ci.id_first) == MORE_WINDOWS_LIMIT {
                    crate::faked::faked!(
                        "user32",
                        "MDI: \"More Windows...\" opens no dialog (the child with its id is activated)"
                    );
                }
                let child = ci
                    .children
                    .iter()
                    .copied()
                    .find(|&c| super::GetWindowLongW(ctx, h(c), GWLP_ID) == id)
                    .unwrap_or(0);
                if child != 0 {
                    send(ctx, client, WM_MDIACTIVATE, child, 0);
                }
            }
        }
        WM_NCACTIVATE => {
            send(ctx, client, msg, w, l);
        }
        WM_SETTEXT => {
            let text = if l == 0 {
                Some(Vec::new())
            } else {
                super::guest_text(ctx, l, !wide)
            };
            update_frame_text(ctx, hwnd, client, false, text);
            return 1;
        }
        WM_SETFOCUS => {
            super::SetFocus(ctx, h(client));
        }
        WM_SIZE => {
            super::MoveWindow(
                ctx,
                h(client),
                0,
                0,
                (l & 0xffff) as i32,
                (l >> 16) as i32,
                true,
            );
        }
        WM_NEXTMENU => {
            // MDINEXTMENU: hmenuIn, hmenuNext, hwndNext. The child's system menu comes between
            // the frame's system menu and its menu bar.
            if !super::IsIconic(ctx, h(hwnd)) && ci.active != 0 && !is_zoomed(ctx, ci.active) {
                let menu_in = ctx.memory.read::<u32>(l);
                let hit = (w == VK_LEFT && super::GetMenu(ctx, h(hwnd)) == menu_in)
                    || (w == VK_RIGHT && sys_sub_menu(ctx, hwnd) == menu_in);
                if hit {
                    let next = sys_sub_menu(ctx, ci.active);
                    ctx.memory
                        .write::<[u32; 2]>(l.wrapping_add(4), [next, ci.active]);
                }
            }
            return 0;
        }
        _ => {}
    }
    def_window_proc(ctx, hwnd, msg, w, l, wide)
}

/// Wine: dlls/user32/mdi.c DefFrameProcA: with an MDI client, WM_SETTEXT keeps the ANSI title
/// as the frame's, and WM_COMMAND, WM_NCACTIVATE, WM_NEXTMENU, WM_SETFOCUS and WM_SIZE go to
/// DefFrameProcW; the rest (and everything without a client) to DefWindowProcA.
#[win32_derive::dllexport(nolock)]
pub fn DefFrameProcA(
    ctx: &mut Context,
    hWnd: HWND,
    hWndMDIClient: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let raw = raw_msg(&msg);
    let client = hWndMDIClient.to_raw();
    if client != 0
        && matches!(
            raw,
            WM_SETTEXT | WM_COMMAND | WM_NCACTIVATE | WM_NEXTMENU | WM_SETFOCUS | WM_SIZE
        )
    {
        return frame_proc(ctx, hWnd.to_raw(), client, raw, wParam, lParam, false);
    }
    super::DefWindowProcA(ctx, hWnd, msg, wParam, lParam)
}

/// Wine: dlls/user32/mdi.c DefFrameProcW: a frame window's default procedure with its MDI
/// client (see frame_proc); without one (or a window that isn't one), DefWindowProcW.
#[win32_derive::dllexport(nolock)]
pub fn DefFrameProcW(
    ctx: &mut Context,
    hWnd: HWND,
    hWndMDIClient: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let raw = raw_msg(&msg);
    let client = hWndMDIClient.to_raw();
    if is_client(client) {
        return frame_proc(ctx, hWnd.to_raw(), client, raw, wParam, lParam, true);
    }
    super::DefWindowProcW(ctx, hWnd, msg, wParam, lParam)
}

// --- DefMDIChildProc ---

/// Wine: dlls/user32/mdi.c DefMDIChildProcW (DefMDIChildProcA passes the same messages to it,
/// WM_SETTEXT apart).
fn child_proc(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32, wide: bool) -> u32 {
    let client = parent(ctx, hwnd);
    let Some(ci) = info(client) else {
        return def_window_proc(ctx, hwnd, msg, w, l, wide);
    };
    match msg {
        WM_SETTEXT => {
            def_window_proc(ctx, hwnd, msg, w, l, wide);
            if ci.maximized == hwnd {
                let frame = parent(ctx, client);
                update_frame_text(ctx, frame, client, true, None);
            }
            refresh_menu(ctx, client);
            return 1;
        }
        WM_GETMINMAXINFO => {
            child_min_max_info(ctx, client, hwnd, l);
            return 0;
        }
        // MDI children have no menu bar.
        WM_MENUCHAR => return MNC_CLOSE << 16,
        WM_CLOSE => {
            send(ctx, client, WM_MDIDESTROY, hwnd, 0);
            return 0;
        }
        WM_SETFOCUS => {
            if ci.active != hwnd {
                child_activate(ctx, client, hwnd);
            }
        }
        WM_CHILDACTIVATE => {
            if super::IsWindowEnabled(ctx, h(hwnd)) {
                child_activate(ctx, client, hwnd);
            }
            return 0;
        }
        WM_SYSCOMMAND => match w & 0xfff0 {
            SC_MOVE if ci.maximized == hwnd => return 0,
            SC_MAXIMIZE if ci.maximized == hwnd => {
                let frame = parent(ctx, client);
                return send(ctx, frame, msg, w, l);
            }
            SC_NEXTWINDOW => {
                send(ctx, client, WM_MDINEXT, ci.active, 0);
                return 0;
            }
            SC_PREVWINDOW => {
                send(ctx, client, WM_MDINEXT, ci.active, 1);
                return 0;
            }
            _ => {}
        },
        WM_SHOWWINDOW | WM_SETVISIBLE => {
            if ci.maximized != 0 {
                with(client, |ci| ci.need_update = false);
            } else {
                post_update(ctx, client, 3);
            }
        }
        WM_SIZE => {
            // The only place a child becomes or stops being the maximized one.
            if ci.maximized == hwnd && w != SIZE_MAXIMIZED {
                with(client, |ci| ci.maximized = 0);
                let frame = parent(ctx, client);
                restore_frame_menu(ctx, frame, hwnd);
                update_frame_text(ctx, frame, client, true, None);
            }
            if w == SIZE_MAXIMIZED {
                let old = info(client).map_or(0, |ci| ci.maximized);
                if old != hwnd {
                    if old != 0 {
                        send(ctx, old, WM_SETREDRAW, 0, 0);
                        let frame = parent(ctx, client);
                        restore_frame_menu(ctx, frame, old);
                        show(ctx, old, SW_SHOWNOACTIVATE);
                        send(ctx, old, WM_SETREDRAW, 1, 0);
                    }
                    with(client, |ci| ci.maximized = hwnd);
                    let frame = parent(ctx, client);
                    augment_frame_menu(ctx, frame, hwnd);
                    update_frame_text(ctx, frame, client, true, None);
                }
            }
            if w == SIZE_MINIMIZED {
                let to = get_window(ctx, client, hwnd, true, WS_MINIMIZE);
                let to = if to == 0 { hwnd } else { to };
                send(ctx, to, WM_CHILDACTIVATE, 0, 0);
            }
            post_update(ctx, client, 3);
        }
        WM_NEXTMENU => {
            // MDINEXTMENU: VK_LEFT the frame's system menu, VK_RIGHT its menu bar.
            let frame = parent(ctx, client);
            if w == VK_LEFT {
                let m = sys_sub_menu(ctx, frame);
                ctx.memory.write::<u32>(l.wrapping_add(4), m);
            }
            if w == VK_RIGHT {
                let m = super::GetMenu(ctx, h(frame));
                ctx.memory.write::<u32>(l.wrapping_add(4), m);
            }
            ctx.memory.write::<u32>(l.wrapping_add(8), frame);
            return 0;
        }
        WM_SYSCHAR => {
            if w == u32::from(b'-') {
                send(ctx, hwnd, WM_SYSCOMMAND, SC_KEYMENU, VK_SPACE);
                return 0;
            }
        }
        WM_DESTROY => {
            // Off the Window menu.
            refresh_menu(ctx, client);
        }
        _ => {}
    }
    def_window_proc(ctx, hwnd, msg, w, l, wide)
}

/// Wine: dlls/user32/mdi.c DefMDIChildProcA: an MDI child's default procedure; the text
/// messages in ANSI (issue 1016), the MDI ones as DefMDIChildProcW; not a child of an MDI
/// client, DefWindowProcA.
#[win32_derive::dllexport(nolock)]
pub fn DefMDIChildProcA(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let raw = raw_msg(&msg);
    let client = parent(ctx, hWnd.to_raw());
    if !is_client(client) {
        return super::DefWindowProcA(ctx, hWnd, msg, wParam, lParam);
    }
    match raw {
        WM_SETTEXT => child_proc(ctx, hWnd.to_raw(), raw, wParam, lParam, false),
        WM_GETMINMAXINFO | WM_MENUCHAR | WM_CLOSE | WM_SETFOCUS | WM_CHILDACTIVATE
        | WM_SYSCOMMAND | WM_SHOWWINDOW | WM_SETVISIBLE | WM_SIZE | WM_NEXTMENU | WM_SYSCHAR
        | WM_DESTROY => child_proc(ctx, hWnd.to_raw(), raw, wParam, lParam, true),
        _ => super::DefWindowProcA(ctx, hWnd, msg, wParam, lParam),
    }
}

/// Wine: dlls/user32/mdi.c DefMDIChildProcW: an MDI child's default procedure (child_proc).
#[win32_derive::dllexport(nolock)]
pub fn DefMDIChildProcW(
    ctx: &mut Context,
    hWnd: HWND,
    msg: Result<WM, u32>,
    wParam: u32,
    lParam: u32,
) -> u32 {
    let raw = raw_msg(&msg);
    if !is_client(parent(ctx, hWnd.to_raw())) {
        return super::DefWindowProcW(ctx, hWnd, msg, wParam, lParam);
    }
    child_proc(ctx, hWnd.to_raw(), raw, wParam, lParam, true)
}

// --- CreateMDIWindow ---

/// Wine: dlls/user32/mdi.c CreateMDIWindowA: CreateWindowExA(WS_EX_MDICHILD, ...), so NULL
/// unless the parent is an MDI client.
#[win32_derive::dllexport(nolock)]
pub fn CreateMDIWindowA(
    ctx: &mut Context,
    lpClassName: u32,
    lpWindowName: u32,
    dwStyle: u32,
    X: i32,
    Y: i32,
    nWidth: i32,
    nHeight: i32,
    hWndParent: u32,
    hInstance: u32,
    lParam: u32,
) -> u32 {
    super::create_window_ex(
        ctx,
        WS_EX_MDICHILD,
        lpClassName,
        lpWindowName,
        dwStyle,
        [X, Y, nWidth, nHeight],
        hWndParent,
        0,
        hInstance,
        lParam,
        false,
    )
    .map_or(0, |w| w.to_raw())
}

/// Wine: dlls/user32/mdi.c CreateMDIWindowW: CreateWindowExW(WS_EX_MDICHILD, ...).
#[win32_derive::dllexport(nolock)]
pub fn CreateMDIWindowW(
    ctx: &mut Context,
    lpClassName: u32,
    lpWindowName: u32,
    dwStyle: u32,
    X: i32,
    Y: i32,
    nWidth: i32,
    nHeight: i32,
    hWndParent: u32,
    hInstance: u32,
    lParam: u32,
) -> u32 {
    super::create_window_ex(
        ctx,
        WS_EX_MDICHILD,
        lpClassName,
        lpWindowName,
        dwStyle,
        [X, Y, nWidth, nHeight],
        hWndParent,
        0,
        hInstance,
        lParam,
        true,
    )
    .map_or(0, |w| w.to_raw())
}

/// Wine: dlls/user32/mdi.c TranslateMDISysAccel: translates Ctrl+F6/Ctrl+Tab (with optional Shift)
/// and Ctrl+F4/Ctrl+RButton into WM_SYSCOMMAND on the MDI client's active enabled child.
// provenance: wine-port dlls/user32/mdi.c TranslateMDISysAccel (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn TranslateMDISysAccel(
    ctx: &mut Context,
    hWndClient: HWND,
    lpMsg: crate::Ptr<super::MSG>,
) -> bool {
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_SYSKEYDOWN: u32 = 0x0104;
    const VK_RBUTTON: u32 = 0x02;
    const VK_TAB: u32 = 0x09;
    const VK_SHIFT: u32 = 0x10;
    const VK_CONTROL: u32 = 0x11;
    const VK_MENU: u32 = 0x12;
    const VK_F4: u32 = 0x73;
    const VK_F6: u32 = 0x75;

    let Some(raw) = crate::guest::user_bytes(&ctx.memory, lpMsg.addr, 28) else {
        return false;
    };
    let dword = |at: usize| {
        raw.get(at..at.saturating_add(4))
            .and_then(|d| <[u8; 4]>::try_from(d).ok())
            .map(u32::from_le_bytes)
    };
    let (Some(message), Some(wparam)) = (dword(4), dword(8)) else {
        return false;
    };
    if message != WM_KEYDOWN && message != WM_SYSKEYDOWN {
        return false;
    }
    let Some(ci) = info(hWndClient.to_raw()) else {
        return false;
    };
    if ci.active == 0 || !super::IsWindowEnabled(ctx, h(ci.active)) {
        return false;
    }
    let ctrl = (super::GetKeyState(ctx, VK_CONTROL) as u16) & 0x8000 != 0;
    let alt = (super::GetKeyState(ctx, VK_MENU) as u16) & 0x8000 != 0;
    if !ctrl || alt {
        return false;
    }
    let sys_cmd = match wparam {
        VK_F6 | VK_TAB => {
            if (super::GetKeyState(ctx, VK_SHIFT) as u16) & 0x8000 != 0 {
                SC_NEXTWINDOW
            } else {
                SC_PREVWINDOW
            }
        }
        VK_F4 | VK_RBUTTON if is_close_enabled(ctx, ci.active, 0) => SC_CLOSE,
        _ => return false,
    };
    send(ctx, ci.active, WM_SYSCOMMAND, sys_cmd, wparam);
    true
}
