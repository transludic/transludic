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
// More strings, clear of the above and of DATA's lists.
const VAL: u32 = 0x2a00;
const FILE2: u32 = 0x2a40;
const SECT2: u32 = 0x2a80;
const KEY2: u32 = 0x2ac0;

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

// GetPrivateProfileIntA/W through a file: rows 7-24 of Wine's dlls/kernel32/tests/profile.c
// test_profile_int (row 0, all NULL, reads win.ini, which is faked empty here), and the values
// recorded under Wine 12 by deusex-web tools/wineprobe/kernel32_wtrace_0506_0508.c
// (RtlUnicodeStringToInteger base 0; PROFILE_CopyEntry's quotes and 30-unit buffer).
#[test]
fn private_profile_int_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_int_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-int");
            init_state(0x40_0000, 0..0);
            put(&mut ctx, FILE, b".\\winetest.ini\0");
            put_w(&mut ctx, FILE + 0x40, ".\\winetest.ini");
            put(&mut ctx, SECTION, b"section\0");
            put_w(&mut ctx, SECTION + 0x40, "section");
            put(&mut ctx, KEY, b"key\0");
            put_w(&mut ctx, KEY + 0x40, "key");
            for (sect, key, def, want) in [
                (0, 0, -1, u32::MAX),
                (0, 0, 1, 1),
                (SECTION, 0, -1, u32::MAX),
                (0, KEY, 1, 1),
                (SECTION, KEY, -1, u32::MAX),
                (SECTION, KEY, 1, 1),
            ] {
                assert_eq!(
                    GetPrivateProfileIntA(&mut ctx, sect, key, def, FILE) as u32,
                    want
                );
            }
            for (v, want) in [
                ("-1", u32::MAX),
                ("1", 1),
                ("+1", 1),
                ("4294967296", 0),
                ("4294967297", 1),
                ("-4294967297", u32::MAX),
                ("42A94967297", 42),
                ("B4294967297", 0),
                ("0x1F", 31),
                ("0b101", 5),
                ("0o17", 15),
                ("  12", 12),
                ("\t7", 7),
                ("", 9),
                ("abc", 0),
                ("0x", 0),
                // PROFILE_CopyEntry: matching surrounding quotes go; a buffer of 30 keeps 29 units.
                ("\"5\"", 5),
                ("'0x10'", 16),
                ("\"7", 0),
                ("123456789012345678901234567891", 1849262357),
            ] {
                std::fs::write(
                    dir.join("winetest.ini"),
                    format!("[section]\r\nkey={v}\r\n"),
                )
                .unwrap();
                assert_eq!(
                    GetPrivateProfileIntA(&mut ctx, SECTION, KEY, 9, FILE) as u32,
                    want,
                    "A {v:?}"
                );
                assert_eq!(
                    GetPrivateProfileIntW(&mut ctx, SECTION + 0x40, KEY + 0x40, 9, FILE + 0x40)
                        as u32,
                    want,
                    "W {v:?}"
                );
            }
        },
    );
}

// An lpStruct that isn't readable (writable) guest memory: Windows and Wine fault in the copy
// (WritePrivateProfileStructW reads it whole before writing; GetPrivateProfileStructW stores into
// it); here guest::bad_pointer: FALSE, ERROR_NOACCESS, the file unchanged.
#[test]
fn private_profile_struct_bad_pointer_fails() {
    in_own_process(
        concat!(module_path!(), "::private_profile_struct_bad_pointer_fails"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-structbad");
            init_state(0x40_0000, 0..0);
            let end = ctx.memory.bytes.len() as u32;
            put(&mut ctx, SECTION, b"s\0");
            put(&mut ctx, KEY, b"key\0");
            put(&mut ctx, FILE, b"./winetest.ini\0");
            let file = dir.join("winetest.ini");
            std::fs::write(&file, b"[s]\r\nkey=616261637573006F\r\n").unwrap();
            set_last_error(0xdead_beef);
            assert!(!WritePrivateProfileStructA(
                &mut ctx,
                SECTION,
                KEY,
                end - 3,
                7,
                FILE
            ));
            assert_eq!(get_last_error(), 998);
            assert_eq!(
                std::fs::read(&file).unwrap(),
                b"[s]\r\nkey=616261637573006F\r\n"
            );
            set_last_error(0xdead_beef);
            assert!(!GetPrivateProfileStructA(
                &mut ctx,
                SECTION,
                KEY,
                end - 3,
                7,
                FILE
            ));
            assert_eq!(get_last_error(), 998);
        },
    );
}

