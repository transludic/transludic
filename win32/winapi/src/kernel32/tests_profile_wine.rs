//! profile_wine.rs (Wine's dlls/kernel32/profile.c, ported): checks ported from Wine's
//! dlls/kernel32/tests/profile.c, expected values Windows' (todo_wine lines included). The
//! Crysis worklist's blockers: profile.c 600/603 (section list), 678/679 and 805-819 (key and
//! cut lists), 864/865 (a bare name in the Windows directory), 1127-1188 (Struct A).

use super::*;
use crate::test_util::{context, in_own_process};

const SECTION: u32 = 0x1000;
const KEY: u32 = 0x1100;
const DEF: u32 = 0x1200;
const FILE: u32 = 0x1300;
const BUF: u32 = 0x2000;
const DATA: u32 = 0x2800;

fn put(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

fn get(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(addr + i))
        .collect()
}

/// `buf` filled with 0x0c and "kumquat", as the Wine test does before each call.
fn kumquat(ctx: &mut runtime::Context) {
    put(ctx, BUF, &[0x0c; 0x200]);
    put(ctx, BUF, b"kumquat\0");
}

/// GetPrivateProfileStringA(section, key, "default", BUF, n, FILE); NULL for a None name.
fn gpps(ctx: &mut runtime::Context, section: Option<&[u8]>, key: Option<&[u8]>, n: u32) -> u32 {
    let s = section.map_or(0, |s| {
        put(ctx, SECTION, s);
        SECTION
    });
    let k = key.map_or(0, |k| {
        put(ctx, KEY, k);
        KEY
    });
    put(ctx, DEF, b"default\0");
    kumquat(ctx);
    GetPrivateProfileStringA(ctx, s, k, DEF, BUF, n, FILE)
}

const CONTENTS: [&[u8]; 2] = [
    b"[section1]\r\nname1=val1\r\nname2=\"val2\"\r\nname3\r\nname4=a\r\n[section2]\r\n",
    b"[section1]\rname1=val1\rname2=\"val2\"\rname3\rname4=a\r[section2]\r",
];

// Ported from Wine's dlls/kernel32/tests/profile.c test_GetPrivateProfileString (both
// contents of START_TEST: CR+LF and CR only).
#[test]
fn private_profile_string_lists_and_cuts_as_windows() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_string_lists_and_cuts_as_windows"
        ),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-lists");
            init_state(0x40_0000, 0..0);
            for content in CONTENTS {
                std::fs::write(dir.join("winetest.ini"), content).unwrap();
                put(&mut ctx, FILE, b".\\winetest.ini\0");
                // 600/603: a NULL section lists the sections.
                assert_eq!(gpps(&mut ctx, None, Some(b"name1\0"), 260), 18);
                assert_eq!(get(&ctx, BUF, 19), b"section1\0section2\0\0");
                // 678/679: a NULL key lists the section's keys with '='.
                assert_eq!(gpps(&mut ctx, Some(b"section1\0"), None, 260), 18);
                assert_eq!(get(&ctx, BUF, 19), b"name1\0name2\0name4\0\0");
                // 774: nSize is the output's size: one unit for the NUL.
                assert_eq!(gpps(&mut ctx, Some(b"section1\0"), Some(b"name1\0"), 4), 3);
                assert_eq!(get(&ctx, BUF, 4), b"val\0");
                assert_eq!(gpps(&mut ctx, Some(b"section1\0"), Some(b"name1\0"), 5), 4);
                assert_eq!(get(&ctx, BUF, 5), b"val1\0");
                assert_eq!(gpps(&mut ctx, Some(b"section1\0"), Some(b"name4\0"), 1), 0);
                assert_eq!(get(&ctx, BUF, 1), b"\0");
                // 805/808 and 817/819 (todo_wine): a cut list ends in two NULs.
                assert_eq!(gpps(&mut ctx, None, Some(b"name1\0"), 16), 14);
                assert_eq!(get(&ctx, BUF, 16), b"section1\0secti\0\0");
                assert_eq!(gpps(&mut ctx, Some(b"section1\0"), None, 16), 14);
                assert_eq!(get(&ctx, BUF, 16), b"name1\0name2\0na\0\0");
                // 828/829: surrounding quotes go; 836/837: names match in any case.
                assert_eq!(
                    gpps(&mut ctx, Some(b"section1\0"), Some(b"name2\0"), 260),
                    4
                );
                assert_eq!(get(&ctx, BUF, 5), b"val2\0");
                assert_eq!(
                    gpps(&mut ctx, Some(b"section1\0"), Some(b"NaMe1\0"), 260),
                    4
                );
                assert_eq!(get(&ctx, BUF, 5), b"val1\0");
                // 856-858: a bare name is in the Windows directory, not here.
                put(&mut ctx, FILE, b"winetest.ini\0");
                assert_eq!(
                    gpps(&mut ctx, Some(b"section1\0"), Some(b"NaMe1\0"), 260),
                    7
                );
                // 864/865: ... where it is found.
                std::fs::create_dir_all(dir.join("WINDOWS")).unwrap();
                std::fs::write(dir.join("WINDOWS").join("pre1.tmp"), content).unwrap();
                put(&mut ctx, FILE, b"pre1.tmp\0");
                assert_eq!(
                    gpps(&mut ctx, Some(b"section1\0"), Some(b"NaMe1\0"), 260),
                    4
                );
                assert_eq!(get(&ctx, BUF, 5), b"val1\0");
            }
        },
    );
}

