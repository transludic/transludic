// provenance-file: wine-informed dlls/kernelbase/process.c; server/handle.c
//! SetHandleInformation: per-handle HANDLE_FLAG_INHERIT (1) and HANDLE_FLAG_PROTECT_FROM_CLOSE (2).

use std::collections::BTreeMap;
use std::sync::Mutex;

use runtime::Context;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const VALID_FLAGS: u32 = 0x3; // HANDLE_FLAG_INHERIT | HANDLE_FLAG_PROTECT_FROM_CLOSE

/// Per-handle flags stored by handle value.
static FLAGS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

/// Read stored handle flags for `raw` (0 if unset).
pub(crate) fn get_flags(raw: u32) -> u32 {
    if is_magic(raw) {
        return 0;
    }
    FLAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&raw)
        .copied()
        .unwrap_or(0)
}

/// Set stored handle flags for `raw` (masked to INHERIT | PROTECT_FROM_CLOSE).
pub(crate) fn set_flags(raw: u32, flags: u32) {
    if is_magic(raw) {
        return;
    }
    let f = flags & VALID_FLAGS;
    let mut map = FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    if f == 0 {
        map.remove(&raw);
    } else {
        map.insert(raw, f);
    }
}

/// Clear stored flags when handle `raw` is closed.
pub(crate) fn forget_flags(raw: u32) {
    FLAGS.lock().unwrap_or_else(|e| e.into_inner()).remove(&raw);
}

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
/// SetHandleInformation: updates HANDLE_FLAG_INHERIT and HANDLE_FLAG_PROTECT_FROM_CLOSE for an
/// open handle; a handle that names nothing is ERROR_INVALID_HANDLE; a magic pseudo-handle is
/// ERROR_ACCESS_DENIED.
// Wine: dlls/kernelbase/process.c SetHandleInformation; server/handle.c set_handle_flags
#[win32_derive::dllexport]
pub fn SetHandleInformation(ctx: &mut Context, hObject: u32, dwMask: u32, dwFlags: u32) -> bool {
    if is_magic(hObject) {
        super::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    if hObject == 0 || !crate::ntdll::handle_is_open(ctx, crate::HANDLE::from_raw(hObject)) {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let mask = dwMask & VALID_FLAGS;
    let cur = get_flags(hObject);
    set_flags(hObject, (cur & !mask) | (dwFlags & mask));
    true
}
