// SPDX-License-Identifier: Apache-2.0
//! Unit tests for advapi32 registry fixes (HKCC, seeded base keys, aliased lpType/lpcbData,
//! RegDeleteKey/RegCloseKey/ERROR_KEY_DELETED, volatile keys, leading backslash, and
//! RegEnumKey/RegEnumValue/RegQueryInfoKey/RegSetValue/RegQueryValue/RegGetValue).

use super::*;

fn put_a(ctx: &mut Context, addr: u32, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

#[test]
fn seeded_keys_hkcc_and_handle_rules() {
    let mut ctx = crate::test_util::context();
    let out = 0x2000;
    let s = 0x2100;

    // Seeded base keys + HKCC (0x8000_0005).
    for (root, sub) in [
        (0x8000_0002, "Software"),
        (0x8000_0001, "Software"),
        (0x8000_0000, "CLSID"),
        (0x8000_0003, ".DEFAULT"),
        (0x8000_0005, "Software"),
    ] {
        put_a(&mut ctx, s, sub);
        assert_eq!(
            RegOpenKeyExA(&mut ctx, root, s, 0, 0x20019, out),
            0,
            "{root:#x}\\{sub}"
        );
        let h = ctx.memory.read::<u32>(out);
        assert_eq!(
            h & 3,
            0,
            "handle {h:#x} must be 4-byte aligned (no IS_HKCR bit)"
        );
        assert_eq!(RegCloseKey(&mut ctx, h), 0);
    }

    // RegCloseKey(NULL) -> ERROR_INVALID_HANDLE (6).
    assert_eq!(RegCloseKey(&mut ctx, 0), 6);

    // RegOpenKeyExA(NULL, ...) preserves *phkResult and returns 6.
    ctx.memory.write::<u32>(out, 0xdead_beef);
    put_a(&mut ctx, s, "Software");
    assert_eq!(RegOpenKeyExA(&mut ctx, 0, s, 0, 0x20019, out), 6);
    assert_eq!(ctx.memory.read::<u32>(out), 0xdead_beef);

    // Wine: RegOpenKeyExA(HKLM, "\\", ...) fails with ERROR_BAD_PATHNAME (161), while
    // RegOpenKeyExA(HKCR, "\\", ...) strips one leading backslash and returns a NEW handle != HKCR.
    put_a(&mut ctx, s, "\\");
    assert_eq!(
        RegOpenKeyExA(&mut ctx, 0x8000_0002, s, 0, 0x20019, out),
        ERROR_BAD_PATHNAME
    );
    assert_eq!(RegOpenKeyExA(&mut ctx, 0x8000_0000, s, 0, 0x20019, out), 0);
    let hkcr_dup = ctx.memory.read::<u32>(out);
    assert_ne!(hkcr_dup, 0x8000_0000);
    assert_ne!(hkcr_dup, 0);
    assert_eq!(RegCloseKey(&mut ctx, hkcr_dup), 0);
    put_a(&mut ctx, s, "\\CLSID");
    assert_eq!(RegOpenKeyExA(&mut ctx, 0x8000_0000, s, 0, 0x20019, out), 0);
    let hkcr_clsid = ctx.memory.read::<u32>(out);
    assert_eq!(RegCloseKey(&mut ctx, hkcr_clsid), 0);
    put_a(&mut ctx, s, "\\\\CLSID");
    assert_eq!(
        RegOpenKeyExA(&mut ctx, 0x8000_0000, s, 0, 0x20019, out),
        ERROR_BAD_PATHNAME
    );

    // RegCreateKeyA/W with NULL phkResult -> 87; leading backslash -> 161.
    put_a(&mut ctx, s, "Software\\NullOut");
    assert_eq!(RegCreateKeyA(&mut ctx, 0x8000_0001, s, 0), 87);
    put_w(&mut ctx, s, "Software\\NullOut");
    assert_eq!(RegCreateKeyW(&mut ctx, 0x8000_0001, s, 0), 87);
    put_a(&mut ctx, s, "\\LeadingSlash");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, 0x8000_0001, s, 0, 0, 0, 0, 0, out, 0),
        161
    );
}

