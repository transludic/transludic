//! wtsapi32.dll: Remote Desktop Services / Terminal Services session notification APIs.
//!
//! Tracks windows registered for session change notifications in a single local session.
//! No `WM_WTSSESSION_CHANGE` messages are delivered because session switching does not occur.
// provenance-default: wine-informed (dlls/wtsapi32/wtsapi32.c, dlls/wtsapi32/wtsapi32.spec)

use std::sync::Mutex;

use runtime::Context;

use crate::user32::HWND;

const NOTIFY_FOR_THIS_SESSION: u32 = 0;
const NOTIFY_FOR_ALL_SESSIONS: u32 = 1;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_FOUND: u32 = 1168;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// The registered windows, each once per registration.
static SESSION_NOTIFICATIONS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn registrations() -> std::sync::MutexGuard<'static, Vec<u32>> {
    SESSION_NOTIFICATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn window_destroyed(hwnd: u32) {
    registrations().retain(|&h| h != hwnd);
}

/// WTSRegisterSessionNotification: validates the window handle and flags, records the
/// registration, and returns TRUE. No `WM_WTSSESSION_CHANGE` messages are sent here. Every
/// registration needs an unregister of its own (Microsoft, WTSRegisterSessionNotification,
/// remarks); a destroyed window's go with it.
// provenance: wine-informed dlls/wtsapi32/wtsapi32.c WTSRegisterSessionNotification
// Wine: dlls/wtsapi32/wtsapi32.c WTSRegisterSessionNotification (stub returning TRUE;
// Windows validates hWnd and NOTIFY_FOR_THIS_SESSION/NOTIFY_FOR_ALL_SESSIONS)
#[win32_derive::dllexport]
pub fn WTSRegisterSessionNotification(ctx: &mut Context, hWnd: HWND, dwFlags: u32) -> bool {
    if !crate::user32::IsWindow(ctx, hWnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    if dwFlags != NOTIFY_FOR_THIS_SESSION && dwFlags != NOTIFY_FOR_ALL_SESSIONS {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let raw = hWnd.to_raw();
    crate::user32::add_destroy_hook(window_destroyed);
    registrations().push(raw);
    crate::faked::faked!(
        "wtsapi32",
        "WTSRegisterSessionNotification: recorded window registration without delivering WM_WTSSESSION_CHANGE"
    );
    true
}

/// WTSUnRegisterSessionNotification: takes back one registration of the window; FALSE with
/// ERROR_NOT_FOUND when there is none left (the error code is our choice).
// Source: Microsoft, WTSRegisterSessionNotification, remarks (one unregister per register).
// provenance: wine-informed dlls/wtsapi32/wtsapi32.c WTSUnRegisterSessionNotification
// Wine: dlls/wtsapi32/wtsapi32.c WTSUnRegisterSessionNotification
#[win32_derive::dllexport]
pub fn WTSUnRegisterSessionNotification(ctx: &mut Context, hWnd: HWND) -> bool {
    if !crate::user32::IsWindow(ctx, hWnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let raw = hWnd.to_raw();
    let mut reg = registrations();
    if let Some(pos) = reg.iter().position(|&h| h == raw) {
        reg.remove(pos);
        return true;
    }
    drop(reg);
    crate::kernel32::set_last_error(ERROR_NOT_FOUND);
    false
}

/// WTSRegisterSessionNotificationEx: server-scoped variant; accepts WTS_CURRENT_SERVER_HANDLE (0).
// provenance: wine-informed dlls/wtsapi32/wtsapi32.c WTSRegisterSessionNotificationEx
// Wine: dlls/wtsapi32/wtsapi32.c WTSRegisterSessionNotificationEx
#[win32_derive::dllexport]
pub fn WTSRegisterSessionNotificationEx(
    ctx: &mut Context,
    hServer: u32,
    hWnd: HWND,
    dwFlags: u32,
) -> bool {
    if hServer != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    WTSRegisterSessionNotification(ctx, hWnd, dwFlags)
}

/// WTSUnRegisterSessionNotificationEx: server-scoped variant; accepts WTS_CURRENT_SERVER_HANDLE (0).
// provenance: wine-informed dlls/wtsapi32/wtsapi32.c WTSUnRegisterSessionNotificationEx
// Wine: dlls/wtsapi32/wtsapi32.c WTSUnRegisterSessionNotificationEx
#[win32_derive::dllexport]
pub fn WTSUnRegisterSessionNotificationEx(ctx: &mut Context, hServer: u32, hWnd: HWND) -> bool {
    if hServer != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    WTSUnRegisterSessionNotification(ctx, hWnd)
}

#[cfg(test)]
#[path = "wtsapi32_tests.rs"]
mod tests;