// Ported from Wine's dlls/kernel32/tests/profile.c test_profile_sections.
#[test]
fn private_profile_section_a_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_section_a_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-section");
            init_state(0x40_0000, 0..0);
            // (sizeof(content): the file ends in a NUL.)
            std::fs::write(
                dir.join("testwine4.ini"),
                b"[section1]\r\nname1=val1\r\nname2=\r\nname3\r\nname4=val4\r\n[section2]\r\n[section3]\r\n=val5\r\n\0",
            )
            .unwrap();
            put(&mut ctx, FILE, b".\\testwine4.ini\0");
            set_last_error(0xdead_beef);
            assert_eq!(GetPrivateProfileSectionA(&mut ctx, 0, BUF, 100, FILE), 0);
            assert_eq!(get_last_error(), 87);
            // An empty section: nothing, ERROR_SUCCESS.
            put(&mut ctx, SECTION, b"section2\0");
            set_last_error(0xdead_beef);
            assert_eq!(
                GetPrivateProfileSectionA(&mut ctx, SECTION, BUF, 100, FILE),
                0
            );
            assert_eq!(get_last_error(), 0);
            put(&mut ctx, SECTION, b"section1\0");
            assert_eq!(
                GetPrivateProfileSectionA(&mut ctx, SECTION, BUF, 100, FILE),
                35
            );
            assert_eq!(
                get(&ctx, BUF, 36),
                b"name1=val1\0name2=\0name3\0name4=val4\0\0"
            );
            put(&mut ctx, SECTION, b"section3\0");
            assert_eq!(
                GetPrivateProfileSectionA(&mut ctx, SECTION, BUF, 100, FILE),
                6
            );
            assert_eq!(get(&ctx, BUF, 7), b"=val5\0\0");
            // Overflow: cut, two NULs.
            put(&mut ctx, SECTION, b"section1\0");
            assert_eq!(
                GetPrivateProfileSectionA(&mut ctx, SECTION, BUF, 24, FILE),
                22
            );
            assert_eq!(get(&ctx, BUF, 24), b"name1=val1\0name2=\0name\0\0");
        },
    );
}

fn get_last_error() -> u32 {
    crate::kernel32::last_error()
}

