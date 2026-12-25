//! GetWindowRgn. Windows here never have a region: SetWindowRgn isn't implemented (unimpl.rs),
//! so a window's region is always none.
// provenance-default: wine-informed

use runtime::Context;

use super::HWND;

const ERROR: i32 = 0;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// Wine: dlls/win32u/window.c NtUserGetWindowRgnEx: a window without a region is ERROR (0) and
/// `hrgn` is left alone, the last error unchanged; an invalid window is ERROR with
/// ERROR_INVALID_WINDOW_HANDLE (get_window_region's status). (CryScriptSystem.dll imports it.)
#[win32_derive::dllexport(nolock)]
pub fn GetWindowRgn(_ctx: &mut Context, hWnd: HWND, hRgn: u32) -> i32 {
    if !super::wnd::is_window(hWnd.to_raw()) && hWnd.to_raw() != super::DESKTOP_HWND {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return ERROR;
    }
    ERROR
}
