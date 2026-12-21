//! FindFirstFile/FindNextFile's cAlternateFileName (issue 2509: it stayed empty while
//! GetShortPathName handed out 8.3 names, so the two disagreed about the same file). Expected
//! values: Microsoft's WIN32_FIND_DATA documentation (cAlternateFileName is the file's 8.3 name;
//! a name that is one already has none) and short names by Microsoft's rule as tests_shortname
//! pins them (KB 142982: "Long Directory" is LONGDI~1, a taken name moves to ~2); Wine's kernel32
//! tests file.c 3009-3041 (CHECK_LEVEL: FindExInfoBasic leaves cAlternateFileName empty, for
//! "." and ".." too) and dlls/kernelbase/file.c GetShortPathNameW, which takes FindFirstFileW's
//! cAlternateFileName, so the two agree.
// provenance: wine-data dlls/kernel32/tests/file.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const NAME: u32 = 0x2000;
const OUT: u32 = 0x2400;
const DATA: u32 = 0x3000;
/// WIN32_FIND_DATAA: cFileName at 44, cAlternateFileName at 304; WIN32_FIND_DATAW: cFileName at
/// 44, cAlternateFileName at 564 (include/minwinbase.h).
const ALT_A: u32 = 304;
const ALT_W: u32 = 564;
const FIND_EX_INFO_STANDARD: u32 = 0;
const FIND_EX_INFO_BASIC: u32 = 1;
/// More entries than any listing here has: a search that never ends fails the test.
const MAX_ENTRIES: usize = 64;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

fn read_w(ctx: &runtime::Context, addr: u32, max: u32) -> String {
    let units: Vec<u16> = (0..max)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn fill(ctx: &mut runtime::Context, byte: u8) {
    for i in 0..600 {
        ctx.memory.write::<u8>(DATA + i, byte);
    }
}

/// FindFirstFileA/FindNextFileA of `pattern`: each entry's (cFileName, cAlternateFileName).
fn listing_a(ctx: &mut runtime::Context, pattern: &str) -> Vec<(String, String)> {
    put_a(ctx, NAME, pattern);
    fill(ctx, 0x55);
    let h = FindFirstFileA(ctx, Ptr::new(NAME), Ptr::new(DATA));
    assert!(!h.is_invalid(), "FindFirstFileA({pattern})");
    let mut out = Vec::new();
    for _ in 0..MAX_ENTRIES {
        out.push((
            ctx.memory.read_str(DATA + 44).to_string(),
            ctx.memory.read_str(DATA + ALT_A).to_string(),
        ));
        fill(ctx, 0x55);
        if !FindNextFileA(ctx, h, Ptr::new(DATA)) {
            assert!(FindClose(ctx, h));
            return out;
        }
    }
    panic!("FindNextFileA never ended");
}

/// FindFirstFileW (`level` None) or FindFirstFileExW at `level`, then FindNextFileW: each
/// entry's (cFileName, cAlternateFileName).
fn listing_w(
    ctx: &mut runtime::Context,
    pattern: &str,
    level: Option<u32>,
) -> Vec<(String, String)> {
    put_w(ctx, NAME, pattern);
    fill(ctx, 0x55);
    let h = match level {
        None => FindFirstFileW(ctx, Ptr::new(NAME), Ptr::new(DATA)),
        Some(level) => FindFirstFileExW(ctx, Ptr::new(NAME), level, DATA, 0, 0, 0),
    };
    assert!(!h.is_invalid(), "FindFirstFileW({pattern}, {level:?})");
    let mut out = Vec::new();
    for _ in 0..MAX_ENTRIES {
        out.push((read_w(ctx, DATA + 44, 260), read_w(ctx, DATA + ALT_W, 14)));
        fill(ctx, 0x55);
        if !FindNextFileW(ctx, h, Ptr::new(DATA)) {
            assert!(FindClose(ctx, h));
            return out;
        }
    }
    panic!("FindNextFileW never ended");
}

fn short_path(ctx: &mut runtime::Context, long: &str) -> String {
    put_a(ctx, NAME, long);
    let n = GetShortPathNameA(ctx, NAME, OUT, 260);
    assert!(n > 0 && n < 260, "GetShortPathNameA({long}) = {n}");
    ctx.memory.read_str(OUT).to_string()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn find_data_carries_the_short_name() {
    in_own_process(
        concat!(module_path!(), "::find_data_carries_the_short_name"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32altname");
            let work = dir.join("work");
            std::fs::create_dir_all(work.join("Long Directory")).unwrap();
            std::fs::create_dir_all(work.join("shortdir")).unwrap();
            std::fs::write(work.join("Long File test.path"), b"x").unwrap();
            std::fs::write(work.join("a.txt"), b"x").unwrap();
            std::fs::write(work.join("Long Name A.dat"), b"x").unwrap();
            std::fs::write(work.join("Long Name B.dat"), b"x").unwrap();

            // Every entry in NTFS's order; a legal 8.3 name, "." and ".." have no short name.
            let want = pairs(&[
                (".", ""),
                ("..", ""),
                ("a.txt", ""),
                ("Long Directory", "LONGDI~1"),
                ("Long File test.path", "LONGFI~1.PAT"),
                ("Long Name A.dat", "LONGNA~1.DAT"),
                ("Long Name B.dat", "LONGNA~2.DAT"),
                ("shortdir", ""),
            ]);
            assert_eq!(listing_a(&mut ctx, "work\\*"), want);
            assert_eq!(listing_w(&mut ctx, "work\\*", None), want);
            assert_eq!(
                listing_w(&mut ctx, "work\\*", Some(FIND_EX_INFO_STANDARD)),
                want
            );
            // A search for one entry numbers it among the whole directory's.
            assert_eq!(
                listing_a(&mut ctx, "work\\Long Name B.dat"),
                pairs(&[("Long Name B.dat", "LONGNA~2.DAT")])
            );

            // GetShortPathName gives each the same short name.
            for (long, alt) in &want {
                if alt.is_empty() || long.starts_with('.') {
                    continue;
                }
                assert_eq!(
                    short_path(&mut ctx, &format!("work\\{long}")),
                    format!("work\\{alt}")
                );
            }

            // file.c 3009-3041 (CHECK_LEVEL): FindExInfoBasic has no cAlternateFileName.
            let basic = listing_w(&mut ctx, "work\\*", Some(FIND_EX_INFO_BASIC));
            let names: Vec<&str> = want.iter().map(|(n, _)| n.as_str()).collect();
            assert_eq!(
                basic.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
                names
            );
            assert!(basic.iter().all(|(_, alt)| alt.is_empty()), "{basic:?}");
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A directory of thousands of colliding names (a game's numbered data files) gives each its own
/// short name, numbered in name order (Microsoft's rule: a taken name moves to the next number),
/// once per listing: find_entries numbers every listing that has a long name in it.
#[test]
fn many_colliding_names_get_distinct_short_names() {
    let names: Vec<String> = (0..3000).map(|i| format!("Texture_{i:04}.dds")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let table = super::shortname::short_names(&refs);
    assert_eq!(table.len(), names.len());
    let distinct: std::collections::HashSet<&String> = table.values().collect();
    assert_eq!(distinct.len(), names.len());
    let get = |n: &str| table.get(n).map(String::as_str);
    assert_eq!(get("Texture_0000.dds"), Some("TEXTUR~1.DDS"));
    assert_eq!(get("Texture_0001.dds"), Some("TEXTUR~2.DDS"));
    assert_eq!(get("Texture_0009.dds"), Some("TEXTU~10.DDS"));
}
