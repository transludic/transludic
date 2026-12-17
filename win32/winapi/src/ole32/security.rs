//! CoInitializeSecurity (Crysis imports it). There is no cross-process COM here, so the
//! process's default security has nothing to apply to.
// provenance-default: wine-informed

use runtime::Context;
use std::sync::atomic::{AtomicBool, Ordering};

/// RPC_E_TOO_LATE.
const RPC_E_TOO_LATE: u32 = 0x8001_0119;

static CALLED: AtomicBool = AtomicBool::new(false);

/// CoInitializeSecurity: S_OK the first time, RPC_E_TOO_LATE after that (Microsoft's documented
/// answer once it "has already been called"). Wine answers S_OK every time (a FIXME stub):
/// Microsoft wins where the two differ. The levels are recorded nowhere (no COM call ever
/// leaves the process), registered as faked.
// Wine: dlls/combase/combase.c CoInitializeSecurity (FIXME stub, S_OK); Microsoft docs:
// CoInitializeSecurity return values (RPC_E_TOO_LATE)
#[win32_derive::dllexport]
pub fn CoInitializeSecurity(
    _ctx: &mut Context,
    pSecDesc: u32,
    cAuthSvc: i32,
    asAuthSvc: u32,
    pReserved1: u32,
    dwAuthnLevel: u32,
    dwImpLevel: u32,
    pAuthList: u32,
    dwCapabilities: u32,
    pReserved3: u32,
) -> u32 {
    let _ = (
        pSecDesc, cAuthSvc, asAuthSvc, pReserved1, pAuthList, pReserved3,
    );
    if CALLED.swap(true, Ordering::Relaxed) {
        return RPC_E_TOO_LATE;
    }
    crate::faked::faked!(
        "ole32",
        "CoInitializeSecurity: S_OK; the authentication and impersonation levels apply to nothing (no cross-process COM)"
    );
    log::debug!(
        "CoInitializeSecurity(authn {dwAuthnLevel}, imp {dwImpLevel}, caps {dwCapabilities:#x})"
    );
    0 // S_OK
}

#[cfg(test)]
#[path = "tests_security.rs"]
mod tests;