/// The six getters (String A/W with a key list, a section list and a key; Section A/W on a
/// section that is there and one that isn't; SectionNames A/W) into `size` units at BUF, fenced
/// with 0xcc: (getter, return, the size + 2 units at BUF, 0xcc a byte of a unit not written).
fn cut_calls(ctx: &mut runtime::Context, size: u32) -> Vec<(&'static str, u32, Vec<u32>)> {
    type Call = fn(&mut runtime::Context, u32) -> u32;
    const W: u32 = 0x40;
    let calls: [(&str, bool, Call); 10] = [
        ("StringA section1 NULL", false, |c, n| {
            GetPrivateProfileStringA(c, SECTION, 0, DEF, BUF, n, FILE)
        }),
        ("StringA NULL NULL", false, |c, n| {
            GetPrivateProfileStringA(c, 0, 0, DEF, BUF, n, FILE)
        }),
        ("SectionA section1", false, |c, n| {
            GetPrivateProfileSectionA(c, SECTION, BUF, n, FILE)
        }),
        ("SectionA nosuch", false, |c, n| {
            GetPrivateProfileSectionA(c, KEY, BUF, n, FILE)
        }),
        ("SectionNamesA", false, |c, n| {
            GetPrivateProfileSectionNamesA(c, BUF, n, FILE)
        }),
        ("StringW section1 NULL", true, |c, n| {
            GetPrivateProfileStringW(c, SECTION + W, 0, DEF + W, BUF, n, FILE + W)
        }),
        ("StringW NULL NULL", true, |c, n| {
            GetPrivateProfileStringW(c, 0, 0, DEF + W, BUF, n, FILE + W)
        }),
        ("SectionW section1", true, |c, n| {
            GetPrivateProfileSectionW(c, SECTION + W, BUF, n, FILE + W)
        }),
        ("SectionW nosuch", true, |c, n| {
            GetPrivateProfileSectionW(c, KEY + W, BUF, n, FILE + W)
        }),
        ("SectionNamesW", true, |c, n| {
            GetPrivateProfileSectionNamesW(c, BUF, n, FILE + W)
        }),
    ];
    let mut out = Vec::new();
    for (name, wide, call) in calls {
        put(ctx, BUF, &[0xcc; 0x40]);
        let ret = call(ctx, size);
        let units = (0..size + 2)
            .map(|i| {
                if wide {
                    u32::from(ctx.memory.read::<u16>(BUF + 2 * i))
                } else {
                    u32::from(ctx.memory.read::<u8>(BUF + i))
                }
            })
            .collect();
        out.push((name, ret, units));
    }
    out
}

/// Writes Wine's test_profile_sections content and the names cut_calls reads (KEY holds the
/// missing section's name).
fn cut_setup(ctx: &mut runtime::Context, dir: &std::path::Path) {
    std::fs::write(
        dir.join("testwine4.ini"),
        b"[section1]\r\nname1=val1\r\nname2=\r\nname3\r\nname4=val4\r\n[section2]\r\n[section3]\r\n=val5\r\n",
    )
    .unwrap();
    put(ctx, FILE, b".\\testwine4.ini\0");
    put_w(ctx, FILE + 0x40, ".\\testwine4.ini");
    put(ctx, SECTION, b"section1\0");
    put_w(ctx, SECTION + 0x40, "section1");
    put(ctx, KEY, b"nosuch\0");
    put_w(ctx, KEY + 0x40, "nosuch");
    put(ctx, DEF, b"def\0");
    put_w(ctx, DEF + 0x40, "def");
}

