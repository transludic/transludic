// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! IsCharLowerA, HideCaret and DisableProcessWindowsGhosting.

#![allow(non_snake_case)]

use runtime::Context;

use crate::HANDLE;

const ERROR_ACCESS_DENIED: u32 = 5;
/// GetStringTypeW's CT_CTYPE1 bit for a lower-case letter (winnls.h).
const C1_LOWER: u16 = 2;

/// TRUE for a lower-case letter of the ANSI code page (1252).
///
/// Wine: the recorded row "IsCharLowerA" (all 256 characters).
#[win32_derive::dllexport(nolock)]
pub fn IsCharLowerA(_ctx: &mut Context, ch: u32) -> bool {
    let unit = crate::kernel32::cp1252_to_unicode(ch as u8);
    crate::kernel32::char_type(crate::kernel32::CT_CTYPE1, unit) & C1_LOWER != 0
}

/// We have no CreateCaret, so no window ever owns a caret: hiding "the caret of any window"
/// (NULL) succeeds, and naming a window is ERROR_ACCESS_DENIED, as for a window that doesn't
/// own the caret.
///
/// Wine: the recorded rows "HideCaret without a caret" and "HideCaret NULL without a caret".
#[win32_derive::dllexport(nolock)]
pub fn HideCaret(_ctx: &mut Context, hWnd: HANDLE) -> bool {
    if hWnd.is_null() {
        return true;
    }
    crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
    false
}

/// Turns off the replacing of a hung program's windows by "ghost" copies. We make no ghost
/// windows, so there is nothing to turn off, and the last error is left alone (the recorded row
/// shows 78 there, which is Wine saying that it does nothing).
///
/// Wine: the recorded row "DisableProcessWindowsGhosting".
#[win32_derive::dllexport(nolock)]
pub fn DisableProcessWindowsGhosting(_ctx: &mut Context) {}
