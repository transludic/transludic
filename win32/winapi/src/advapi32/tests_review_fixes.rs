// SPDX-License-Identifier: Apache-2.0
//! Unit tests for Round 1 advapi32 review fixes (L8, L9, L15, L21, L24, L27/L28, L31-L34).
//! Expected values come from Wine 12.0-rc1 (`dlls/kernelbase/registry.c`, `dlls/advapi32/tests/registry.c`,
//! `server/token.c`).

use super::*;

fn put_a(ctx: &mut Context, addr: u32, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

#[test]
fn query_info_class_zero_len_and_max_value_len_utf16() {
    let mut ctx = crate::test_util::context();
    let h_out = 0x2000;
    let s1 = 0x2100;
    let s2 = 0x2180;
    put_a(&mut ctx, s1, "Software\\ReviewFixQueryInfo");
    put_a(&mut ctx, s2, "ClassABC");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, 0x8000_0001, s1, 0, s2, 0, 0, 0, h_out, 0),
        0
    );
    let h = ctx.memory.read::<u32>(h_out);

    // Store ANSI "data\0" (5 bytes ANSI -> 10 bytes stored UTF-16).
    put_a(&mut ctx, s1, "Val");
    put_a(&mut ctx, s2, "data");
    assert_eq!(RegSetValueExA(&mut ctx, h, s1, 0, 1, s2, 5), 0);

    // L9: lpClass != NULL with *lpcchClass == 0 succeeds without touching lpClass.
    // L15: RegQueryInfoKeyA returns stored UTF-16 byte length (10 for "data\0", Wine registry.c:1996).
    let cls_buf = 0x2200;
    let cls_len = 0x2300;
    let max_val_len = 0x2304;
    crate::guest::write_bytes(&mut ctx.memory, cls_buf, b"ZZZZZZZZ");
    ctx.memory.write::<u32>(cls_len, 0);
    ctx.memory.write::<u32>(max_val_len, 0);
    assert_eq!(
        RegQueryInfoKeyA(
            &mut ctx,
            h,
            crate::Ptr::new(cls_buf),
            crate::Ptr::new(cls_len),
            0,
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(max_val_len),
            crate::Ptr::new(0),
            0,
        ),
        0
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(cls_buf), *b"ZZZZZZZZ");
    assert_eq!(ctx.memory.read::<u32>(cls_len), 8);
    assert_eq!(ctx.memory.read::<u32>(max_val_len), 10);

    // Same L9 check for RegQueryInfoKeyW.
    ctx.memory.write::<u32>(cls_len, 0);
    assert_eq!(
        RegQueryInfoKeyW(
            &mut ctx,
            h,
            crate::Ptr::new(cls_buf),
            crate::Ptr::new(cls_len),
            0,
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(max_val_len),
            crate::Ptr::new(0),
            0,
        ),
        0
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(cls_buf), *b"ZZZZZZZZ");
    assert_eq!(ctx.memory.read::<u32>(cls_len), 8);
    assert_eq!(ctx.memory.read::<u32>(max_val_len), 10);

    assert_eq!(RegDeleteValueA(&mut ctx, h, s1), 0);
    assert_eq!(RegCloseKey(&mut ctx, h), 0);
    put_a(&mut ctx, s1, "Software\\ReviewFixQueryInfo");
    assert_eq!(RegDeleteKeyA(&mut ctx, 0x8000_0001, s1), 0);
}

