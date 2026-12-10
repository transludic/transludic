//! SHGetFolderPathA for every CSIDL against Wine 12 (deusex-web tools/wineprobe/shfolder_csidl.c
//! and its .wine.txt; the user profile is C:\Users\Player here), issue 1123.

use super::*;

/// (CSIDL, HRESULT, path) as Wine 12 answers with CSIDL_FLAG_DONT_VERIFY; the path is "" for
/// every failure (Wine empties the buffer first: "first 00"). The 0x30 path is cut at 80
/// characters in the probe's output: compared by prefix.
const WINE: &[(u32, u32, &str)] = &[
    (0x00, 0x0, "C:\\Users\\Player\\Desktop"),
    (0x01, 0x80070057, ""),
    (
        0x02,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs",
    ),
    (
        0x03,
        0x0,
        "C:\\windows\\system32\\::{21EC2020-3AEA-1069-A2DD-08002B30309D}",
    ),
    (0x04, 0x0, "C:\\windows\\system32"),
    (0x05, 0x0, "C:\\Users\\Player\\Documents"),
    (0x06, 0x0, "C:\\Users\\Player\\Favorites"),
    (
        0x07,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\StartUp",
    ),
    (
        0x08,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Recent",
    ),
    (
        0x09,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\SendTo",
    ),
    (0x0a, 0x80070057, ""),
    (
        0x0b,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu",
    ),
    (0x0c, 0x80070057, ""),
    (0x0d, 0x0, "C:\\Users\\Player\\Music"),
    (0x0e, 0x0, "C:\\Users\\Player\\Videos"),
    (0x0f, 0x80070057, ""),
    (0x10, 0x0, "C:\\Users\\Player\\Desktop"),
    (0x11, 0x80070057, ""),
    (0x12, 0x80070057, ""),
    (
        0x13,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Network Shortcuts",
    ),
    (0x14, 0x0, "C:\\windows\\Fonts"),
    (
        0x15,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Templates",
    ),
    (0x16, 0x0, "C:\\ProgramData\\Microsoft\\Windows\\Start Menu"),
    (
        0x17,
        0x0,
        "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs",
    ),
    (
        0x18,
        0x0,
        "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\StartUp",
    ),
    (0x19, 0x0, "C:\\users\\Public\\Desktop"),
    (0x1a, 0x0, "C:\\Users\\Player\\AppData\\Roaming"),
    (
        0x1b,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Printer Shortcuts",
    ),
    (0x1c, 0x0, "C:\\Users\\Player\\AppData\\Local"),
    (0x1d, 0x1, ""),
    (0x1e, 0x1, ""),
    (0x1f, 0x0, "C:\\Users\\Player\\Favorites"),
    (
        0x20,
        0x0,
        "C:\\Users\\Player\\AppData\\Local\\Microsoft\\Windows\\INetCache",
    ),
    (
        0x21,
        0x0,
        "C:\\Users\\Player\\AppData\\Local\\Microsoft\\Windows\\INetCookies",
    ),
    (
        0x22,
        0x0,
        "C:\\Users\\Player\\AppData\\Local\\Microsoft\\Windows\\History",
    ),
    (0x23, 0x0, "C:\\ProgramData"),
    (0x24, 0x0, "C:\\windows"),
    (0x25, 0x0, "C:\\windows\\system32"),
    (0x26, 0x0, "C:\\Program Files (x86)"),
    (0x27, 0x0, "C:\\Users\\Player\\Pictures"),
    (0x28, 0x0, "C:\\Users\\Player"),
    (0x29, 0x0, "C:\\windows\\syswow64"),
    (0x2a, 0x0, "C:\\Program Files (x86)"),
    (0x2b, 0x0, "C:\\Program Files (x86)\\Common Files"),
    (0x2c, 0x0, "C:\\Program Files (x86)\\Common Files"),
    (0x2d, 0x0, "C:\\ProgramData\\Microsoft\\Windows\\Templates"),
    (0x2e, 0x0, "C:\\users\\Public\\Documents"),
    (
        0x2f,
        0x0,
        "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Administrative Tools",
    ),
    (
        0x30,
        0x0,
        "C:\\Users\\Player\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Administrative T",
    ),
    (0x31, 0x80070057, ""),
    (0x32, 0x80070057, ""),
    (0x33, 0x80070057, ""),
    (0x34, 0x80070057, ""),
    (0x35, 0x0, "C:\\users\\Public\\Music"),
    (0x36, 0x0, "C:\\users\\Public\\Pictures"),
    (0x37, 0x0, "C:\\users\\Public\\Videos"),
    (0x38, 0x0, "C:\\windows\\Resources"),
    (0x39, 0x1, ""),
    (0x3a, 0x0, "C:\\ProgramData\\OEM Links"),
    (
        0x3b,
        0x0,
        "C:\\Users\\Player\\AppData\\Local\\Microsoft\\Windows\\Burn\\Burn",
    ),
    (0x3c, 0x80070057, ""),
    (0x3d, 0x80070057, ""),
    (0x3e, 0x80070057, ""),
    (0x3f, 0x80070057, ""),
    (0x40, 0x80070057, ""),
];

