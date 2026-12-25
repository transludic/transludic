// SPDX-License-Identifier: Apache-2.0
//! Unit tests for GetUserNameW, AccessCheck (1360, MAXIMUM_ALLOWED, 0, ACCESS_SYSTEM_SECURITY),
//! LookupPrivilegeValueA/W, AdjustTokenPrivileges, and OpenSCManagerA/W local computer names.

use super::*;

#[test]
fn get_user_name_w_checks() {
    let mut ctx = crate::test_util::context();
    let size_ptr = || crate::Ptr::<u32>::new(0x3000);
    // NULL pcbBuffer -> ERROR_INVALID_PARAMETER (87).
    assert!(!crate::advapi32::GetUserNameW(
        &mut ctx,
        crate::Ptr::new(0x2000),
        crate::Ptr::new(0)
    ));
    assert_eq!(crate::kernel32::last_error(), 87);

    // NULL lpBuffer or short buffer -> ERROR_INSUFFICIENT_BUFFER (122) + writes required size 5.
    for (buf, cap) in [(0u32, 64u32), (0x2000, 4)] {
        ctx.memory.write::<u32>(0x3000, cap);
        crate::kernel32::set_last_error(0);
        assert!(!crate::advapi32::GetUserNameW(
            &mut ctx,
            crate::Ptr::new(buf),
            size_ptr()
        ));
        assert_eq!(crate::kernel32::last_error(), 122);
        assert_eq!(ctx.memory.read::<u32>(0x3000), 5);
    }

    // Fitting buffer -> copies L"user\0" and writes 5.
    ctx.memory.write::<u32>(0x3000, 16);
    assert!(crate::advapi32::GetUserNameW(
        &mut ctx,
        crate::Ptr::new(0x2000),
        size_ptr()
    ));
    assert_eq!(ctx.memory.read::<u32>(0x3000), 5);
    assert_eq!(
        ctx.memory.read::<[u16; 5]>(0x2000),
        [b'u' as u16, b's' as u16, b'e' as u16, b'r' as u16, 0]
    );
}

