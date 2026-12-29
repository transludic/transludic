//! _set_error_mode (issue 2171: Crysis looks it up with GetProcAddress on msvcrt and got NULL):
//! where the C runtime writes its error messages (_OUT_TO_DEFAULT, _OUT_TO_STDERR, _OUT_TO_MSGBOX),
//! or, with _REPORT_ERRMODE, a query of the current mode.
// provenance-default: clean (written from Microsoft's documentation and probes of Microsoft's own
// msvcrt.dll and of Wine, not from Wine's msvcrt source)

use runtime::Context;
use std::sync::atomic::{AtomicI32, Ordering};

pub const _OUT_TO_DEFAULT: i32 = 0;
pub const _OUT_TO_STDERR: i32 = 1;
pub const _OUT_TO_MSGBOX: i32 = 2;
pub const _REPORT_ERRMODE: i32 = 3;

/// The process's error mode (one C runtime per process here).
static ERROR_MODE: AtomicI32 = AtomicI32::new(_OUT_TO_DEFAULT);

/// The current error mode. Nothing reads it yet: abort, _assert and the runtime-error paths
/// write to the console whatever the mode is (abort logs that with faked!).
pub fn error_mode() -> i32 {
    ERROR_MODE.load(Ordering::Relaxed)
}

/// _set_error_mode: set the error mode and return the previous one; _REPORT_ERRMODE returns the
/// current mode and changes nothing. Any other value returns -1 and leaves the mode and errno as
/// they were: what Microsoft's msvcrt.dll 6.00.8797.0 does (probes/msvcrt_set_error_mode.native.txt,
/// from deusex-web's tools/wineprobe/msvcrt_set_error_mode.c). Microsoft's later documentation
/// describes the invalid parameter handler and EINVAL there; that is msvcr80+, with no oracle yet.
// Wine: dlls/msvcrt/exit.c _set_error_mode (msvcrt.spec and every msvcr*.spec export it) stores
// any value except _REPORT_ERRMODE and returns the old mode, with no check
// (probes/msvcrt_set_error_mode.wine.txt). We follow Microsoft's msvcrt.dll.
#[win32_derive::dllexport(cdecl)]
pub fn _set_error_mode(_ctx: &mut Context, mode: i32) -> i32 {
    match mode {
        _OUT_TO_DEFAULT | _OUT_TO_STDERR | _OUT_TO_MSGBOX => {
            ERROR_MODE.swap(mode, Ordering::Relaxed)
        }
        _REPORT_ERRMODE => error_mode(),
        _ => -1,
    }
}
