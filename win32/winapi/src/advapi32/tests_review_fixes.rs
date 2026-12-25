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

    // Primary token can be duplicated to SecurityIdentification (1).
    assert!(DuplicateToken(&mut ctx, TOKEN_HANDLE, 1, tok_out));
    let dup = ctx.memory.read::<u32>(tok_out);
    assert_eq!(dup, THREAD_TOKEN_HANDLE);

    // L21: Elevating an impersonation token above its source level (1 -> 2) MUST fail with
    // ERROR_BAD_IMPERSONATION_LEVEL (1346), matching Wine server/token.c.
    crate::kernel32::set_last_error(0);
    assert!(!DuplicateToken(&mut ctx, dup, 2, tok_out));
    assert_eq!(crate::kernel32::last_error(), 1346);

    // Same or lower level (1 -> 1, 1 -> 0) succeeds.
    assert!(DuplicateToken(&mut ctx, dup, 1, tok_out));
    assert!(DuplicateToken(&mut ctx, dup, 0, tok_out));

    // Invalid level (> 3) fails with ERROR_BAD_IMPERSONATION_LEVEL (1346).
    crate::kernel32::set_last_error(0);
    assert!(!DuplicateToken(&mut ctx, TOKEN_HANDLE, 4, tok_out));
    assert_eq!(crate::kernel32::last_error(), 1346);
}