#[test]
fn enum_value_enum_key_get_value_and_volatile_ancestor() {
    let mut ctx = crate::test_util::context();
    let h_out = 0x2000;
    let s1 = 0x2100;
    let s2 = 0x2180;
    put_a(&mut ctx, s1, "Software\\ReviewFixEnum");
    assert_eq!(
        RegCreateKeyExA(
            &mut ctx,
            0x8000_0001,
            s1,
            0,
            0,
            REG_OPTION_VOLATILE,
            0,
            0,
            h_out,
            0
        ),
        0
    );
    let h = ctx.memory.read::<u32>(h_out);

    // L34: creating a non-volatile key under a volatile ancestor via a path from a higher root
    // must fail with ERROR_CHILD_MUST_BE_VOLATILE (1021).
    let h_bad = 0x2004;
    put_a(&mut ctx, s1, "Software\\ReviewFixEnum\\DeepNonVol");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, 0x8000_0001, s1, 0, 0, 0, 0, 0, h_bad, 0),
        ERROR_CHILD_MUST_BE_VOLATILE
    );

    // Create a volatile child with a class to test L32 (RegEnumKeyEx).
    put_a(&mut ctx, s1, "ChildKey");
    put_a(&mut ctx, s2, "LongClass");
    let h_child_out = 0x2008;
    assert_eq!(
        RegCreateKeyExA(
            &mut ctx,
            h,
            s1,
            0,
            s2,
            REG_OPTION_VOLATILE,
            0,
            0,
            h_child_out,
            0
        ),
        0
    );
    let h_child = ctx.memory.read::<u32>(h_child_out);

    // L32: RegEnumKeyExA ignores lpClass when lpcchClass == NULL.
    let name_buf = 0x2200;
    let name_len = 0x2300;
    let cls_buf = 0x2240;
    let cls_len = 0x2304;
    ctx.memory.write::<u32>(name_len, 32);
    assert_eq!(
        RegEnumKeyExA(&mut ctx, h, 0, name_buf, name_len, 0, cls_buf, 0, 0),
        0
    );
    assert_eq!(ctx.memory.read_str(name_buf), "ChildKey");

    // L32: RegEnumKeyExA checks class buffer size BEFORE writing lpName / *lpcchName.
    crate::guest::write_bytes(&mut ctx.memory, name_buf, b"SENTINEL");
    ctx.memory.write::<u32>(name_len, 32);
    ctx.memory.write::<u32>(cls_len, 2); // too small for "LongClass"
    assert_eq!(
        RegEnumKeyExA(&mut ctx, h, 0, name_buf, name_len, 0, cls_buf, cls_len, 0),
        ERROR_MORE_DATA
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(name_buf), *b"SENTINEL");
    assert_eq!(ctx.memory.read::<u32>(name_len), 32);

    // L31: RegEnumValueA leaves *lpcchValueName untouched when name buffer is too small, and
    // leaves lpValueName untouched when only data buffer is too small (Wine registry.c:543).
    put_a(&mut ctx, s1, "TestName");
    put_a(&mut ctx, s2, "SomeDataValue");
    assert_eq!(RegSetValueExA(&mut ctx, h, s1, 0, 1, s2, 14), 0);

    let ty_ptr = 0x2308;
    let data_buf = 0x2400;
    let data_len = 0x230c;
    crate::guest::write_bytes(&mut ctx.memory, name_buf, b"XXXXXXXX");
    ctx.memory.write::<u32>(name_len, 3); // too small for "TestName"
    ctx.memory.write::<u32>(data_len, 64);
    assert_eq!(
        RegEnumValueA(
            &mut ctx, h, 0, name_buf, name_len, 0, ty_ptr, data_buf, data_len
        ),
        ERROR_MORE_DATA
    );
    assert_eq!(ctx.memory.read::<u32>(name_len), 3);

    crate::guest::write_bytes(&mut ctx.memory, name_buf, b"YYYYYYYY");
    ctx.memory.write::<u32>(name_len, 32);
    ctx.memory.write::<u32>(data_len, 4); // too small for data, name fits
    assert_eq!(
        RegEnumValueA(
            &mut ctx, h, 0, name_buf, name_len, 0, ty_ptr, data_buf, data_len
        ),
        ERROR_MORE_DATA
    );
    assert_eq!(ctx.memory.read::<[u8; 8]>(name_buf), *b"YYYYYYYY");
    assert_eq!(ctx.memory.read::<u32>(name_len), 32);
    assert_eq!(ctx.memory.read::<u32>(data_len), 14);

    // L33: RegGetValueA with flags == 0 (no type bits) -> ERROR_UNSUPPORTED_TYPE (1630),
    // and writes both *pdwType and *pcbData (Wine registry.c:838).
    ctx.memory.write::<u32>(ty_ptr, 0xdead_beef);
    ctx.memory.write::<u32>(data_len, 64);
    crate::guest::write_bytes(&mut ctx.memory, data_buf, b"AAAA");
    assert_eq!(
        RegGetValueA(&mut ctx, h, 0, s1, 0, ty_ptr, data_buf, data_len),
        ERROR_UNSUPPORTED_TYPE
    );
    assert_eq!(ctx.memory.read::<u32>(ty_ptr), 1);
    assert_eq!(ctx.memory.read::<u32>(data_len), 14);

    // L33: RRF_ZEROONFAILURE does NOT clear buffer when subkey does not open.
    put_a(&mut ctx, s2, "NoSuchSubkey");
    crate::guest::write_bytes(&mut ctx.memory, data_buf, b"KEEP");
    ctx.memory.write::<u32>(data_len, 4);
    assert_eq!(
        RegGetValueA(
            &mut ctx,
            h,
            s2,
            s1,
            0x2000_ffff, // RRF_ZEROONFAILURE | RRF_RT_ANY
            ty_ptr,
            data_buf,
            data_len
        ),
        ERROR_FILE_NOT_FOUND
    );
    assert_eq!(ctx.memory.read::<[u8; 4]>(data_buf), *b"KEEP");

    // L27/L28: bad output pointer fails with ERROR_NOACCESS (998), not silent success.
    assert_eq!(RegEnumKeyA(&mut ctx, h, 0, 0xffff_fff0, 32), 998);

    // Cleanup.
    assert_eq!(RegDeleteValueA(&mut ctx, h, s1), 0);
    assert_eq!(RegCloseKey(&mut ctx, h_child), 0);
    put_a(&mut ctx, s1, "ChildKey");
    assert_eq!(RegDeleteKeyA(&mut ctx, h, s1), 0);
    assert_eq!(RegCloseKey(&mut ctx, h), 0);
    put_a(&mut ctx, s1, "Software\\ReviewFixEnum");
    assert_eq!(RegDeleteKeyA(&mut ctx, 0x8000_0001, s1), 0);
}

