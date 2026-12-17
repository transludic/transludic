//! The service control manager, checked against Wine's dlls/advapi32/tests/service.c (whose
//! checks pass on Windows): test_open_scm, test_open_svc, test_create_delete_svc, test_close.

use super::*;

fn last(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

/// test_open_scm: no access rights and SC_MANAGER_CONNECT succeed (last error ERROR_SUCCESS);
/// "DoesNotExist" is ERROR_INVALID_NAME, "ServicesFailed" ERROR_DATABASE_DOES_NOT_EXIST, a
/// remote host RPC_S_SERVER_UNAVAILABLE (Windows), "" the local machine.
#[test]
fn open_scm_as_wine_tests() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 13]>(0x2000, *b"DoesNotExist\0");
    ctx.memory.write::<[u8; 15]>(0x2010, *b"ServicesFailed\0");
    ctx.memory.write::<[u8; 15]>(0x2020, *b"ServicesActive\0");
    ctx.memory.write::<[u8; 13]>(0x2030, *b"DOESNOTEXIST\0");
    ctx.memory.write::<u8>(0x2040, 0);
    const CONNECT: u32 = 1;

    crate::kernel32::set_last_error(0xdead_beef);
    let h = OpenSCManagerA(&mut ctx, 0, 0, 0);
    assert_ne!(h, 0);
    assert!(CloseServiceHandle(&mut ctx, h));

    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(OpenSCManagerA(&mut ctx, 0, 0x2000, CONNECT), 0);
    assert_eq!(last(&mut ctx), 123);
    assert_eq!(OpenSCManagerA(&mut ctx, 0, 0x2010, CONNECT), 0);
    assert_eq!(last(&mut ctx), 1065);
    assert_eq!(OpenSCManagerA(&mut ctx, 0x2030, 0x2020, CONNECT), 0);
    assert_eq!(last(&mut ctx), 1722);

    let h = OpenSCManagerA(&mut ctx, 0x2040, 0x2020, CONNECT);
    assert_ne!(h, 0);
    assert!(CloseServiceHandle(&mut ctx, h));

    crate::kernel32::set_last_error(0xdead_beef);
    let h = OpenSCManagerA(&mut ctx, 0, 0, CONNECT);
    assert_ne!(h, 0);
    assert_eq!(last(&mut ctx), 0);
    assert!(CloseServiceHandle(&mut ctx, h));
    // Closed: no longer a handle.
    assert!(!CloseServiceHandle(&mut ctx, h));
    assert_eq!(last(&mut ctx), 6);
}

/// test_create_delete_svc: a standard user's SC_MANAGER_ALL_ACCESS is ERROR_ACCESS_DENIED (the
/// tests skip on it: "Not enough rights").
#[test]
fn open_scm_all_access_denied() {
    let mut ctx = crate::test_util::context();
    assert_eq!(OpenSCManagerA(&mut ctx, 0, 0, 0xf003f), 0);
    assert_eq!(last(&mut ctx), 5);
}

/// test_open_svc: NULL manager ERROR_INVALID_HANDLE, NULL name ERROR_INVALID_ADDRESS,
/// "deadbeef" ERROR_SERVICE_DOES_NOT_EXIST.
#[test]
fn open_service_as_wine_tests() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 9]>(0x2000, *b"deadbeef\0");
    const GENERIC_READ: u32 = 0x8000_0000;
    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(OpenServiceA(&mut ctx, 0, 0, 0), 0);
    assert_eq!(last(&mut ctx), 6);
    let scm = OpenSCManagerA(&mut ctx, 0, 0, 1);
    assert_eq!(OpenServiceA(&mut ctx, scm, 0, GENERIC_READ), 0);
    assert_eq!(last(&mut ctx), 487);
    assert_eq!(OpenServiceA(&mut ctx, scm, 0x2000, GENERIC_READ), 0);
    assert_eq!(last(&mut ctx), 1060);
    assert!(CloseServiceHandle(&mut ctx, scm));
}

/// test_create_delete_svc: NULL manager ERROR_INVALID_HANDLE; NULL name or path
/// ERROR_INVALID_ADDRESS; name and path on a SC_MANAGER_CONNECT handle ERROR_ACCESS_DENIED;
/// DeleteService(NULL) ERROR_INVALID_HANDLE.
#[test]
fn create_delete_service_as_wine_tests() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 8]>(0x2000, *b"winetst\0");
    ctx.memory.write::<[u8; 12]>(0x2010, *b"c:\\a\\b.exe\0\0");
    crate::kernel32::set_last_error(0xdead_beef);
    let create = |ctx: &mut Context, scm, name, path| {
        CreateServiceA(ctx, scm, name, 0, 0, 0, 0, 0, path, 0, 0, 0, 0, 0)
    };
    assert_eq!(create(&mut ctx, 0, 0, 0), 0);
    assert_eq!(last(&mut ctx), 6);
    let scm = OpenSCManagerA(&mut ctx, 0, 0, 1);
    for (name, path) in [(0, 0), (0x2000, 0), (0, 0x2010)] {
        crate::kernel32::set_last_error(0xdead_beef);
        assert_eq!(create(&mut ctx, scm, name, path), 0);
        assert_eq!(last(&mut ctx), 487, "{name:#x} {path:#x}");
    }
    assert_eq!(create(&mut ctx, scm, 0x2000, 0x2010), 0);
    assert_eq!(last(&mut ctx), 5);

    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!DeleteService(&mut ctx, 0));
    assert_eq!(last(&mut ctx), 6);
    // A manager handle isn't a service handle.
    assert!(!DeleteService(&mut ctx, scm));
    assert_eq!(last(&mut ctx), 6);
    assert!(!StartServiceA(&mut ctx, scm, 0, 0));
    assert_eq!(last(&mut ctx), 6);
    assert!(!ControlService(&mut ctx, 0, 1, 0x3000));
    assert_eq!(last(&mut ctx), 6);
    assert!(CloseServiceHandle(&mut ctx, scm));
}

/// test_close: CloseServiceHandle(NULL) is FALSE with ERROR_INVALID_HANDLE.
#[test]
fn close_null_handle() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!CloseServiceHandle(&mut ctx, 0));
    assert_eq!(last(&mut ctx), 6);
}