#[test]
fn every_csidl_as_wine() {
    let mut ctx = crate::test_util::context();
    let buf = 0x2000;
    for &(csidl, hr, path) in WINE {
        crate::guest::write_bytes(&mut ctx.memory, buf, &[b'x'; 300]);
        ctx.memory.write::<u8>(buf + 299, 0);
        // CSIDL_FLAG_DONT_VERIFY (0x4000): no folder is looked for or created.
        assert_eq!(
            SHGetFolderPathA(&mut ctx, 0, csidl | 0x4000, 0, 0, buf),
            hr,
            "csidl {csidl:#x}"
        );
        let got = ctx.memory.read_str(buf);
        // Wine's prefix folders, as kernel32's GetWindowsDirectory/GetSystemDirectory name them
        // here (both APIs agree, as on Windows); a 32-bit Windows has no syswow64 and no
        // "Program Files (x86)" (Wine's prefix is WoW64).
        let path = path
            .replace("C:\\windows\\syswow64", "C:\\windows\\system32")
            .replace("C:\\Program Files (x86)", "C:\\Program Files")
            .replace("C:\\windows\\system32", crate::kernel32::SYSTEM_DIR)
            .replacen("C:\\windows", crate::kernel32::WINDOWS_DIR, 1);
        let path = path.as_str();
        if csidl == 0x30 {
            assert!(got.starts_with(path), "csidl {csidl:#x}: {got}");
        } else {
            assert_eq!(got, path, "csidl {csidl:#x}");
        }
    }
    // "csidl 0x7f: hr 0x80070057 first 00"; "CSIDL_APPDATA NULL buffer: hr 0".
    crate::guest::write_bytes(&mut ctx.memory, buf, b"xx\0");
    assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x7f, 0, 0, buf), 0x8007_0057);
    assert_eq!(ctx.memory.read::<u8>(buf), 0);
    assert_eq!(SHGetFolderPathA(&mut ctx, 0, 0x1a | 0x4000, 0, 0, 0), 0);
}

/// The verify flags and dwFlags under Wine 12 (deusex-web tools/wineprobe/shfolder_flags.c and
/// its .wine.txt): a virtual CSIDL is S_FALSE only with CSIDL_FLAG_DONT_VERIFY, E_FAIL with
/// CSIDL_FLAG_CREATE and ERROR_FILE_NOT_FOUND with neither ("csidl 0x1d flags 000000: hr
/// 0x80070002 first 00"); dwFlags past SHGFP_TYPE_DEFAULT is E_INVALIDARG, buffer emptied.
#[test]
fn verify_flags_and_types_as_wine() {
    let mut ctx = crate::test_util::context();
    let buf = 0x2000;
    for csidl in [0x1d, 0x1e, 0x39] {
        for (flags, hr) in [(0, 0x8007_0002), (0x8000, 0x8000_4005), (0x4000, 1)] {
            crate::guest::write_bytes(&mut ctx.memory, buf, b"xx\0");
            assert_eq!(
                SHGetFolderPathA(&mut ctx, 0, csidl | flags, 0, 0, buf),
                hr,
                "csidl {csidl:#x} flags {flags:#x}"
            );
            assert_eq!(ctx.memory.read::<u8>(buf), 0);
        }
    }
    // "CSIDL_APPDATA dwFlags 0x1: hr 0 first 43"; 0x2 and 0x10: "hr 0x80070057 first 00".
    for (ty, hr) in [(0, 0), (1, 0), (2, 0x8007_0057), (0x10, 0x8007_0057)] {
        crate::guest::write_bytes(&mut ctx.memory, buf, b"xx\0");
        assert_eq!(
            SHGetFolderPathA(&mut ctx, 0, 0x1a | 0x4000, 0, ty, buf),
            hr,
            "dwFlags {ty:#x}"
        );
        assert_eq!(ctx.memory.read::<u8>(buf) != 0, hr == 0);
        crate::guest::write_bytes(&mut ctx.memory, buf, b"x\0x\0\0\0");
        assert_eq!(
            SHGetFolderPathW(&mut ctx, 0, 0x1a | 0x4000, 0, ty, buf),
            hr,
            "W dwFlags {ty:#x}"
        );
        assert_eq!(ctx.memory.read::<u16>(buf) != 0, hr == 0);
    }
}