#[test]
fn duplicate_token_impersonation_level_check() {
    let mut ctx = crate::test_util::context();
    ctx.thread_id = 0x7c42;
    let tok_out = 0x2000;
    let info_buf = 0x2010;
    let ret_len = 0x2020;

    // Primary token can be duplicated to SecurityIdentification (1); gets its own handle.
    assert!(DuplicateToken(&mut ctx, TOKEN_HANDLE, 1, tok_out));
    let dup = ctx.memory.read::<u32>(tok_out);
    assert_ne!(dup, 0);
    assert_ne!(dup, TOKEN_HANDLE);

    // L21: Elevating an impersonation token above its source level (1 -> 2) MUST fail with
    // ERROR_BAD_IMPERSONATION_LEVEL (1346), matching Wine server/token.c.
    crate::kernel32::set_last_error(0);
    assert!(!DuplicateToken(&mut ctx, dup, 2, tok_out));
    assert_eq!(crate::kernel32::last_error(), 1346);

    // Same or lower level (1 -> 1, 1 -> 0) succeeds and yields distinct handles.
    assert!(DuplicateToken(&mut ctx, dup, 1, tok_out));
    let dup1 = ctx.memory.read::<u32>(tok_out);
    assert_ne!(dup1, dup);
    assert!(DuplicateToken(&mut ctx, dup, 0, tok_out));
    let dup0 = ctx.memory.read::<u32>(tok_out);
    assert_ne!(dup0, dup1);

    // Invalid level (> 3) fails with ERROR_BAD_IMPERSONATION_LEVEL (1346).
    crate::kernel32::set_last_error(0);
    assert!(!DuplicateToken(&mut ctx, TOKEN_HANDLE, 4, tok_out));
    assert_eq!(crate::kernel32::last_error(), 1346);

    // W2: ImpersonateSelf(2) -> OpenThreadToken(h) -> DuplicateToken(h, 1) -> DuplicateToken(h, 2)
    // MUST succeed because each token has its own handle and level, not shared per thread!
    assert!(token::ImpersonateSelf(&mut ctx, 2));
    assert!(OpenThreadToken(&mut ctx, 0xffff_fffe, 8, true, tok_out));
    let h = ctx.memory.read::<u32>(tok_out);
    assert!(DuplicateToken(&mut ctx, h, 1, tok_out));
    let h_low = ctx.memory.read::<u32>(tok_out);
    assert_ne!(h_low, h);
    assert!(
        DuplicateToken(&mut ctx, h, 2, tok_out),
        "duplicating h at level 2 after duplicating h at level 1 must succeed"
    );
    let h_same = ctx.memory.read::<u32>(tok_out);
    assert_ne!(h_same, h_low);

    // W2: bad output pointer fails with ERROR_NOACCESS without mutating h's level.
    crate::kernel32::set_last_error(0);
    assert!(!DuplicateToken(&mut ctx, h, 1, 0x100));
    assert_eq!(crate::kernel32::last_error(), 998);
    assert!(token::GetTokenInformation(
        &mut ctx, h, 9, info_buf, 4, ret_len
    ));
    assert_eq!(ctx.memory.read::<u32>(info_buf), 2);

    // W2: cross-thread level preservation: a level-3 token created on thread A keeps level 3 on thread B.
    assert!(DuplicateToken(&mut ctx, TOKEN_HANDLE, 3, tok_out));
    let h_deleg = ctx.memory.read::<u32>(tok_out);
    ctx.thread_id = 0x7c99;
    assert!(token::GetTokenInformation(
        &mut ctx, h_deleg, 9, info_buf, 4, ret_len
    ));
    assert_eq!(ctx.memory.read::<u32>(info_buf), 3);
    assert!(DuplicateToken(&mut ctx, h_deleg, 3, tok_out));
    let h_deleg2 = ctx.memory.read::<u32>(tok_out);

    // Clean up handles and verify closed handle is rejected.
    for handle in [dup, dup1, dup0, h, h_low, h_same, h_deleg, h_deleg2] {
        assert!(crate::kernel32::CloseHandle(
            &mut ctx,
            crate::HANDLE::from_raw(handle)
        ));
    }
    assert!(!token::GetTokenInformation(
        &mut ctx, h, 8, info_buf, 4, ret_len
    ));
    assert_eq!(crate::kernel32::last_error(), 6);

    ctx.thread_id = 0x7c42;
    assert!(token::RevertToSelf(&mut ctx));
}

