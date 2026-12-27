//! The service control manager as a standard user sees it on a machine with no services a
//! program can open: OpenSCManagerA connects for reading, OpenServiceA finds no service, and
//! anything that would change the services database is denied. Argument checks and errors
//! follow Wine's service.c conformance tests, which pass on Windows. Wine runs a real service
//! manager with services in it (registered as faked where we do less).

use runtime::Context;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_INVALID_ADDRESS: u32 = 487;
const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
const ERROR_DATABASE_DOES_NOT_EXIST: u32 = 1065;
const RPC_S_SERVER_UNAVAILABLE: u32 = 1722;

/// Rights a standard user isn't granted on the service control manager: creating services,
/// locking the database, changing boot configuration, writing its security.
// Wine: include/winsvc.h SC_MANAGER_* (facts); include/winnt.h GENERIC_*, DELETE, WRITE_DAC, WRITE_OWNER
const SCM_WRITE_RIGHTS: u32 = 0x0002 // SC_MANAGER_CREATE_SERVICE
    | 0x0008 // SC_MANAGER_LOCK
    | 0x0020 // SC_MANAGER_MODIFY_BOOT_CONFIG
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

/// Open service control manager handles (no service handle can ever be opened).
static SCM_HANDLES: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static NEXT_SCM: AtomicU32 = AtomicU32::new(0x5c00_0004);

fn handles() -> std::sync::MutexGuard<'static, Vec<u32>> {
    SCM_HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn is_scm(h: u32) -> bool {
    h != 0 && handles().contains(&h)
}

fn fail(err: u32) -> u32 {
    crate::kernel32::set_last_error(err);
    0
}

fn is_local_machine_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let stripped = name.strip_prefix("\\\\").unwrap_or(name);
    stripped.eq_ignore_ascii_case("THESEUS")
}

fn open_scm(machine: Option<String>, db: Option<String>, dwDesiredAccess: u32) -> u32 {
    if let Some(m) = machine.as_deref() {
        if !is_local_machine_name(m) {
            return fail(RPC_S_SERVER_UNAVAILABLE);
        }
    }
    if let Some(d) = db.as_deref() {
        if d.eq_ignore_ascii_case("ServicesFailed") {
            return fail(ERROR_DATABASE_DOES_NOT_EXIST);
        }
        if !d.is_empty() && !d.eq_ignore_ascii_case("ServicesActive") {
            return fail(ERROR_INVALID_NAME);
        }
    }
    if dwDesiredAccess & SCM_WRITE_RIGHTS != 0 {
        crate::faked::faked!(
            "advapi32",
            "OpenSCManager: write rights denied as for a standard user (Wine grants them)"
        );
        return fail(ERROR_ACCESS_DENIED);
    }
    let h = NEXT_SCM.fetch_add(4, Ordering::Relaxed);
    handles().push(h);
    crate::kernel32::set_last_error(0);
    h
}

/// OpenSCManagerA: a handle to the local manager's active database. Accepts NULL, "", or the
/// local computer name ("THESEUS" / "\\\\THESEUS"); any other remote machine is
/// RPC_S_SERVER_UNAVAILABLE.
// provenance: wine-informed dlls/sechost/service.c OpenSCManagerW
// Wine: dlls/sechost/service.c OpenSCManagerW; dlls/advapi32/tests/service.c test_open_scm
#[win32_derive::dllexport]
pub fn OpenSCManagerA(
    ctx: &mut Context,
    lpMachineName: u32,
    lpDatabaseName: u32,
    dwDesiredAccess: u32,
) -> u32 {
    let mem = &ctx.memory;
    let machine = if lpMachineName != 0 {
        let Some(b) = crate::guest::cstr(mem, lpMachineName) else {
            crate::guest::bad_pointer("OpenSCManagerA", lpMachineName);
            return fail(ERROR_INVALID_ADDRESS);
        };
        Some(String::from_utf8_lossy(b).into_owned())
    } else {
        None
    };
    let db = if lpDatabaseName != 0 {
        let Some(b) = crate::guest::cstr(mem, lpDatabaseName) else {
            crate::guest::bad_pointer("OpenSCManagerA", lpDatabaseName);
            return fail(ERROR_INVALID_ADDRESS);
        };
        Some(String::from_utf8_lossy(b).into_owned())
    } else {
        None
    };
    open_scm(machine, db, dwDesiredAccess)
}

/// OpenSCManagerW: wide variant of OpenSCManagerA.
// Wine: dlls/sechost/service.c OpenSCManagerW
#[win32_derive::dllexport]
pub fn OpenSCManagerW(
    ctx: &mut Context,
    lpMachineName: u32,
    lpDatabaseName: u32,
    dwDesiredAccess: u32,
) -> u32 {
    let machine = (lpMachineName != 0).then(|| super::wide_arg(ctx, lpMachineName));
    let db = (lpDatabaseName != 0).then(|| super::wide_arg(ctx, lpDatabaseName));
    open_scm(machine, db, dwDesiredAccess)
}