// Ported from Wine's dlls/kernel32/tests/profile.c test_profile_struct (Windows' last errors:
// its todo_wine lines).
#[test]
fn private_profile_struct_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_struct_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-struct");
            init_state(0x40_0000, 0..0);
            put(&mut ctx, SECTION, b"s\0");
            put(&mut ctx, KEY, b"key\0");
            put(&mut ctx, FILE, b"./winetest.ini\0");
            put(&mut ctx, DATA, b"abacus\0");
            let file = dir.join("winetest.ini");
            set_last_error(0xdead_beef);
            assert!(!GetPrivateProfileStructA(
                &mut ctx, SECTION, KEY, BUF, 20, FILE
            ));
            assert_eq!(get_last_error(), 24); // ERROR_BAD_LENGTH
            assert!(WritePrivateProfileStructA(
                &mut ctx, SECTION, KEY, DATA, 7, FILE
            ));
            assert_eq!(
                std::fs::read(&file).unwrap(),
                b"[s]\r\nkey=616261637573006F\r\n"
            );
            set_last_error(0xdead_beef);
            assert!(!GetPrivateProfileStructA(
                &mut ctx, SECTION, KEY, BUF, 8, FILE
            ));
            assert_eq!(get_last_error(), 24);
            put(&mut ctx, BUF, &[0xcc; 20]);
            assert!(GetPrivateProfileStructA(
                &mut ctx, SECTION, KEY, BUF, 7, FILE
            ));
            assert_eq!(get(&ctx, BUF, 7), b"abacus\0");
            // A wrong checksum, then a character that isn't hex: ERROR_INVALID_DATA.
            for (value, ok, err) in [
                (&b"636163747573006F\0"[..], false, 13),
                (b"6361637475730083\0", true, 0),
                (b"636163747573008Q\0", false, 13),
                (b"16361637475730083\0", false, 24),
            ] {
                put(&mut ctx, DEF, value);
                assert!(WritePrivateProfileStringA(
                    &mut ctx, SECTION, KEY, DEF, FILE
                ));
                put(&mut ctx, BUF, &[0xcc; 20]);
                set_last_error(0xdead_beef);
                assert_eq!(
                    GetPrivateProfileStructA(&mut ctx, SECTION, KEY, BUF, 7, FILE),
                    ok
                );
                if ok {
                    assert_eq!(get(&ctx, BUF, 7), b"cactus\0");
                } else {
                    assert_eq!(get_last_error(), err, "{value:?}");
                }
            }
            // A NULL struct deletes the key.
            assert!(WritePrivateProfileStructA(
                &mut ctx, SECTION, KEY, 0, 7, FILE
            ));
            assert_eq!(std::fs::read(&file).unwrap(), b"[s]\r\n");
        },
    );
}

// Ported from Wine's dlls/kernel32/tests/profile.c test_profile_sections_names (Windows' second
// NUL of a cut list: its todo_wine lines).
#[test]
fn section_names_as_windows() {
    in_own_process(
        concat!(module_path!(), "::section_names_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-names");
            init_state(0x40_0000, 0..0);
            // (sizeof(content): the file ends in a NUL.)
            std::fs::write(
                dir.join("testwine3.ini"),
                b"[ section1 ]\r\n[section2]\r\n[section3]\r\n\0",
            )
            .unwrap();
            put(&mut ctx, FILE, b".\\testwine3.ini\0");
            put_w(&mut ctx, FILE + 0x40, ".\\testwine3.ini");
            let names = b"section1\0section2\0section3\0\0";
            for (size, ret) in [(29u32, 27u32), (28, 26), (27, 25)] {
                put(&mut ctx, BUF, &[0x0c; 100]);
                assert_eq!(
                    GetPrivateProfileSectionNamesA(&mut ctx, BUF, size, FILE),
                    ret
                );
                // (Fitting: the list's own two NULs, buf[ret - 1] and buf[ret]; cut: buf[ret]
                // and buf[ret + 1].)
                let at = if size == 29 { ret - 1 } else { ret };
                assert_eq!(get(&ctx, BUF + at, 2), b"\0\0", "{size}");
                if size == 29 {
                    assert_eq!(get(&ctx, BUF, names.len()), names);
                }
                for i in 0..100u32 {
                    ctx.memory.write::<u16>(BUF + 2 * i, 0xcccc);
                }
                assert_eq!(
                    GetPrivateProfileSectionNamesW(&mut ctx, BUF, size, FILE + 0x40),
                    ret
                );
                assert_eq!(ctx.memory.read::<u16>(BUF + 2 * at), 0, "{size}");
                assert_eq!(ctx.memory.read::<u16>(BUF + 2 * (at + 1)), 0, "{size}");
            }
            // A file that isn't there: one NUL.
            put(&mut ctx, FILE, b".\\not_here.ini\0");
            put(&mut ctx, BUF, &[0x0c; 100]);
            assert_eq!(GetPrivateProfileSectionNamesA(&mut ctx, BUF, 10, FILE), 0);
            assert_eq!(get(&ctx, BUF, 2), b"\0\x0c");
        },
    );
}
