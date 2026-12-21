// provenance-file: wine-informed dlls/kernelbase/process.c; server/handle.c
//! SetHandleInformation: a handle's HANDLE_FLAG_INHERIT and HANDLE_FLAG_PROTECT_FROM_CLOSE.
//!
//! Divergence (faked!, kind "differs"): the flags aren't kept. This handle table can't hold
//! them per handle: a duplicate is the source's own handle value, counted once more
//! (DuplicateHandle, process.rs), where Windows makes a second handle with flags of its own;
//! and a child shares no handles with its parent (child.rs), so nothing is inherited for the
//! flag to choose. GetHandleInformation and NtQueryObject report both flags clear, as before.
//! What Wine checks is checked: a handle that names nothing fails with ERROR_INVALID_HANDLE, a
//! magic pseudo-handle with ERROR_ACCESS_DENIED (its flags can be read, not set).

use runtime::Context;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;

/// The magic pseudo-handles: the current process (-1, and 0x7fffffff as Wine's
/// get_magic_handle takes it), the current thread (-2), the process token (-4) and the
/// impersonation token (-6). The thread token (-5) names nothing unless the thread is
/// impersonating (its token is NULL), so it isn't one here.
// Wine: server/handle.c get_magic_handle
fn is_magic(raw: u32) -> bool {
    matches!(
        raw,
        0xffff_ffff | 0xffff_fffe | 0xffff_fffc | 0xffff_fffa | 0x7fff_ffff
    )
}

// provenance: wine-informed dlls/kernelbase/process.c SetHandleInformation
/// SetHandleInformation: TRUE for an open handle (the flags aren't kept: see the module notes);
/// a handle that names nothing is ERROR_INVALID_HANDLE (NtQueryObject's, or the server's
/// set_handle_info's, STATUS_INVALID_HANDLE); a magic pseudo-handle is ERROR_ACCESS_DENIED
/// (set_handle_flags: "we can retrieve but not set info for magic handles", and
/// NtSetInformationObject always asks to set both flags).
// Wine: dlls/kernelbase/process.c SetHandleInformation (NtQueryObject when the mask doesn't name
// both flags, then NtSetInformationObject ObjectHandleFlagInformation); dlls/ntdll/unix/file.c
// NtSetInformationObject (req->mask = HANDLE_FLAG_INHERIT | HANDLE_FLAG_PROTECT_FROM_CLOSE);
// server/handle.c set_handle_flags
#[win32_derive::dllexport]
pub fn SetHandleInformation(ctx: &mut Context, hObject: u32, dwMask: u32, dwFlags: u32) -> bool {
    // NULL names nothing (server/handle.c get_handle_obj), even in a context whose thread has no
    // handle of its own (handle_is_open matches ctx.thread_handle, 0 there).
    // A magic handle is refused before the table is looked at (set_handle_flags).
    if is_magic(hObject) {
        super::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    if hObject == 0 || !crate::ntdll::handle_is_open(ctx, crate::HANDLE::from_raw(hObject)) {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let _ = (dwMask, dwFlags);
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "SetHandleInformation: handle flags aren't kept (HANDLE_FLAG_INHERIT and HANDLE_FLAG_PROTECT_FROM_CLOSE: GetHandleInformation reports 0, CloseHandle still closes)"
    );
    true
}