#[test]
fn create_well_known_sid_validates_domain_first() {
    let mut ctx = crate::test_util::context();
    let bad_sid = 0x2000;
    let out_sid = 0x2100;
    let cb_sid = 0x2200;
    // Invalid SID revision (0 instead of 1).
    crate::guest::write_bytes(&mut ctx.memory, bad_sid, &[0u8; 16]);

    // W14: Wine CreateWellKnownSid checks `domain && !IsValidSid(domain)` up front for EVERY type
    // (including non-domain types like WinWorldSid = 1) and returns ERROR_INVALID_PARAMETER (87).
    for sid_ty in [1u32, 26, 38] {
        ctx.memory.write::<u32>(cb_sid, 64);
        crate::kernel32::set_last_error(0);
        assert!(!sid::CreateWellKnownSid(
            &mut ctx, sid_ty, bad_sid, out_sid, cb_sid
        ));
        assert_eq!(
            crate::kernel32::last_error(),
            87,
            "bad domain SID must return ERROR_INVALID_PARAMETER for type {sid_ty}"
        );
    }
}

#[test]
fn registry_w9_w10_l33_and_checked_sd_helpers() {
    let mut ctx = crate::test_util::context();
    let h_out = 0x2000;
    let s1 = 0x2100;
    let s2 = 0x2180;
    let data_buf = 0x2300;
    let data_len = 0x2400;
    let name_buf = 0x2500;
    let name_len = 0x2600;
    let ty_ptr = 0x2604;

    put_a(&mut ctx, s1, "Software\\ReviewFixW10");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, 0x8000_0001, s1, 0, 0, 0, 0, 0, h_out, 0),
        0
    );
    let h = ctx.memory.read::<u32>(h_out);

    // W9: RegSetValueW with unreadable data pointer fails with ERROR_NOACCESS and preserves value.
    put_a(&mut ctx, s2, "keep");
    assert_eq!(RegSetValueA(&mut ctx, h, 0, 1, s2, 5), 0);
    assert_eq!(RegSetValueW(&mut ctx, h, 0, 1, 0x100, 4), 998);
    ctx.memory.write::<u32>(data_len, 32);
    assert_eq!(RegQueryValueA(&mut ctx, h, 0, data_buf, data_len), 0);
    assert_eq!(ctx.memory.read_str(data_buf), "keep");

    // W10: RegEnumValueA/W append an uncounted NUL to unterminated text when buffer has room.
    put_a(&mut ctx, s1, "Unterm");
    crate::guest::write_bytes(&mut ctx.memory, s2, b"abc");
    assert_eq!(RegSetValueExA(&mut ctx, h, s1, 0, 1, s2, 3), 0);
    crate::guest::write_bytes(&mut ctx.memory, data_buf, b"ZZZZZZ");
    ctx.memory.write::<u32>(name_len, 32);
    ctx.memory.write::<u32>(data_len, 6);
    assert_eq!(
        RegEnumValueA(
            &mut ctx, h, 1, name_buf, name_len, 0, ty_ptr, data_buf, data_len
        ),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(data_len), 3);
    assert_eq!(ctx.memory.read::<[u8; 4]>(data_buf), *b"abc\0");

    crate::guest::write_bytes(&mut ctx.memory, data_buf, &[0xee; 12]);
    ctx.memory.write::<u32>(name_len, 32);
    ctx.memory.write::<u32>(data_len, 12);
    assert_eq!(
        RegEnumValueW(
            &mut ctx, h, 1, name_buf, name_len, 0, ty_ptr, data_buf, data_len
        ),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(data_len), 6);
    assert_eq!(
        ctx.memory.read::<[u16; 4]>(data_buf),
        [b'a' as u16, b'b' as u16, b'c' as u16, 0]
    );

    // L33 remainder: RRF_RT_ANY rejects unknown registry types such as REG_LINK (6) with 1630.
    put_a(&mut ctx, s1, "LinkVal");
    crate::guest::write_bytes(&mut ctx.memory, s2, &[1, 2, 3, 4]);
    assert_eq!(
        RegSetValueExA(&mut ctx, h, s1, 0, 6 /* REG_LINK */, s2, 4),
        0
    );
    ctx.memory.write::<u32>(data_len, 32);
    assert_eq!(
        RegGetValueA(
            &mut ctx,
            h,
            0,
            s1,
            0x0000_ffff, // RRF_RT_ANY
            ty_ptr,
            data_buf,
            data_len
        ),
        ERROR_UNSUPPORTED_TYPE
    );

    // W10: RegQueryValueExA rejects null-page lpcbData/lpType with ERROR_NOACCESS (998).
    assert_eq!(RegQueryValueExA(&mut ctx, h, s1, 0, 0x100, 0, 0), 998);
    assert_eq!(
        RegQueryValueExA(&mut ctx, h, s1, 0, 0, data_buf, 0x100),
        998
    );

    // W10: RegQueryValue and RegGetValue with a subkey on a deleted or closed key return
    // ERROR_KEY_DELETED (1018) / ERROR_INVALID_HANDLE (6) instead of ERROR_FILE_NOT_FOUND (2).
    put_a(&mut ctx, s1, "Software\\ReviewFixW10");
    assert_eq!(RegDeleteKeyA(&mut ctx, 0x8000_0001, s1), 0);
    put_a(&mut ctx, s2, "Sub");
    ctx.memory.write::<u32>(data_len, 32);
    assert_eq!(
        RegQueryValueA(&mut ctx, h, s2, data_buf, data_len),
        1018 /* ERROR_KEY_DELETED */
    );
    assert_eq!(
        RegGetValueA(&mut ctx, h, s2, 0, 0x0000_ffff, 0, data_buf, data_len),
        1018 /* ERROR_KEY_DELETED */
    );
    assert_eq!(RegCloseKey(&mut ctx, h), 0);
    assert_eq!(
        RegQueryValueA(&mut ctx, h, s2, data_buf, data_len),
        ERROR_INVALID_HANDLE
    );
    assert_eq!(
        RegGetValueA(&mut ctx, h, s2, 0, 0x0000_ffff, 0, data_buf, data_len),
        ERROR_INVALID_HANDLE
    );

    // L27: SID/ACL/SD helpers fail cleanly on null-page pointers instead of raw memory access.
    assert!(!InitializeSecurityDescriptor(&mut ctx, 0x100, 1));
    assert_eq!(crate::kernel32::last_error(), 998);
    assert!(!InitializeAcl(&mut ctx, 0x100, 64, 2));
    assert_eq!(crate::kernel32::last_error(), 998);
    assert!(!IsValidSecurityDescriptor(&mut ctx, 0x100));
    assert_eq!(GetLengthSid(&mut ctx, 0x100), 0);
}