// nSize 0 and 1: Windows writes nothing past nSize. (Wine's PROFILE_GetSection writes buffer[0]
// and buffer[1] for any len and buffer[-1] under 2, returning 0xFFFFFFFF/0xFFFFFFFE; its
// GetPrivateProfileSectionA writes two NULs: overruns, not followed here.) Every getter returns 0;
// nSize 1 holds the NUL.
#[test]
fn private_profile_getters_keep_to_nsize_under_2() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_getters_keep_to_nsize_under_2"
        ),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-cut01");
            init_state(0x40_0000, 0..0);
            cut_setup(&mut ctx, &dir);
            for size in [0u32, 1] {
                for (name, ret, units) in cut_calls(&mut ctx, size) {
                    let fence = if name.contains('W') { 0xcccc } else { 0xcc };
                    let want: Vec<u32> = (0..size + 2)
                        .map(|i| if i < size { 0 } else { fence })
                        .collect();
                    assert_eq!((ret, units), (0, want), "{name} {size}");
                }
            }
        },
    );
}

/// Expected values recorded under Wine 12 by deusex-web tools/wineprobe/kernel32_profile_w.c
/// (.wine.txt): (getter, nSize, return, the nSize + 2 units at the buffer). Windows over Wine
/// (dlls/kernel32/tests/profile.c todo_wine 302-315 and 806-819: a cut A list ends in two NULs
/// within nSize) for "StringA section1 NULL 3" and "SectionNamesA 3", where Wine writes one.
const CUTS: [(&str, u32, u32, &[u32]); 18] = [
    ("SectionW section1", 2, 0, &[0, 0xcccc, 0xcccc, 0xcccc]),
    ("SectionW nosuch", 2, 0, &[0, 0, 0xcccc, 0xcccc]),
    ("StringW section1 NULL", 2, 1, &[0x64, 0, 0xcccc, 0xcccc]),
    ("StringW NULL NULL", 2, 0, &[0, 0, 0xcccc, 0xcccc]),
    ("SectionNamesW", 2, 0, &[0, 0, 0xcccc, 0xcccc]),
    ("SectionA section1", 2, 0, &[0, 0, 0xcc, 0xcc]),
    ("SectionA nosuch", 2, 0, &[0, 0, 0xcc, 0xcc]),
    ("StringA section1 NULL", 2, 1, &[0x64, 0, 0xcc, 0xcc]),
    ("SectionNamesA", 2, 0, &[0, 0xcc, 0xcc, 0xcc]),
    ("SectionW section1", 3, 1, &[0x6e, 0, 0, 0xcccc, 0xcccc]),
    ("SectionW nosuch", 3, 0, &[0, 0, 0xcccc, 0xcccc, 0xcccc]),
    ("StringW section1 NULL", 3, 1, &[0x6e, 0, 0, 0xcccc, 0xcccc]),
    ("StringW NULL NULL", 3, 1, &[0x73, 0, 0, 0xcccc, 0xcccc]),
    ("SectionNamesW", 3, 1, &[0x73, 0, 0, 0xcccc, 0xcccc]),
    ("SectionA section1", 3, 1, &[0x6e, 0, 0, 0xcc, 0xcc]),
    ("SectionA nosuch", 3, 0, &[0, 0, 0xcc, 0xcc, 0xcc]),
    ("StringA section1 NULL", 3, 1, &[0x6e, 0, 0, 0xcc, 0xcc]),
    ("SectionNamesA", 3, 1, &[0x73, 0, 0, 0xcc, 0xcc]),
];