#[test]
fn aliased_query_volatile_delete_and_enum() {
    let mut ctx = crate::test_util::context();
    let h_out = 0x2000;
    let h2_out = 0x2004;
    let s1 = 0x2100;
    let s2 = 0x2180;
    let buf = 0x2200;
    let len_ptr = 0x2300;
    let ty_ptr = 0x2304;

    // Create parent with class, then volatile child + subkey rules.
    put_a(&mut ctx, s1, "Software\\RegUnitTest5a");
    put_a(&mut ctx, s2, "MyClass");
    assert_eq!(
        RegCreateKeyExA(
            &mut ctx,
            0x8000_0001,
            s1,
            0,
            s2,
            REG_OPTION_VOLATILE,
            0,
            0,
            h_out,
            0
        ),
        0
    );
    let h = ctx.memory.read::<u32>(h_out);

    // Non-volatile child under volatile parent -> ERROR_CHILD_MUST_BE_VOLATILE (1021).
    put_a(&mut ctx, s1, "Child");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, h, s1, 0, 0, 0, 0, 0, h2_out, 0),
        ERROR_CHILD_MUST_BE_VOLATILE
    );
    // Volatile child succeeds; re-opening as non-volatile succeeds because it exists.
    assert_eq!(
        RegCreateKeyExA(&mut ctx, h, s1, 0, 0, REG_OPTION_VOLATILE, 0, 0, h2_out, 0),
        0
    );
    let h_child = ctx.memory.read::<u32>(h2_out);
    assert_eq!(RegCloseKey(&mut ctx, h_child), 0);
    assert_eq!(
        RegCreateKeyExA(&mut ctx, h, s1, 0, 0, 0, 0, 0, h2_out, 0),
        0
    );
    let h_child = ctx.memory.read::<u32>(h2_out);

    // Set value + aliased lpType == lpcbData in RegQueryValueExA.
    put_a(&mut ctx, s1, "Val1");
    put_a(&mut ctx, s2, "hello");
    assert_eq!(RegSetValueExA(&mut ctx, h, s1, 0, 1, s2, 6), 0);
    ctx.memory.write::<u32>(len_ptr, 64);
    assert_eq!(
        RegQueryValueExA(&mut ctx, h, s1, 0, len_ptr, buf, len_ptr),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 6);
    assert_eq!(ctx.memory.read_str(buf), "hello");

    // RegSetValueA + RegQueryValueA + RegGetValueA.
    put_a(&mut ctx, s2, "default_val");
    assert_eq!(RegSetValueA(&mut ctx, h_child, 0, 1, s2, 11), 0);
    ctx.memory.write::<u32>(len_ptr, 64);
    assert_eq!(
        RegQueryValueA(&mut ctx, h, s1, buf, len_ptr),
        ERROR_FILE_NOT_FOUND
    ); // "Val1" is not a subkey
    put_a(&mut ctx, s1, "Child");
    ctx.memory.write::<u32>(len_ptr, 64);
    assert_eq!(RegQueryValueA(&mut ctx, h, s1, buf, len_ptr), 0);
    assert_eq!(ctx.memory.read_str(buf), "default_val");

    ctx.memory.write::<u32>(len_ptr, 64);
    assert_eq!(
        RegGetValueA(&mut ctx, h, s1, 0, 0xffff, ty_ptr, buf, len_ptr),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(ty_ptr), 1);
    assert_eq!(ctx.memory.read_str(buf), "default_val");

    // Blocker #8: aliased pdwType == pcbData in RegGetValueA reads room before writing type.
    ctx.memory.write::<u32>(len_ptr, 64);
    assert_eq!(
        RegGetValueA(&mut ctx, h, s1, 0, 0xffff, len_ptr, buf, len_ptr),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 12);
    assert_eq!(ctx.memory.read_str(buf), "default_val");

    // Blocker #8: RegGetValueA guarantees NUL termination for non-NUL-terminated REG_SZ,
    // rejects RRF_RT_REG_EXPAND_SZ without RRF_NOEXPAND, and honours RRF_ZEROONFAILURE.
    put_a(&mut ctx, s2, "RawSz");
    crate::guest::write_bytes(&mut ctx.memory, buf, b"abc"); // no NUL, followed by non-zero
    ctx.memory.write::<u8>(buf + 3, b'Z');
    assert_eq!(RegSetValueExA(&mut ctx, h, s2, 0, 1, buf, 3), 0);
    ctx.memory.write::<u32>(len_ptr, 16);
    assert_eq!(
        RegGetValueA(&mut ctx, h, 0, s2, 0xffff, ty_ptr, 0x2600, len_ptr),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 4);
    assert_eq!(ctx.memory.read::<[u8; 4]>(0x2600), *b"abc\0");

    // Wine: RRF_RT_REG_EXPAND_SZ (0x4) without RRF_NOEXPAND -> ERROR_INVALID_PARAMETER, and
    // pvData is NOT zeroed even with RRF_ZEROONFAILURE because parameter validation fails first.
    crate::guest::write_bytes(&mut ctx.memory, 0x2600, b"XXXX");
    ctx.memory.write::<u32>(len_ptr, 4);
    assert_eq!(
        RegGetValueA(&mut ctx, h, 0, s2, 0x2000_0004, ty_ptr, 0x2600, len_ptr),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(ctx.memory.read::<[u8; 4]>(0x2600), *b"XXXX");
    assert_eq!(RegDeleteValueA(&mut ctx, h, s2), 0);

    // Blocker #8: repeated backslashes normalize consistently across create/open/enum/delete.
    let h_dbl = 0x2010;
    put_a(&mut ctx, s2, "SubA\\\\SubB");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, h, s2, 0, 0, REG_OPTION_VOLATILE, 0, 0, h_dbl, 0),
        0
    );
    let hd = ctx.memory.read::<u32>(h_dbl);
    let h_sub = 0x2014;
    put_a(&mut ctx, s2, "Leaf");
    assert_eq!(
        RegCreateKeyExA(&mut ctx, hd, s2, 0, 0, REG_OPTION_VOLATILE, 0, 0, h_sub, 0),
        0
    );
    let hl = ctx.memory.read::<u32>(h_sub);
    ctx.memory.write::<u32>(len_ptr, 32);
    assert_eq!(RegEnumKeyExA(&mut ctx, hd, 0, buf, len_ptr, 0, 0, 0, 0), 0);
    assert_eq!(ctx.memory.read_str(buf), "Leaf");
    assert_eq!(RegCloseKey(&mut ctx, hl), 0);
    assert_eq!(RegCloseKey(&mut ctx, hd), 0);
    put_a(&mut ctx, s2, "SubA\\\\SubB\\\\Leaf");
    assert_eq!(RegDeleteKeyA(&mut ctx, h, s2), 0);
    put_a(&mut ctx, s2, "SubA\\\\SubB");
    assert_eq!(RegDeleteKeyA(&mut ctx, h, s2), 0);
    put_a(&mut ctx, s2, "SubA");
    assert_eq!(RegDeleteKeyA(&mut ctx, h, s2), 0);

    // RegQueryInfoKeyA, RegEnumKeyExA, RegEnumValueA.
    let (sub_cnt, val_cnt) = (0x2400, 0x2404);
    assert_eq!(
        RegQueryInfoKeyA(
            &mut ctx,
            h,
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            0,
            crate::Ptr::new(sub_cnt),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(val_cnt),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            crate::Ptr::new(0),
            0,
        ),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(sub_cnt), 1);
    assert_eq!(ctx.memory.read::<u32>(val_cnt), 1);

    ctx.memory.write::<u32>(len_ptr, 32);
    assert_eq!(RegEnumKeyExA(&mut ctx, h, 0, buf, len_ptr, 0, 0, 0, 0), 0);
    assert_eq!(ctx.memory.read_str(buf), "Child");

    let dlen = 0x2408;
    ctx.memory.write::<u32>(len_ptr, 32);
    ctx.memory.write::<u32>(dlen, 32);
    assert_eq!(
        RegEnumValueA(&mut ctx, h, 0, buf, len_ptr, 0, ty_ptr, 0x2500, dlen),
        0
    );
    assert_eq!(ctx.memory.read_str(buf), "Val1");
    assert_eq!(ctx.memory.read_str(0x2500), "hello");

    // RegDeleteKeyA(h_child, NULL) -> 87; RegDeleteKeyA(h_child, "") deletes it -> ERROR_KEY_DELETED (1018).
    assert_eq!(RegDeleteKeyA(&mut ctx, h_child, 0), 87);
    put_a(&mut ctx, s1, "");
    assert_eq!(RegDeleteKeyA(&mut ctx, h_child, s1), 0);
    ctx.memory.write::<u32>(len_ptr, 32);
    assert_eq!(
        RegQueryValueExA(&mut ctx, h_child, s1, 0, 0, buf, len_ptr),
        ERROR_KEY_DELETED
    );
    assert_eq!(RegCloseKey(&mut ctx, h_child), 0);
    assert_eq!(RegDeleteKeyA(&mut ctx, h, s1), 0);
    assert_eq!(RegCloseKey(&mut ctx, h), 0);
}
