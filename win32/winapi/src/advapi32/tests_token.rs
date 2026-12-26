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

/// test_AccessCheck: valid SD (owner+group) and impersonation token grant the specific access
/// asked for; unmapped generic bits fail with ERROR_GENERIC_NOT_MAPPED (1360).
#[test]
fn access_check_as_wine_tests() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u32; 4]>(0x2010, [0x1, 0x2, 0x4, 0x8]);
    let (granted, status) = (0x3000, 0x3004);
    // Build a valid absolute SD with owner and primary group (Wine server/token.c).
    let (sd, owner_sid) = (0x2100, 0x2140);
    assert!(crate::advapi32::InitializeSecurityDescriptor(
        &mut ctx, sd, 1
    ));
    crate::guest::write_bytes(
        &mut ctx.memory,
        owner_sid,
        &[1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0],
    );
    assert!(crate::advapi32::SetSecurityDescriptorOwner(
        &mut ctx, sd, owner_sid, false
    ));
    assert!(crate::advapi32::SetSecurityDescriptorGroup(
        &mut ctx, sd, owner_sid, false
    ));
    // Obtain an impersonation token via DuplicateToken(SecurityImpersonation = 2).
    let tok_out = 0x3010;
    assert!(crate::advapi32::DuplicateToken(
        &mut ctx,
        crate::advapi32::TOKEN_HANDLE,
        2,
        tok_out
    ));
    let tok = ctx.memory.read::<u32>(tok_out);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx, sd, tok, 0x1ff, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 1);
    assert_eq!(ctx.memory.read::<u32>(granted), 0x1ff);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx, sd, tok, 0x1f_01ff, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(ctx.memory.read::<u32>(granted), 0x1f_01ff); // FILE_ALL_ACCESS
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(!crate::advapi32::AccessCheck(
        &mut ctx, sd, tok, !0, 0x2010, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1360);
    assert!(crate::kernel32::CloseHandle(
        &mut ctx,
        crate::HANDLE::from_raw(tok)
    ));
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

/// test_GetNamedSecurityInfoA: with OWNER|GROUP|DACL and only a descriptor pointer, the
/// descriptor is self-relative with SE_DACL_PRESENT, revision 1, and has an owner and a group.
/// With DACL only, pDacl is not NULL. Wine's GetSecurityInfo writes each output pointer given,
/// NULL for a part not asked for (the descriptor holds only what SecurityInfo asks).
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
    let (owner, group, dacl, sacl, sd) = (0x3000, 0x3004, 0x3008, 0x300c, 0x3010);

    // OWNER | GROUP | DACL, only the descriptor.
    assert_eq!(
        GetNamedSecurityInfoA(&mut ctx, 0x2000, 4, 1 | 2 | 4, 0, 0, 0, 0, sd),
        0
    );
    let p = ctx.memory.read::<u32>(sd);
    assert!(crate::advapi32::IsValidSecurityDescriptor(&mut ctx, p));
    assert_eq!(ctx.memory.read::<u8>(p), 1); // SECURITY_DESCRIPTOR_REVISION1
    let control = ctx.memory.read::<u16>(p + 2);
    assert_eq!(control & 0x8004, 0x8004); // SE_SELF_RELATIVE | SE_DACL_PRESENT
    let [o, g, _sacl_off, d] = ctx.memory.read::<[u32; 4]>(p + 4);
    assert_ne!(o, 0, "owner should not be NULL");
    assert_ne!(g, 0, "group should not be NULL");
    assert_ne!(d, 0);

    // DACL only: pDacl != NULL (Wine's test, not todo_wine); the other outputs given are NULL.
    ctx.memory.write::<[u32; 5]>(owner, [0xdead_beef; 5]);
    let info = 4; // DACL_SECURITY_INFORMATION
    assert_eq!(
        GetNamedSecurityInfoA(&mut ctx, 0x2000, 4, info, owner, group, dacl, sacl, sd),
        0
    );
    let p = ctx.memory.read::<u32>(sd);
    let acl = ctx.memory.read::<u32>(dacl);
    assert_ne!(acl, 0, "DACL should not be NULL");
    assert_eq!(ctx.memory.read::<u32>(owner), 0);
    assert_eq!(ctx.memory.read::<u32>(group), 0);
    assert_eq!(ctx.memory.read::<u32>(sacl), 0);
    assert!(
        acl > p && acl < p + 0x100,
        "the DACL is inside the descriptor"
    );
    // ACL: AclRevision 2, AclSize, AceCount 1; one ACCESS_ALLOWED_ACE granting FILE_ALL_ACCESS
    // (0x1f01ff, what AccessCheck grants) to a well-formed SID.
    assert_eq!(ctx.memory.read::<u8>(acl), 2);
    assert_eq!(ctx.memory.read::<u16>(acl + 4), 1);
    let ace = acl + 8;
    assert_eq!(ctx.memory.read::<u8>(ace), 0); // ACCESS_ALLOWED_ACE_TYPE
    let ace_size = ctx.memory.read::<u16>(ace + 2) as u32;
    assert_eq!(ctx.memory.read::<u16>(acl + 2) as u32, 8 + ace_size);
    assert_eq!(ctx.memory.read::<u32>(ace + 4), 0x1f_01ff);
    let sid = ace + 8;
    assert_eq!(ctx.memory.read::<u8>(sid), 1); // SID_REVISION
    assert_eq!(8 + 8 + 4 * ctx.memory.read::<u8>(sid + 1) as u32, ace_size);

    // OWNER only through ppsidOwner: an owner, no DACL.
    ctx.memory.write::<[u32; 5]>(owner, [0xdead_beef; 5]);
    assert_eq!(
        GetNamedSecurityInfoA(&mut ctx, 0x2000, 4, 1, owner, 0, dacl, 0, sd),
        0
    );
    let p = ctx.memory.read::<u32>(sd);
    let o = ctx.memory.read::<u32>(owner);
    assert!(o > p && o < p + 0x100);
    assert_eq!(ctx.memory.read::<[u8; 2]>(o), [1, 2]); // S-1-5-32-544
    assert_eq!(ctx.memory.read::<u32>(o + 12), 544);
    assert_eq!(ctx.memory.read::<u32>(dacl), 0);

    // W14: bad output pointer fails with ERROR_NOACCESS without leaking the allocated SD block.
    assert_eq!(
        GetNamedSecurityInfoA(&mut ctx, 0x2000, 4, 1 | 2 | 4, owner, 0, 0, 0, 0x100),
        ERROR_NOACCESS
    );
}

