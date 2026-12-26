//! Tests for RegOpenKeyW, RegConnectRegistryA/W, RegLoadKeyA/W, RegSaveKeyA/W,
//! GetFileSecurityA/W, SetFileSecurityA/W, and IsTextUnicode.

use super::*;
use crate::test_util::{context, in_own_process};

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    let mut off = addr;
    for u in s.encode_utf16().chain(std::iter::once(0u16)) {
        ctx.memory.write::<u16>(off, u);
        off += 2;
    }
}

#[test]
fn reg_open_connect_load_save() {
    in_own_process(
        concat!(module_path!(), "::reg_open_connect_load_save"),
        || {
            let mut ctx = context();
            const HKLM: u32 = 0x8000_0002;
            const HKCU: u32 = 0x8000_0001;

            // Create a test subkey, then open it with RegOpenKeyW.
            put_w(&mut ctx, 0x2000, "Software\\Civ4RegTest");
            assert_eq!(RegCreateKeyW(&mut ctx, HKCU, 0x2000, 0x2400), 0);
            let created = ctx.memory.read::<u32>(0x2400);
            assert_ne!(created, 0);

            assert_eq!(RegOpenKeyW(&mut ctx, HKCU, 0x2000, 0x2404), 0);
            let opened = ctx.memory.read::<u32>(0x2404);
            assert_ne!(opened, 0);

            // RegOpenKeyW with NULL subkey returns the same key handle.
            assert_eq!(RegOpenKeyW(&mut ctx, HKCU, 0, 0x2408), 0);
            assert_eq!(ctx.memory.read::<u32>(0x2408), HKCU);
            // NULL phkResult -> ERROR_INVALID_PARAMETER (87); null-page pointers -> ERROR_NOACCESS (998).
            assert_eq!(RegOpenKeyW(&mut ctx, HKCU, 0x2000, 0), 87);
            assert_eq!(RegOpenKeyW(&mut ctx, HKCU, 0, 0x100), 998);
            assert_eq!(RegOpenKeyW(&mut ctx, HKCU, 0x100, 0x2408), 998);

            // RegConnectRegistryA/W: local (NULL or empty) opens key; remote -> ERROR_BAD_NETPATH (53).
            assert_eq!(RegConnectRegistryA(&mut ctx, 0, HKLM, 0x2410), 0);
            assert_ne!(ctx.memory.read::<u32>(0x2410), 0);
            put_w(&mut ctx, 0x2100, "");
            assert_eq!(RegConnectRegistryW(&mut ctx, 0x2100, HKLM, 0x2414), 0);
            assert_ne!(ctx.memory.read::<u32>(0x2414), 0);

            crate::guest::write_bytes(&mut ctx.memory, 0x2120, b"\\\\REMOTEHOST\0");
            assert_eq!(RegConnectRegistryA(&mut ctx, 0x2120, HKLM, 0x2418), 53);
            put_w(&mut ctx, 0x2140, "\\\\REMOTEHOST");
            assert_eq!(RegConnectRegistryW(&mut ctx, 0x2140, HKLM, 0x241c), 53);

            // RegLoadKeyA/W: validates root key + non-empty args -> ERROR_PRIVILEGE_NOT_HELD (1314).
            crate::guest::write_bytes(&mut ctx.memory, 0x2200, b"TempHive\0");
            crate::guest::write_bytes(&mut ctx.memory, 0x2220, b"C:\\hive.dat\0");
            assert_eq!(RegLoadKeyA(&mut ctx, HKCU, 0x2200, 0x2220), 6); // not HKLM/HKU
            assert_eq!(RegLoadKeyA(&mut ctx, HKLM, 0, 0x2220), 87);
            assert_eq!(RegLoadKeyA(&mut ctx, HKLM, 0x2200, 0x2220), 1314);
            put_w(&mut ctx, 0x2240, "TempHive");
            put_w(&mut ctx, 0x2280, "C:\\hive.dat");
            assert_eq!(RegLoadKeyW(&mut ctx, HKLM, 0x2240, 0x2280), 1314);

            // RegSaveKeyA/W: validates key handle + file path -> ERROR_PRIVILEGE_NOT_HELD (1314).
            assert_eq!(RegSaveKeyA(&mut ctx, HKLM, 0, 0), 87);
            assert_eq!(RegSaveKeyA(&mut ctx, 0xdead, 0x2220, 0), 6);
            assert_eq!(RegSaveKeyA(&mut ctx, opened, 0x2220, 0), 1314);
            assert_eq!(RegSaveKeyW(&mut ctx, opened, 0x2280, 0), 1314);
        },
    );
}

