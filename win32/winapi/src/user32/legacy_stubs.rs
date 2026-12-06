//! user32 functions only id Tech 4's statically linked MFC tools reach (menus, scroll bars, DDE,
//! help): reported and failed (or succeeded where doing nothing is right). Prey's engine imports
//! them; the game never opens the tools.

use runtime::Context;

#[win32_derive::dllexport]
pub fn BeginDeferWindowPos(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!BeginDeferWindowPos", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn CloseWindow(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!CloseWindow", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn CreateMenu(_ctx: &mut Context) -> u32 {
    crate::unimplemented_call!("user32!CreateMenu", 0x0u32)
}

#[win32_derive::dllexport]
pub fn CreatePopupMenu(_ctx: &mut Context) -> u32 {
    crate::unimplemented_call!("user32!CreatePopupMenu", 0x0u32)
}

#[win32_derive::dllexport]
pub fn DeferWindowPos(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) -> u32 {
    crate::unimplemented_call!("user32!DeferWindowPos", a0, a0, a1, a2, a3, a4, a5, a6, a7)
}

#[win32_derive::dllexport]
pub fn DestroyMenu(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!DestroyMenu", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn EnableMenuItem(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!EnableMenuItem", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn EndDeferWindowPos(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!EndDeferWindowPos", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn GetCaretPos(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetCaretPos", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetDCEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetDCEx", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetMenuCheckMarkDimensions(_ctx: &mut Context) -> u32 {
    crate::unimplemented_call!("user32!GetMenuCheckMarkDimensions", 0x000d000du32)
}

#[win32_derive::dllexport]
pub fn GetMenuItemID(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!GetMenuItemID", 0xffffffffu32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetMenuStringA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!GetMenuStringA", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn GetNextDlgTabItem(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetNextDlgTabItem", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetScrollPos(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!GetScrollPos", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetSystemMenu(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!GetSystemMenu", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetWindowDC(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetWindowDC", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GrayStringA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
) -> u32 {
    crate::unimplemented_call!(
        "user32!GrayStringA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8
    )
}

#[win32_derive::dllexport]
pub fn InsertMenuA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!InsertMenuA", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn InsertMenuItemA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!InsertMenuItemA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ModifyMenuA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!ModifyMenuA", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn RemoveMenu(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!RemoveMenu", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn ReuseDDElParam(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!ReuseDDElParam", a4, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SetMenuItemBitmaps(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!SetMenuItemBitmaps", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SetScrollPos(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!SetScrollPos", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn SetScrollRange(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!SetScrollRange", 0x1u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SetWindowPlacement(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowPlacement", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ShowOwnedPopups(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!ShowOwnedPopups", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ShowScrollBar(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!ShowScrollBar", 0x1u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn TabbedTextOutA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) -> u32 {
    crate::unimplemented_call!(
        "user32!TabbedTextOutA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7
    )
}

#[win32_derive::dllexport]
pub fn UnpackDDElParam(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!UnpackDDElParam", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn WinHelpA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!WinHelpA", 0x0u32, a0, a1, a2, a3)
}
