//! Impersonation, MapGenericMask and GetNamedSecurityInfoA; expected values from Wine's
//! dlls/advapi32/tests/security.c (test_AccessCheck, test_GetNamedSecurityInfoA) and
//! RtlMapGenericMask's definition (dlls/ntdll/sec.c).

use super::*;

/// test_AccessCheck: no thread token (ERROR_NO_TOKEN); after ImpersonateSelf OpenThreadToken
/// succeeds; RevertToSelf succeeds and the thread has no token again.
#[test]
fn impersonate_self_gives_the_thread_a_token() {
    let mut ctx = crate::test_util::context();
    let current_thread = 0xffff_fffe;
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!crate::advapi32::OpenThreadToken(
        &mut ctx,
        current_thread,
        8,
        true,
        0x3000
    ));
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1008);
    assert!(ImpersonateSelf(&mut ctx, 1)); // SecurityIdentification
    ctx.memory.write::<u32>(0x3000, 0);
    assert!(crate::advapi32::OpenThreadToken(
        &mut ctx,
        current_thread,
        8,
        true,
        0x3000
    ));
    assert_ne!(ctx.memory.read::<u32>(0x3000), 0);
    assert!(RevertToSelf(&mut ctx));
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!crate::advapi32::OpenThreadToken(
        &mut ctx,
        current_thread,
        8,
        true,
        0x3000
    ));
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1008);
}

/// RtlMapGenericMask: each generic bit adds its mapping and is cleared; other bits stay.
#[test]
fn map_generic_mask() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u32; 4]>(0x2010, [0x1, 0x2, 0x4, 0x8]);
    ctx.memory.write::<u32>(0x2000, 0x9000_0100); // GENERIC_READ | GENERIC_ALL | 0x100
    MapGenericMask(&mut ctx, 0x2000, 0x2010);
    assert_eq!(ctx.memory.read::<u32>(0x2000), 0x109);
    ctx.memory.write::<u32>(0x2000, 0x6000_0000); // GENERIC_WRITE | GENERIC_EXECUTE
    MapGenericMask(&mut ctx, 0x2000, 0x2010);
    assert_eq!(ctx.memory.read::<u32>(0x2000), 0x6);
}

/// test_AccessCheck: granted is the (specific) access asked for, status TRUE; an access mask
/// with generic bits left in (0xffffffff) is FALSE with ERROR_GENERIC_NOT_MAPPED.
#[test]
fn access_check_as_wine_tests() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u32; 4]>(0x2010, [0x1, 0x2, 0x4, 0x8]);
    let (granted, status) = (0x3000, 0x3004);
    let tok = crate::advapi32::TOKEN_HANDLE;
    assert!(crate::advapi32::AccessCheck(
        &mut ctx, 0x2100, tok, 0x1ff, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 1);
    assert_eq!(ctx.memory.read::<u32>(granted), 0x1ff);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx, 0x2100, tok, 0x1f_01ff, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(ctx.memory.read::<u32>(granted), 0x1f_01ff); // FILE_ALL_ACCESS
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!crate::advapi32::AccessCheck(
        &mut ctx, 0x2100, tok, !0, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1798);
}

/// test_GetNamedSecurityInfoA: OWNER_SECURITY_INFORMATION with only a DACL pointer is
/// ERROR_INVALID_PARAMETER; so is a NULL name or no output pointer (Wine's checks).
#[test]
fn get_named_security_info_parameter_checks() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 12]>(0x2000, *b"C:\\WINDOWS\0\0");
    let f = GetNamedSecurityInfoA;
    assert_eq!(f(&mut ctx, 0x2000, 1, 1, 0, 0, 0x3000, 0, 0), 87);
    assert_eq!(f(&mut ctx, 0, 1, 4, 0, 0, 0x3000, 0, 0x3004), 87);
    assert_eq!(f(&mut ctx, 0x2000, 1, 4, 0, 0, 0, 0, 0), 87);
}

/// A registry key's descriptor: owner and group point into the descriptor, a NULL DACL, and the
/// descriptor is a valid self-relative one.
#[test]
fn get_named_security_info_descriptor() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_named_security_info_descriptor"),
        named_security_info_descriptor,
    );
}

fn named_security_info_descriptor() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx.memory.write::<[u8; 8]>(0x2000, *b"MACHINE\0");
    ctx.memory.write::<[u32; 4]>(0x3000, [0xdead_beef; 4]);
    let (owner, dacl, sd) = (0x3000, 0x3004, 0x3008);
    let info = 1 | 4; // OWNER | DACL
    assert_eq!(
        GetNamedSecurityInfoA(&mut ctx, 0x2000, 4, info, owner, 0, dacl, 0, sd),
        0
    );
    let sd = ctx.memory.read::<u32>(sd);
    assert_eq!(ctx.memory.read::<u32>(owner), sd + 20);
    assert_eq!(ctx.memory.read::<u32>(dacl), 0);
    assert!(crate::advapi32::IsValidSecurityDescriptor(&mut ctx, sd));
    assert_eq!(ctx.memory.read::<u16>(sd + 2), 0x8004);
    // S-1-5-32-544
    assert_eq!(ctx.memory.read::<[u8; 2]>(sd + 20), [1, 2]);
    assert_eq!(ctx.memory.read::<u32>(sd + 20 + 12), 544);
}

/// RegEnumKeyA is RegEnumKeyExA: a key with no subkeys is ERROR_NO_MORE_ITEMS at index 0
/// (Wine: dlls/advapi32/registry.c RegEnumKeyA; ERROR_NO_MORE_ITEMS past the last subkey, as
/// dlls/advapi32/tests/registry.c delete_key's RegEnumKeyA loop expects).
#[test]
fn reg_enum_key_a_empty_key() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 8]>(0x2000, [0xcc; 8]);
    assert_eq!(
        crate::advapi32::RegEnumKeyA(&mut ctx, 0x8000_0001, 0, 0x2000, 8),
        259
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(0x2000), [0xcc; 8]);
}
