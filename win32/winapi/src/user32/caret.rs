//! The caret's blink time (GetCaretBlinkTime/SetCaretBlinkTime). The caret itself isn't drawn.

#![allow(non_snake_case)]

use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

/// Windows's default blink time: HKCU\Control Panel\Desktop\CursorBlinkRate is "530" on a fresh
/// install (Microsoft's documented default for the "Cursor blink rate" setting).
pub const DEFAULT_CARET_BLINK_TIME: u32 = 530;

/// The blink time in milliseconds. It is system-wide on Windows and process-wide in Wine.
static BLINK_TIME: AtomicU32 = AtomicU32::new(DEFAULT_CARET_BLINK_TIME);

/// The caret's blink time in milliseconds (INFINITE, 0xffffffff, means it doesn't blink).
/// Wine: dlls/win32u/input.c NtUserGetCaretBlinkTime returns caret.timeout, which is read from
/// CursorBlinkRate (500 when the key is missing; Windows's default value is 530).
// provenance: wine-informed dlls/win32u/input.c NtUserGetCaretBlinkTime (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn GetCaretBlinkTime(_ctx: &mut Context) -> u32 {
    BLINK_TIME.load(Ordering::Relaxed)
}

/// Sets the blink time; always TRUE. Wine: dlls/win32u/input.c NtUserSetCaretBlinkTime stores
/// any value (INFINITE included) and returns TRUE.
// provenance: wine-informed dlls/win32u/input.c NtUserSetCaretBlinkTime (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn SetCaretBlinkTime(_ctx: &mut Context, uMSeconds: u32) -> bool {
    BLINK_TIME.store(uMSeconds, Ordering::Relaxed);
    true
}
