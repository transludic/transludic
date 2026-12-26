// SPDX-License-Identifier: Apache-2.0
//! Unit tests for wide version APIs (GetFileVersionInfoSizeW/ExW, GetFileVersionInfoW/ExW,
//! VerQueryValueW) and builtin VarFileInfo\Translation + StringFileInfo blocks.

use super::*;
use crate::test_util::context;

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

#[test]
fn wide_version_apis_and_builtin_translation_and_strings() {
    let mut ctx = context();
    let (path, hdl, data, ptr, len, sub) = (0x1000, 0x1100, 0x2000, 0x1200, 0x1204, 0x1300);

    // NULL and empty path checks on W / ExW.
    assert_eq!(GetFileVersionInfoSizeW(&mut ctx, 0, hdl), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
    put_w(&mut ctx, path, "");
    assert_eq!(GetFileVersionInfoSizeExW(&mut ctx, 0, path, hdl), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_BAD_PATHNAME);

    // kernel32.dll via W and ExW: identical size and bytes as A.
    put_w(&mut ctx, path, "kernel32.dll");
    let sz_w = GetFileVersionInfoSizeW(&mut ctx, path, hdl);
    assert!(sz_w > 92 * 2);
    assert_eq!(GetFileVersionInfoSizeExW(&mut ctx, 1, path, hdl), sz_w);
    assert!(GetFileVersionInfoW(&mut ctx, path, 0, sz_w, data));
    assert!(GetFileVersionInfoExW(&mut ctx, 1, path, 0, sz_w, data));

    // VerQueryValueW("\\") -> 52-byte VS_FIXEDFILEINFO.
    put_w(&mut ctx, sub, "\\");
    assert!(VerQueryValueW(&mut ctx, data, sub, ptr, len));
    assert_eq!(ctx.memory.read::<u32>(len), 52);
    let fixed = ctx.memory.read::<u32>(ptr);
    assert_eq!(ctx.memory.read::<u32>(fixed), 0xfeef_04bd);

    // VerQueryValueW("\\VarFileInfo\\Translation") -> [0x0409, 0x04b0].
    put_w(&mut ctx, sub, "\\VarFileInfo\\Translation");
    assert!(VerQueryValueW(&mut ctx, data, sub, ptr, len));
    assert_eq!(ctx.memory.read::<u32>(len), 4);
    let trans_ptr = ctx.memory.read::<u32>(ptr);
    assert_eq!(ctx.memory.read::<u16>(trans_ptr), 0x0409);
    assert_eq!(ctx.memory.read::<u16>(trans_ptr + 2), 0x04b0);

    // VerQueryValueW("\\StringFileInfo\\040904b0\\FileDescription") -> L"kernel32.dll\0" (13 WCHARs).
    put_w(&mut ctx, sub, "\\StringFileInfo\\040904b0\\FileDescription");
    assert!(VerQueryValueW(&mut ctx, data, sub, ptr, len));
    assert_eq!(ctx.memory.read::<u32>(len), 13);
    let desc_ptr = ctx.memory.read::<u32>(ptr);
    assert_eq!(
        ctx.memory.read_wstr(desc_ptr).to_string_lossy(),
        "kernel32.dll"
    );

    // VerQueryValueW("\\StringFileInfo\\040904b0\\CompanyName") -> "Microsoft Corporation" (L16;
    // Wine include/ntverp.h.in VER_COMPANYNAME_STR).
    put_w(&mut ctx, sub, "\\StringFileInfo\\040904b0\\CompanyName");
    assert!(VerQueryValueW(&mut ctx, data, sub, ptr, len));
    let comp_ptr = ctx.memory.read::<u32>(ptr);
    assert_eq!(
        ctx.memory.read_wstr(comp_ptr).to_string_lossy(),
        "Microsoft Corporation"
    );

    // VerQueryValueA on the same block also returns ANSI "kernel32.dll".
    crate::guest::write_bytes(
        &mut ctx.memory,
        sub,
        b"\\StringFileInfo\\040904b0\\FileDescription\0",
    );
    assert!(VerQueryValueA(&mut ctx, data, sub, ptr, len));
    assert_eq!(ctx.memory.read::<u32>(len), 13);
    assert_eq!(
        ctx.memory.read_str(ctx.memory.read::<u32>(ptr)),
        "kernel32.dll"
    );
}

#[test]
fn on_disk_unloaded_file_logs_l20_faked() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::on_disk_unloaded_file_logs_l20_faked"),
        || {
            // L20 + W15: an existing on-disk file that is not a loaded module or builtin DLL
            // reports ERROR_RESOURCE_DATA_NOT_FOUND and logs the gap through faked!.
            let dir =
                std::env::temp_dir().join(format!("version-disk-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("unloaded_patch.dll"), b"MZ\0\0").unwrap();

            let mut ctx = context();
            let (path, hdl) = (0x1000, 0x1100);
            let faked_count = || -> u64 {
                crate::faked::snapshot()
                    .iter()
                    .filter(|(_, a, w, _)| {
                        *a == "version" && w.contains("RT_VERSION not read from disk")
                    })
                    .map(|(_, _, _, n)| *n)
                    .sum()
            };
            let before = faked_count();
            put_w(&mut ctx, path, "C:\\unloaded_patch.dll");
            assert_eq!(GetFileVersionInfoSizeW(&mut ctx, path, hdl), 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_RESOURCE_DATA_NOT_FOUND);
            assert!(
                faked_count() > before,
                "L20 faked! line must be logged for an unloaded on-disk file"
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
