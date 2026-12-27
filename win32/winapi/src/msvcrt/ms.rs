//! Where Microsoft's own C runtimes differ from Wine's, and Theseus follows Microsoft (the
//! user's rule, 2026-12-08: real Microsoft behaviour is the oracle where we have it, Wine where we
//! have nothing else, a game's outcome breaking a tie). The behaviour was observed with the
//! runtimes games ship, msvcrt.dll 6.00.8797 (undyingdemo) and msvcr71.dll 7.10.3052.4 (civ4bts),
//! run under Wine 12 beside deusex-web's tools/wineprobe/msvcrt_ms.c (its *.native.txt outputs;
//! issues 0729-0736). Where both agree it holds for msvcrt.dll and msvcr71; where only msvcr71
//! 7.10 was seen to do it, for msvcr71. msvcr80 and later keep Wine's behaviour (not measured).
//! The code here is written from those observations and Microsoft's documentation.
//!
//! Those runtimes served no 64-bit program. A 64-bit caller's msvcrt.dll was recorded apart
//! (ticket 3574, the recording in tests_crt_rules_x64.rs) and follows the other branch.

use runtime::Context;

/// Whether the loaded runtime is msvcrt.dll (0) or msvcr71, in either width: for what is the
/// same in both (a NULL argument's treatment).
pub(super) fn ms_crt() -> bool {
    matches!(super::version::msvcr_ver(), 0 | 71)
}

/// Whether this caller gets Microsoft 6.00 and 7.10's shared behaviour: a 32-bit program's
/// msvcrt.dll and msvcr71.
pub(super) fn ms_crt_for(ctx: &Context) -> bool {
    !ctx.cpu.long_mode() && ms_crt()
}

/// Whether the loaded runtime is msvcr71, for what only Microsoft's 7.10 was seen to do.
pub(super) fn ms71() -> bool {
    super::version::msvcr_ver() == 71
}

// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _sys_errlist (observed) and Microsoft's errno documentation
/// strerror's messages, _sys_errlist, as Microsoft's runtimes have them (issue 0731; 0584 had
/// moved them to Wine's wording when Wine was the only oracle). Numbers without a message are
/// "Unknown error".
pub(super) const ERRLIST: [&str; 44] = [
    "No error",
    "Operation not permitted",
    "No such file or directory",
    "No such process",
    "Interrupted function call",
    "Input/output error",
    "No such device or address",
    "Arg list too long",
    "Exec format error",
    "Bad file descriptor",
    "No child processes",
    "Resource temporarily unavailable",
    "Not enough space",
    "Permission denied",
    "Bad address",
    "Unknown error",
    "Resource device",
    "File exists",
    "Improper link",
    "No such device",
    "Not a directory",
    "Is a directory",
    "Invalid argument",
    "Too many open files in system",
    "Too many open files",
    "Inappropriate I/O control operation",
    "Unknown error",
    "File too large",
    "No space left on device",
    "Invalid seek",
    "Read-only file system",
    "Too many links",
    "Broken pipe",
    "Domain error",
    "Result too large",
    "Unknown error",
    "Resource deadlock avoided",
    "Unknown error",
    "Filename too long",
    "No locks available",
    "Function not implemented",
    "Directory not empty",
    "Illegal byte sequence",
    "Unknown error",
];

// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _fpclass (observed)
/// _fpclass: the class of `num`. Microsoft's runtimes call a signaling NaN quiet (_FPCLASS_QNAN;
/// the value goes through the x87 stack, which quiets it); Wine's reports _FPCLASS_SNAN
/// (issue 0729), which msvcr80 and later keep.
// Wine: dlls/msvcrt/math.c _fpclass (the classes otherwise: super::msvcr71::fpclass_wine).
#[win32_derive::dllexport(cdecl)]
pub fn _fpclass(ctx: &mut Context, num: f64) -> i32 {
    let class = super::msvcr71::fpclass_wine(num);
    if class == super::msvcr71::FPCLASS_SNAN && ms_crt_for(ctx) {
        super::msvcr71::FPCLASS_QNAN
    } else {
        class
    }
}
