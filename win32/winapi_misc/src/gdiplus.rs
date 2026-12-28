// provenance: clean Microsoft's GDI+ flat API pages, Wine's dlls/gdiplus/tests, recorded runs of gdip22.c
//! gdiplus.dll, the part of the GDI+ flat API that loads a picture and draws it, for 32-bit and
//! 64-bit callers.
//!
//! Images and graphics are numbers of one table of ours that knows each one's kind: a call with a
//! freed or foreign number returns InvalidParameter.

#![allow(non_snake_case)]

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::Uptr;
use crate::guest;

// GpStatus (gdiplustypes.h, Status).
const OK: u32 = 0;
const GENERIC_ERROR: u32 = 1;
const INVALID_PARAMETER: u32 = 2;
const UNSUPPORTED_GDIPLUS_VERSION: u32 = 17;

/// The names a program can get with GetProcAddress (the loader's table takes them from here).
/// The two Notification functions are no exports of Windows' DLL: GdiplusStartup hands out their
/// addresses.
pub const EXPORTS: &[&str] = &[
    "GdiplusStartup",
    "GdiplusShutdown",
    "GdipAlloc",
    "GdipFree",
    "GdiplusNotificationHook",
    "GdiplusNotificationUnhook",
];

struct State {
    /// The tokens that GdiplusShutdown hasn't taken back.
    tokens: BTreeSet<u32>,
    issued: u32,
}

impl State {
    /// The next number for a token or an object; none is issued twice.
    fn number(&mut self) -> u32 {
        self.issued = self.issued.wrapping_add(8);
        0x6700_0000u32.wrapping_add(self.issued)
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    tokens: BTreeSet::new(),
    issued: 0,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A program's pointer that a call needs: None for NULL, and above 4 GB, where no memory is.
fn pointer(p: Uptr) -> Option<u32> {
    u32::try_from(p.0).ok().filter(|&p| p != 0)
}

fn read_u32(ctx: &Context, at: u32) -> Option<u32> {
    guest::user_bytes(&ctx.memory, at, 4)?
        .first_chunk()
        .map(|b| u32::from_le_bytes(*b))
}

/// Make a token and store it at `out`.
fn new_token(ctx: &mut Context, out: u32) -> u32 {
    let token = state().number();
    if !guest::write_ptr(ctx, out, u64::from(token)) {
        return INVALID_PARAMETER;
    }
    state().tokens.insert(token);
    OK
}

fn startup(ctx: &mut Context, token: Uptr, input: Uptr, output: Uptr) -> u32 {
    let (Some(token), Some(input)) = (pointer(token), pointer(input)) else {
        return INVALID_PARAMETER;
    };
    // GdiplusStartupInput: GdiplusVersion, DebugEventCallback, SuppressBackgroundThread,
    // SuppressExternalCodecs; the callback is a pointer.
    let size = guest::ptr_size(ctx);
    let Some(version) = read_u32(ctx, input) else {
        return INVALID_PARAMETER;
    };
    if !(1..=2).contains(&version) {
        return UNSUPPORTED_GDIPLUS_VERSION;
    }
    let Some(suppress) = input
        .checked_add(size.saturating_mul(2))
        .and_then(|at| read_u32(ctx, at))
    else {
        return INVALID_PARAMETER;
    };
    if suppress != 0 {
        // GdiplusStartupOutput: the two functions the program calls around its message loop.
        let Some(output) = pointer(output) else {
            return INVALID_PARAMETER;
        };
        let (Some(hook), Some(unhook), Some(second)) = (
            crate::kernel32::lookup_export("gdiplus", "GdiplusNotificationHook"),
            crate::kernel32::lookup_export("gdiplus", "GdiplusNotificationUnhook"),
            output.checked_add(size),
        ) else {
            crate::faked::faked!(
                "gdiplus",
                "GdiplusStartup: no notification hooks to hand out"
            );
            return GENERIC_ERROR;
        };
        if !guest::write_ptr(ctx, output, u64::from(hook))
            || !guest::write_ptr(ctx, second, u64::from(unhook))
        {
            return INVALID_PARAMETER;
        }
    }
    new_token(ctx, token)
}

/// <https://learn.microsoft.com/en-us/windows/win32/api/gdiplusinit/nf-gdiplusinit-gdiplusstartup>.
/// The statuses for NULL arguments and versions 0, 2 and 4: recorded rows of gdip22.c. We have no
/// background thread, so a program that suppresses it gets the same GDI+.
#[win32_derive::dllexport]
pub fn GdiplusStartup(ctx: &mut Context, token: Uptr, input: Uptr, output: Uptr) -> u32 {
    startup(ctx, token, input, output)
}

/// Recorded rows of gdip22.c (`done` follows a shutdown). Nothing is freed: what the program
/// still has keeps working, and what was left is logged.
#[win32_derive::dllexport]
pub fn GdiplusShutdown(ctx: &mut Context, token: Uptr) {
    let _ = ctx;
    let mut state = state();
    let known = u32::try_from(token.0).is_ok_and(|t| state.tokens.remove(&t));
    if !known {
        log::warn!("GdiplusShutdown: no token {:#x}", token.0);
    }
}

/// Recorded rows of gdip22.c (`alloc`): memory of the process heap, also before GdiplusStartup.
#[win32_derive::dllexport]
pub fn GdipAlloc(ctx: &mut Context, size: Uptr) -> Uptr {
    let Ok(size) = u32::try_from(size.0) else {
        return Uptr(0);
    };
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let flags = crate::kernel32::HEAP_FLAGS::empty();
    Uptr(u64::from(crate::kernel32::HeapAlloc(
        ctx, heap, flags, size,
    )))
}

/// Recorded rows of gdip22.c (`GdipFree(b)`, `GdipFree(NULL)`).
#[win32_derive::dllexport]
pub fn GdipFree(ctx: &mut Context, ptr: Uptr) {
    if let Some(p) = pointer(ptr) {
        let heap = crate::kernel32::GetProcessHeap(ctx);
        crate::kernel32::HeapFree(ctx, heap, 0u32, crate::Ptr::new(p));
    }
}

/// GdiplusStartupOutput's NotificationHook (the GdiplusStartup page above): it gives a token of
/// its own for the matching Unhook. Recorded row `startup without a thread, hooks`.
#[win32_derive::dllexport]
pub fn GdiplusNotificationHook(ctx: &mut Context, token: Uptr) -> u32 {
    match pointer(token) {
        Some(token) => new_token(ctx, token),
        None => INVALID_PARAMETER,
    }
}

/// GdiplusStartupOutput's NotificationUnhook (the GdiplusStartup page above).
#[win32_derive::dllexport]
pub fn GdiplusNotificationUnhook(ctx: &mut Context, token: Uptr) {
    let _ = ctx;
    if let Ok(token) = u32::try_from(token.0) {
        state().tokens.remove(&token);
    }
}