#[test]
fn private_profile_getters_cut_at_nsize_2_and_3() {
    in_own_process(
        concat!(
            module_path!(),
            "::private_profile_getters_cut_at_nsize_2_and_3"
        ),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-cut23");
            init_state(0x40_0000, 0..0);
            cut_setup(&mut ctx, &dir);
            for size in [2u32, 3] {
                let got = cut_calls(&mut ctx, size);
                for (name, n, ret, units) in CUTS.iter().filter(|c| c.1 == size) {
                    let (_, r, u) = got.iter().find(|g| g.0 == *name).unwrap();
                    assert_eq!((*r, u.as_slice()), (*ret, *units), "{name} {n}");
                }
            }
        },
    );
}

fn get_w(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u16> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i))
        .collect()
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

// The W getters and WritePrivateProfileStringW on Wine's test_profile_sections content, values
// recorded under Wine 12 by deusex-web tools/wineprobe/kernel32_profile_w.c (.wine.txt), and
// GetPrivateProfileStringW with an empty key: Wine's dlls/kernel32/tests/profile.c
// test_profile_string 169-171. (Its 161-165, an empty section name, are todo_wine: Windows
// reads the "[]" section, Wine and this port the lines before the first header; not checked.)
#[test]
fn private_profile_w_exports_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_w_exports_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-w");
            init_state(0x40_0000, 0..0);
            cut_setup(&mut ctx, &dir);
            let (s1, file, def) = (SECTION + 0x40, FILE + 0x40, DEF + 0x40);
            let fill = |ctx: &mut runtime::Context| put(ctx, BUF, &[0xcc; 0x200]);
            fill(&mut ctx);
            assert_eq!(GetPrivateProfileSectionW(&mut ctx, s1, BUF, 100, file), 35);
            let mut want = w("name1=val1\0name2=\0name3\0name4=val4\0\0");
            want.extend([0xcccc, 0xcccc]);
            assert_eq!(get_w(&ctx, BUF, 38), want);
            put_w(&mut ctx, KEY + 0x40, "section2");
            set_last_error(0xdead_beef);
            assert_eq!(
                GetPrivateProfileSectionW(&mut ctx, KEY + 0x40, BUF, 100, file),
                0
            );
            assert_eq!(get_last_error(), 0);
            put_w(&mut ctx, KEY + 0x40, "NaMe4");
            fill(&mut ctx);
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, s1, KEY + 0x40, def, BUF, 100, file),
                4
            );
            assert_eq!(get_w(&ctx, BUF, 6), w("val4\0\u{cccc}"));
            put_w(&mut ctx, KEY + 0x40, "none");
            put_w(&mut ctx, VAL, "def  ");
            fill(&mut ctx);
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, s1, KEY + 0x40, VAL, BUF, 100, file),
                3
            );
            assert_eq!(get_w(&ctx, BUF, 5), w("def\0\u{cccc}"));
            fill(&mut ctx);
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, s1, 0, def, BUF, 100, file),
                18
            );
            assert_eq!(get_w(&ctx, BUF, 20), w("name1\0name2\0name4\0\0\u{cccc}"));
            fill(&mut ctx);
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, 0, 0, def, BUF, 100, file),
                27
            );
            assert_eq!(
                get_w(&ctx, BUF, 29),
                w("section1\0section2\0section3\0\0\u{cccc}")
            );
            // Cut: the last string short, two NULs, nSize - 2.
            fill(&mut ctx);
            assert_eq!(GetPrivateProfileSectionW(&mut ctx, s1, BUF, 24, file), 22);
            assert_eq!(
                get_w(&ctx, BUF, 26),
                w("name1=val1\0name2=\0name\0\0\u{cccc}\u{cccc}")
            );
            fill(&mut ctx);
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, s1, 0, def, BUF, 16, file),
                14
            );
            assert_eq!(
                get_w(&ctx, BUF, 18),
                w("name1\0name2\0na\0\0\u{cccc}\u{cccc}")
            );
            // WritePrivateProfileStringW: the key at the end of its section.
            put_w(&mut ctx, KEY + 0x40, "name9");
            put_w(&mut ctx, VAL, "v9");
            assert!(WritePrivateProfileStringW(
                &mut ctx,
                s1,
                KEY + 0x40,
                VAL,
                file
            ));
            assert_eq!(
                std::fs::read(dir.join("testwine4.ini")).unwrap(),
                b"[section1]\r\nname1=val1\r\nname2=\r\nname3\r\nname4=val4\r\nname9=v9\r\n[section2]\r\n[section3]\r\n=val5\r\n"
            );
            // GetPrivateProfileIntW.
            std::fs::write(
                dir.join("probe_int.ini"),
                b"[s]\r\na=-1\r\nb=\"5\"\r\nc=123456789012345678901234567891\r\nd=\r\ne=0x1F\r\n",
            )
            .unwrap();
            put_w(&mut ctx, FILE2, ".\\probe_int.ini");
            put_w(&mut ctx, SECT2, "s");
            for (key, want) in [
                ("a", u32::MAX),
                ("b", 5),
                ("c", 1849262357),
                ("d", 9),
                ("e", 31),
                ("none", 9),
            ] {
                put_w(&mut ctx, KEY + 0x40, key);
                assert_eq!(
                    GetPrivateProfileIntW(&mut ctx, SECT2, KEY + 0x40, 9, FILE2) as u32,
                    want,
                    "{key}"
                );
            }
            // test_profile_string 169-171: an empty key names the "=val_no_key" line.
            std::fs::write(
                dir.join("testwine2.ini"),
                b"\r\nkey=val_no_section\r\n[]\r\nkey=val_e_section\r\n[s]\r\n=val_no_key\r\n[t]\r\n\0",
            )
            .unwrap();
            put_w(&mut ctx, FILE2, ".\\testwine2.ini");
            put_w(&mut ctx, KEY + 0x40, "");
            put_w(&mut ctx, VAL, "");
            assert_eq!(
                GetPrivateProfileStringW(&mut ctx, SECT2, KEY + 0x40, VAL, BUF, 100, FILE2),
                10
            );
            assert_eq!(get_w(&ctx, BUF, 11), w("val_no_key\0"));
        },
    );
}