#[test]
fn access_check_special_masks_and_privileges_and_scm() {
    let mut ctx = crate::test_util::context();
    let map = 0x2010;
    let granted = 0x3000;
    let status = 0x3004;
    let tok = crate::advapi32::TOKEN_HANDLE;
    ctx.memory
        .write::<[u32; 4]>(map, [0x1, 0x2, 0x4, 0x001f_0001]);

    // Build an absolute SD with a DACL (0x2100) and an SD with no DACL (0x2140).
    let sd_with_dacl = 0x2100;
    let sd_no_dacl = 0x2140;
    let acl = 0x2180;
    assert!(crate::advapi32::InitializeSecurityDescriptor(
        &mut ctx,
        sd_with_dacl,
        1
    ));
    assert!(crate::advapi32::InitializeAcl(&mut ctx, acl, 64, 2));
    assert!(crate::advapi32::SetSecurityDescriptorDacl(
        &mut ctx,
        sd_with_dacl,
        true,
        acl,
        false
    ));
    assert!(crate::advapi32::InitializeSecurityDescriptor(
        &mut ctx, sd_no_dacl, 1
    ));

    // Generic bits -> ERROR_GENERIC_NOT_MAPPED (1360).
    assert!(!crate::advapi32::AccessCheck(
        &mut ctx,
        sd_with_dacl,
        tok,
        0x8000_0000,
        map,
        0x2200,
        0x2300,
        granted,
        status
    ));
    assert_eq!(crate::kernel32::last_error(), 1360);

    // Null-page pSecurityDescriptor (< 0x1000) -> FALSE + ERROR_NOACCESS (998).
    crate::kernel32::set_last_error(0);
    assert!(!crate::advapi32::AccessCheck(
        &mut ctx, 0x100, tok, 1, map, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(crate::kernel32::last_error(), 998);

    // MAXIMUM_ALLOWED (even combined with other bits) -> GenericAll only from GenericMapping.
    assert!(crate::advapi32::AccessCheck(
        &mut ctx,
        sd_with_dacl,
        tok,
        0x0200_0008,
        map,
        0x2200,
        0x2300,
        granted,
        status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 1);
    assert_eq!(ctx.memory.read::<u32>(granted), 0x001f_0001);

    // With DACL: DesiredAccess == 0 -> status 0, granted 0, ERROR_ACCESS_DENIED (5).
    crate::kernel32::set_last_error(0);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx,
        sd_with_dacl,
        tok,
        0,
        map,
        0x2200,
        0x2300,
        granted,
        status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 0);
    assert_eq!(ctx.memory.read::<u32>(granted), 0);
    assert_eq!(crate::kernel32::last_error(), 5);

    // With DACL: ACCESS_SYSTEM_SECURITY -> status 0, granted 0, ERROR_PRIVILEGE_NOT_HELD (1314).
    crate::kernel32::set_last_error(0);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx,
        sd_with_dacl,
        tok,
        0x0100_0000,
        map,
        0x2200,
        0x2300,
        granted,
        status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 0);
    assert_eq!(ctx.memory.read::<u32>(granted), 0);
    assert_eq!(crate::kernel32::last_error(), 1314);

    // Without DACL (Wine server/token.c): both DesiredAccess == 0 and ACCESS_SYSTEM_SECURITY are granted.
    assert!(crate::advapi32::AccessCheck(
        &mut ctx, sd_no_dacl, tok, 0, map, 0x2200, 0x2300, granted, status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 1);
    assert_eq!(ctx.memory.read::<u32>(granted), 0);
    assert!(crate::advapi32::AccessCheck(
        &mut ctx,
        sd_no_dacl,
        tok,
        0x0100_0000,
        map,
        0x2200,
        0x2300,
        granted,
        status
    ));
    assert_eq!(ctx.memory.read::<u32>(status), 1);
    assert_eq!(ctx.memory.read::<u32>(granted), 0x0100_0000);

    // LookupPrivilegeValueA / W + AdjustTokenPrivileges.
    crate::guest::write_bytes(&mut ctx.memory, 0x2400, b"SeDebugPrivilege\0");
    assert!(LookupPrivilegeValueA(&mut ctx, 0, 0x2400, 0x2500));
    assert_eq!(ctx.memory.read::<u32>(0x2500), 20);
    assert_eq!(ctx.memory.read::<u32>(0x2504), 0);

    let wpriv: Vec<u8> = "SeShutdownPrivilege\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, 0x2440, &wpriv);
    assert!(LookupPrivilegeValueW(&mut ctx, 0, 0x2440, 0x2500));
    assert_eq!(ctx.memory.read::<u32>(0x2500), 19);

    crate::guest::write_bytes(&mut ctx.memory, 0x2480, b"SeUnknownPrivilege\0");
    assert!(!LookupPrivilegeValueA(&mut ctx, 0, 0x2480, 0x2500));
    assert_eq!(crate::kernel32::last_error(), 1313);

    assert!(AdjustTokenPrivileges(
        &mut ctx, tok, false, 0x2500, 16, 0x2600, 0x2620
    ));
    assert_eq!(ctx.memory.read::<u32>(0x2600), 0);
    assert_eq!(ctx.memory.read::<u32>(0x2620), 4);
    assert!(!AdjustTokenPrivileges(&mut ctx, 0, false, 0x2500, 0, 0, 0));
    assert_eq!(crate::kernel32::last_error(), 6);

    // OpenSCManagerA/W accepts local computer name "THESEUS" and "\\\\THESEUS".
    for name in [b"THESEUS\0".as_slice(), b"\\\\THESEUS\0".as_slice()] {
        crate::guest::write_bytes(&mut ctx.memory, 0x2700, name);
        let h = crate::advapi32::OpenSCManagerA(&mut ctx, 0x2700, 0, 1);
        assert_ne!(h, 0);
        assert!(crate::advapi32::CloseServiceHandle(&mut ctx, h));
    }
    let wlocal: Vec<u8> = "\\\\THESEUS\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, 0x2720, &wlocal);
    let h = crate::advapi32::OpenSCManagerW(&mut ctx, 0x2720, 0, 1);
    assert_ne!(h, 0);
    assert!(crate::advapi32::CloseServiceHandle(&mut ctx, h));
}
