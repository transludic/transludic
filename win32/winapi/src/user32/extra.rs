//! The rest of the user32 surface Unreal's Window.dll and WinDrv.dll import: menus, text,
//! class longs, clipboard and hotkeys. None of it is visible here (there's no window chrome
//! or text rendering), so these keep the application's bookkeeping consistent and do
//! nothing.

use runtime::Context;

use crate::{
    Ptr, RECT,
    user32::{HWND, state},
};

#[win32_derive::dllexport]
pub fn ScreenToClient(_ctx: &mut Context, _hWnd: HWND, _lpPoint: u32) -> bool {
    true // the host window's client area starts at the screen origin
}

#[win32_derive::dllexport]
pub fn SetParent(_ctx: &mut Context, hWndChild: HWND, hWndNewParent: HWND) -> HWND {
    let old = state()
        .windows
        .borrow_mut()
        .windows
        .get_mut(&hWndChild.to_raw())
        .map(|w| std::mem::replace(&mut w.parent, hWndNewParent.to_raw()))
        .unwrap_or(0);
    HWND::from_raw(old)
}

#[win32_derive::dllexport]
pub fn EnumChildWindows(
    _ctx: &mut Context,
    _hWndParent: HWND,
    _lpEnumFunc: u32,
    _lParam: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetClassLongW(_ctx: &mut Context, _hWnd: HWND, _nIndex: i32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn GetClassLongA(_ctx: &mut Context, _hWnd: HWND, _nIndex: i32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn SetClassLongW(_ctx: &mut Context, _hWnd: HWND, _nIndex: i32, _dwNewLong: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn SetClassLongA(_ctx: &mut Context, _hWnd: HWND, _nIndex: i32, _dwNewLong: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn GetUpdateRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>, _bErase: bool) -> bool {
    // Report the pending repaint region so the app's WM_PAINT handler enters its paint block and
    // validates. WC2's handler reads GetUpdateRect and, on false, skips BeginPaint/ValidateRect
    // entirely (`je` past them) — so a blanket false leaves the window dirty and WM_PAINT is
    // re-issued forever. Return the window rect while dirty, false once painted/validated.
    // Only the host window (wnd.rs: the one shown, whose `dirty` this is) has an update region;
    // other windows (and the host window once validated) report false and an empty rect.
    let dirty = state()
        .window
        .borrow()
        .as_ref()
        .map(|w| w.borrow())
        .filter(|w| hWnd.is_null() || w.hwnd == hWnd)
        .and_then(|w| w.dirty.then(|| w.rect()));
    if lpRect.addr != 0 {
        lpRect.write(&mut ctx.memory, dirty.unwrap_or_default());
    }
    dirty.is_some()
}

#[win32_derive::dllexport]
pub fn FillRect(_ctx: &mut Context, _hDC: u32, _lprc: u32, _hbr: u32) -> i32 {
    1
}

#[win32_derive::dllexport]
pub fn DrawEdge(_ctx: &mut Context, _hdc: u32, _qrc: u32, _edge: u32, _grfFlags: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn DrawIcon(_ctx: &mut Context, _hDC: u32, _X: i32, _Y: i32, _hIcon: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetIconInfo(_ctx: &mut Context, _hIcon: u32, _piconinfo: u32) -> bool {
    false
}

/// DrawText returns the height of the text drawn (nothing is drawn).
#[win32_derive::dllexport]
pub fn DrawTextW(
    _ctx: &mut Context,
    _hdc: u32,
    _lpchText: u32,
    _cchText: i32,
    _lprc: u32,
    _format: u32,
) -> i32 {
    16
}

#[win32_derive::dllexport]
pub fn DrawTextA(
    _ctx: &mut Context,
    _hdc: u32,
    _lpchText: u32,
    _cchText: i32,
    _lprc: u32,
    _format: u32,
) -> i32 {
    16
}

#[win32_derive::dllexport]
pub fn DrawTextExW(
    _ctx: &mut Context,
    _hdc: u32,
    _lpchText: u32,
    _cchText: i32,
    _lprc: u32,
    _format: u32,
    _lpdtp: u32,
) -> i32 {
    16
}

#[win32_derive::dllexport]
pub fn DrawTextExA(
    _ctx: &mut Context,
    _hdc: u32,
    _lpchText: u32,
    _cchText: i32,
    _lprc: u32,
    _format: u32,
    _lpdtp: u32,
) -> i32 {
    16
}

// ---- menus: none exist, so they're always empty.

#[win32_derive::dllexport]
pub fn AppendMenuW(
    _ctx: &mut Context,
    _hMenu: u32,
    _uFlags: u32,
    _uIDNewItem: u32,
    _lpNewItem: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn AppendMenuA(
    _ctx: &mut Context,
    _hMenu: u32,
    _uFlags: u32,
    _uIDNewItem: u32,
    _lpNewItem: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn DeleteMenu(_ctx: &mut Context, _hMenu: u32, _uPosition: u32, _uFlags: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn DrawMenuBar(_ctx: &mut Context, _hWnd: HWND) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetMenuItemCount(_ctx: &mut Context, _hMenu: u32) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn GetMenuState(_ctx: &mut Context, _hMenu: u32, _uId: u32, _uFlags: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn GetSubMenu(_ctx: &mut Context, _hMenu: u32, _nPos: i32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn GetMenuItemInfoW(
    _ctx: &mut Context,
    _hmenu: u32,
    _item: u32,
    _fByPosition: bool,
    _lpmii: u32,
) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn GetMenuItemInfoA(
    _ctx: &mut Context,
    _hmenu: u32,
    _item: u32,
    _fByPosition: bool,
    _lpmii: u32,
) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn SetMenuItemInfoW(
    _ctx: &mut Context,
    _hmenu: u32,
    _item: u32,
    _fByPositon: bool,
    _lpmii: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn SetMenuItemInfoA(
    _ctx: &mut Context,
    _hmenu: u32,
    _item: u32,
    _fByPositon: bool,
    _lpmii: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn LoadMenuA(_ctx: &mut Context, _hInstance: u32, _lpMenuName: u32) -> u32 {
    0
}

// ---- clipboard (empty) and hotkeys

#[win32_derive::dllexport]
pub fn OpenClipboard(_ctx: &mut Context, _hWndNewOwner: HWND) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn CloseClipboard(_ctx: &mut Context) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn EmptyClipboard(_ctx: &mut Context) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GetClipboardData(_ctx: &mut Context, _uFormat: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn SetClipboardData(_ctx: &mut Context, _uFormat: u32, _hMem: u32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn RegisterHotKey(
    _ctx: &mut Context,
    _hWnd: HWND,
    _id: i32,
    _fsModifiers: u32,
    _vk: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn UnregisterHotKey(_ctx: &mut Context, _hWnd: HWND, _id: i32) -> bool {
    true
}

/// GetKeyboardType: an IBM enhanced (101/102-key) keyboard (type 4, 12 function keys).
#[win32_derive::dllexport]
pub fn GetKeyboardType(_ctx: &mut Context, nTypeFlag: i32) -> i32 {
    match nTypeFlag {
        0 => 4,
        2 => 12,
        _ => 0,
    }
}

/// Menus aren't shown: destroying one succeeds.
#[win32_derive::dllexport]
pub fn DestroyMenu(_ctx: &mut Context, _hMenu: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn SetRectEmpty(ctx: &mut Context, lprc: Ptr<RECT>) -> bool {
    if lprc.addr == 0 {
        return false;
    }
    ctx.memory.write::<[i32; 4]>(lprc.addr, [0; 4]);
    true
}

/// There is no help viewer.
#[win32_derive::dllexport]
pub fn WinHelpA(
    _ctx: &mut Context,
    _hWndMain: HWND,
    _lpszHelp: u32,
    _uCommand: u32,
    _dwData: u32,
) -> bool {
    false
}

/// The system colors don't show anywhere (no window chrome): accepted.
#[win32_derive::dllexport]
pub fn SetSysColors(
    _ctx: &mut Context,
    _cElements: i32,
    _lpaElements: u32,
    _lpaRgbValues: u32,
) -> bool {
    true
}