// WritePrivateProfileSectionA/W on a plain .ini (the section's keys replaced; a line without
// '=' dropped; a new section appended; a NULL list deletes the section): values recorded under
// Wine 12 by deusex-web tools/wineprobe/kernel32_profile_w.c (.wine.txt).
#[test]
fn private_profile_write_section_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_write_section_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-wsect");
            init_state(0x40_0000, 0..0);
            let ini = dir.join("probe_ws.ini");
            std::fs::write(
                &ini,
                b"[section1]\r\nname4=value4\r\nname5=value5\r\n[s2]\r\nx=1\r\n",
            )
            .unwrap();
            put(&mut ctx, FILE, b".\\probe_ws.ini\0");
            put_w(&mut ctx, FILE + 0x40, ".\\probe_ws.ini");
            put(&mut ctx, SECTION, b"section1\0");
            put(&mut ctx, DATA, b"name4=four\0name6=six\0\0");
            assert!(WritePrivateProfileSectionA(&mut ctx, SECTION, DATA, FILE));
            assert_eq!(
                std::fs::read(&ini).unwrap(),
                b"[section1]\r\nname4=four\r\nname6=six\r\n[s2]\r\nx=1\r\n"
            );
            put_w(&mut ctx, SECTION + 0x40, "s2");
            put_w(&mut ctx, DATA, "y=2\0z\0");
            assert!(WritePrivateProfileSectionW(
                &mut ctx,
                SECTION + 0x40,
                DATA,
                FILE + 0x40
            ));
            assert_eq!(
                std::fs::read(&ini).unwrap(),
                b"[section1]\r\nname4=four\r\nname6=six\r\n[s2]\r\ny=2\r\n"
            );
            put_w(&mut ctx, SECTION + 0x40, "new");
            put_w(&mut ctx, DATA, "k=v\0");
            assert!(WritePrivateProfileSectionW(
                &mut ctx,
                SECTION + 0x40,
                DATA,
                FILE + 0x40
            ));
            assert_eq!(
                std::fs::read(&ini).unwrap(),
                b"[section1]\r\nname4=four\r\nname6=six\r\n[s2]\r\ny=2\r\n[new]\r\nk=v\r\n"
            );
            assert!(WritePrivateProfileSectionA(&mut ctx, SECTION, 0, FILE));
            assert_eq!(
                std::fs::read(&ini).unwrap(),
                b"[s2]\r\ny=2\r\n[new]\r\nk=v\r\n"
            );
        },
    );
}