/// CloseServiceHandle: TRUE for an open handle, else FALSE with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/sechost/service.c CloseServiceHandle
// Wine: dlls/sechost/service.c CloseServiceHandle; dlls/advapi32/tests/service.c test_close (NULL: ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn CloseServiceHandle(_ctx: &mut Context, hSCObject: u32) -> bool {
    let mut open = handles();
    if hSCObject != 0 && open.contains(&hSCObject) {
        open.retain(|&h| h != hSCObject);
        return true;
    }
    drop(open);
    fail(ERROR_INVALID_HANDLE);
    false
}

/// OpenServiceA: no service can be opened. A handle that isn't the manager's is
/// ERROR_INVALID_HANDLE, a NULL name ERROR_INVALID_ADDRESS, and any name
/// ERROR_SERVICE_DOES_NOT_EXIST (faked: Wine has its services, such as the spooler).
// provenance: wine-informed dlls/sechost/service.c OpenServiceW
// Wine: dlls/sechost/service.c OpenServiceW; dlls/advapi32/tests/service.c test_open_svc
#[win32_derive::dllexport]
pub fn OpenServiceA(
    _ctx: &mut Context,
    hSCManager: u32,
    lpServiceName: u32,
    dwDesiredAccess: u32,
) -> u32 {
    let _ = dwDesiredAccess;
    if !is_scm(hSCManager) {
        return fail(ERROR_INVALID_HANDLE);
    }
    if lpServiceName == 0 {
        return fail(ERROR_INVALID_ADDRESS);
    }
    crate::faked::faked!(
        "advapi32",
        "OpenService: ERROR_SERVICE_DOES_NOT_EXIST for every name (no services installed; Wine has its own)"
    );
    fail(ERROR_SERVICE_DOES_NOT_EXIST)
}

/// CreateServiceA: a handle that isn't the manager's is ERROR_INVALID_HANDLE, a NULL name or
/// binary path ERROR_INVALID_ADDRESS; otherwise ERROR_ACCESS_DENIED, since a manager handle
/// never has SC_MANAGER_CREATE_SERVICE here (OpenSCManagerA).
// provenance: wine-informed dlls/sechost/service.c CreateServiceW
// Wine: dlls/sechost/service.c CreateServiceW; dlls/advapi32/tests/service.c test_create_delete_svc
#[win32_derive::dllexport]
pub fn CreateServiceA(
    _ctx: &mut Context,
    hSCManager: u32,
    lpServiceName: u32,
    lpDisplayName: u32,
    dwDesiredAccess: u32,
    dwServiceType: u32,
    dwStartType: u32,
    dwErrorControl: u32,
    lpBinaryPathName: u32,
    lpLoadOrderGroup: u32,
    lpdwTagId: u32,
    lpDependencies: u32,
    lpServiceStartName: u32,
    lpPassword: u32,
) -> u32 {
    let _ = (lpDisplayName, dwDesiredAccess, dwServiceType, dwStartType);
    let _ = (dwErrorControl, lpLoadOrderGroup, lpdwTagId, lpDependencies);
    let _ = (lpServiceStartName, lpPassword);
    if !is_scm(hSCManager) {
        return fail(ERROR_INVALID_HANDLE);
    }
    if lpServiceName == 0 || lpBinaryPathName == 0 {
        return fail(ERROR_INVALID_ADDRESS);
    }
    fail(ERROR_ACCESS_DENIED)
}

/// A call on a service handle: none can be opened, so every handle is ERROR_INVALID_HANDLE
/// (a manager handle too, as on Windows).
fn not_a_service() -> bool {
    fail(ERROR_INVALID_HANDLE);
    false
}

// provenance: wine-informed dlls/sechost/service.c DeleteService
// Wine: dlls/sechost/service.c DeleteService; dlls/advapi32/tests/service.c test_create_delete_svc (NULL: ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn DeleteService(_ctx: &mut Context, hService: u32) -> bool {
    let _ = hService;
    not_a_service()
}

// provenance: wine-informed dlls/sechost/service.c StartServiceW
// Wine: dlls/sechost/service.c StartServiceW (an invalid handle: ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn StartServiceA(
    _ctx: &mut Context,
    hService: u32,
    dwNumServiceArgs: u32,
    lpServiceArgVectors: u32,
) -> bool {
    let _ = (hService, dwNumServiceArgs, lpServiceArgVectors);
    not_a_service()
}

// provenance: wine-informed dlls/sechost/service.c ControlService
// Wine: dlls/sechost/service.c ControlService (an invalid handle: ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn ControlService(
    _ctx: &mut Context,
    hService: u32,
    dwControl: u32,
    lpServiceStatus: u32,
) -> bool {
    let _ = (hService, dwControl, lpServiceStatus);
    not_a_service()
}

#[cfg(test)]
#[path = "tests_service.rs"]
mod tests;