/// security.c test_impersonation_level (not todo_wine): ImpersonateSelf(SecurityAnonymous)
/// succeeds, then OpenThreadToken is FALSE with ERROR_CANT_OPEN_ANONYMOUS; RevertToSelf. A later
/// ImpersonateSelf at another level replaces the anonymous one.
#[test]
fn impersonate_self_anonymous_cannot_open_token() {
    let mut ctx = crate::test_util::context();
    ctx.thread_id = 0x7a11; // its own thread: IMPERSONATING is keyed by thread id
    let current_thread = 0xffff_fffe;
    crate::kernel32::set_last_error(0xdead_beef);
    assert!(ImpersonateSelf(&mut ctx, 0)); // SecurityAnonymous
    assert!(!crate::advapi32::OpenThreadToken(
        &mut ctx,
        current_thread,
        0xe8,
        true,
        0x3000
    ));
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1347);
    assert!(ImpersonateSelf(&mut ctx, 2)); // SecurityImpersonation
    assert!(crate::advapi32::OpenThreadToken(
        &mut ctx,
        current_thread,
        8,
        true,
        0x3000
    ));
    assert!(RevertToSelf(&mut ctx));
}

/// A thread handle other than GetCurrentThread's pseudo handle is taken to be the calling
/// thread, and that assumption is logged as faked.
#[test]
fn open_thread_token_other_handle_is_logged() {
    let mut ctx = crate::test_util::context();
    let _ = crate::advapi32::OpenThreadToken(&mut ctx, 0x1234, 8, true, 0x3000);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, n)| *area == "advapi32"
                && what.contains("OpenThreadToken")
                && *n > 0)
    );
}

/// RegEnumKeyA on a genuinely empty key returns ERROR_NO_MORE_ITEMS at index 0 and leaves the
/// caller's buffer untouched.
#[test]
fn reg_enum_key_a_empty_key() {
    let mut ctx = crate::test_util::context();
    crate::guest::write_bytes(&mut ctx.memory, 0x1f00, b"Software\\EmptyEnumTest\0");
    let mut key_out = 0x1fc0;
    assert_eq!(
        crate::advapi32::RegCreateKeyA(&mut ctx, 0x8000_0001, 0x1f00, key_out),
        0
    );
    let h = ctx.memory.read::<u32>(key_out);
    key_out = h;
    ctx.memory.write::<[u8; 8]>(0x2000, [0xcc; 8]);
    assert_eq!(
        crate::advapi32::RegEnumKeyA(&mut ctx, key_out, 0, 0x2000, 8),
        259
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(0x2000), [0xcc; 8]);
    let _ = crate::advapi32::RegDeleteKeyA(&mut ctx, key_out, 0x1f16); // empty ""
    let _ = crate::advapi32::RegCloseKey(&mut ctx, key_out);
}