// UTF-16 LE and BE files with a BOM (read through A and W; a write keeps the encoding and its
// BOM): values recorded under Wine 12 by deusex-web tools/wineprobe/kernel32_profile_w.c.
#[test]
fn private_profile_utf16_files_as_windows() {
    in_own_process(
        concat!(module_path!(), "::private_profile_utf16_files_as_windows"),
        || {
            let mut ctx = context();
            let dir = super::test_tmpdir::fresh_dir("winapi-k32profile-utf16");
            init_state(0x40_0000, 0..0);
            let text = w("[s]\r\nkey=v\u{e9}\r\n");
            let after = w("[s]\r\nkey=v\u{e9}\r\nk2=w\u{fc}\r\n");
            put(&mut ctx, SECTION, b"s\0");
            put_w(&mut ctx, SECTION + 0x40, "s");
            put(&mut ctx, KEY, b"key\0");
            put_w(&mut ctx, KEY + 0x40, "key");
            put(&mut ctx, DEF, b"def\0");
            put_w(&mut ctx, DEF + 0x40, "def");
            put_w(&mut ctx, KEY2, "k2");
            put_w(&mut ctx, VAL, "w\u{fc}");
            for (name, bom, be) in [
                ("probe_le.ini", [0xff, 0xfe], false),
                ("probe_be.ini", [0xfe, 0xff], true),
            ] {
                let enc = |units: &[u16]| -> Vec<u8> {
                    let mut out = bom.to_vec();
                    for u in units {
                        out.extend(if be { u.to_be_bytes() } else { u.to_le_bytes() });
                    }
                    out
                };
                std::fs::write(dir.join(name), enc(&text)).unwrap();
                put(&mut ctx, FILE, format!(".\\{name}\0").as_bytes());
                put_w(&mut ctx, FILE + 0x40, &format!(".\\{name}"));
                put(&mut ctx, BUF, &[0xcc; 0x20]);
                assert_eq!(
                    GetPrivateProfileStringW(
                        &mut ctx,
                        SECTION + 0x40,
                        KEY + 0x40,
                        DEF + 0x40,
                        BUF,
                        100,
                        FILE + 0x40
                    ),
                    2,
                    "{name}"
                );
                assert_eq!(get_w(&ctx, BUF, 4), [0x76, 0xe9, 0, 0xcccc], "{name}");
                put(&mut ctx, BUF, &[0xcc; 0x20]);
                assert_eq!(
                    GetPrivateProfileStringA(&mut ctx, SECTION, KEY, DEF, BUF, 100, FILE),
                    2,
                    "{name}"
                );
                assert_eq!(get(&ctx, BUF, 4), [0x76, 0xe9, 0, 0xcc], "{name}");
                assert!(WritePrivateProfileStringW(
                    &mut ctx,
                    SECTION + 0x40,
                    KEY2,
                    VAL,
                    FILE + 0x40
                ));
                assert_eq!(
                    std::fs::read(dir.join(name)).unwrap(),
                    enc(&after),
                    "{name}"
                );
            }
        },
    );
}