#[test]
fn file_security_a_and_w() {
    in_own_process(concat!(module_path!(), "::file_security_a_and_w"), || {
        let mut ctx = context();
        let dir = std::env::temp_dir().join(format!("winapi-advsec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        std::fs::write(dir.join("sec.txt"), b"hello").unwrap();

        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"sec.txt\0");
        put_w(&mut ctx, 0x2040, "sec.txt");
        crate::guest::write_bytes(&mut ctx.memory, 0x2080, b"missing.txt\0");

        // Missing file fails.
        assert!(!GetFileSecurityA(&mut ctx, 0x2080, 7, 0x3000, 256, 0x2500));

        // Probe size with 0-byte buffer -> ERROR_INSUFFICIENT_BUFFER (122) and required size.
        assert!(!GetFileSecurityA(&mut ctx, 0x2000, 7, 0, 0, 0x2500));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 122);
        let needed = ctx.memory.read::<u32>(0x2500);
        assert!(needed >= 20);

        // Fetch descriptor with A and W.
        assert!(GetFileSecurityA(
            &mut ctx, 0x2000, 7, 0x3000, needed, 0x2500
        ));
        assert_eq!(ctx.memory.read::<u8>(0x3000), 1); // SECURITY_DESCRIPTOR_REVISION
        assert!(GetFileSecurityW(
            &mut ctx, 0x2040, 7, 0x3200, needed, 0x2504
        ));
        assert_eq!(ctx.memory.read::<u32>(0x2504), needed);

        // SetFileSecurity accepts the valid descriptor and rejects revision 0 / missing file.
        assert!(SetFileSecurityA(&mut ctx, 0x2000, 4, 0x3000));
        assert!(SetFileSecurityW(&mut ctx, 0x2040, 4, 0x3200));
        assert!(!SetFileSecurityA(&mut ctx, 0x2080, 4, 0x3000));
        ctx.memory.write::<u8>(0x3400, 0); // bad revision
        assert!(!SetFileSecurityA(&mut ctx, 0x2000, 4, 0x3400));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1338);

        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn is_text_unicode_heuristics() {
    let mut ctx = context();
    // Plain ASCII -> false.
    let ascii = b"Hello world, plain ASCII text!\r\n";
    crate::guest::write_bytes(&mut ctx.memory, 0x2000, ascii);
    assert!(!IsTextUnicode(&mut ctx, 0x2000, ascii.len() as i32, 0));

    // UTF-16LE with controls -> true.
    let utf16: Vec<u8> = "Hello world\r\n"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, 0x2100, &utf16);
    assert!(IsTextUnicode(&mut ctx, 0x2100, utf16.len() as i32, 0));

    // Odd length -> false and sets IS_TEXT_UNICODE_ODD_LENGTH (0x0200).
    ctx.memory.write::<u32>(0x2500, 0xffff);
    assert!(!IsTextUnicode(
        &mut ctx,
        0x2100,
        (utf16.len() - 1) as i32,
        0x2500
    ));
    assert_ne!(ctx.memory.read::<u32>(0x2500) & 0x0200, 0);

    // UTF-16BE BOM (0xFFFE) -> false and sets IS_TEXT_UNICODE_REVERSE_SIGNATURE (0x0080).
    let be = [0xFEu8, 0xFF, 0x00, b'A', 0x00, b'B'];
    crate::guest::write_bytes(&mut ctx.memory, 0x2200, &be);
    ctx.memory.write::<u32>(0x2504, 0xffff);
    assert!(!IsTextUnicode(&mut ctx, 0x2200, be.len() as i32, 0x2504));
    assert_ne!(ctx.memory.read::<u32>(0x2504) & 0x0080, 0);

    // Buffer too small -> false and clears result flags.
    ctx.memory.write::<u32>(0x2508, 0xffff);
    assert!(!IsTextUnicode(&mut ctx, 0x2100, 1, 0x2508));
    assert_eq!(ctx.memory.read::<u32>(0x2508), 0);

    // Embedded NUL does not set IS_TEXT_UNICODE_ASCII16 (0x0001).
    let with_nul = [b'A', 0, 0, 0, b'B', 0];
    crate::guest::write_bytes(&mut ctx.memory, 0x2300, &with_nul);
    ctx.memory.write::<u32>(0x250c, 0x0001);
    assert!(!IsTextUnicode(
        &mut ctx,
        0x2300,
        with_nul.len() as i32,
        0x250c
    ));
    assert_eq!(ctx.memory.read::<u32>(0x250c) & 0x0001, 0);

    // Null-page buffer pointer is rejected cleanly without reading null page.
    ctx.memory.write::<u32>(0x2510, 0xffff);
    assert!(!IsTextUnicode(&mut ctx, 0x100, 8, 0x2510));
    assert_eq!(ctx.memory.read::<u32>(0x2510), 0);
}
