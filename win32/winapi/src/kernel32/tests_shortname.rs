//! 8.3 short names (GetShortPathName returned the long names, so Wine's path.c
//! test_SplitShortPathA failed at 233 "GetShortPathNAmeA did not return an 8.3 path" and 245).
//! Expected values: Microsoft's rule (KB 142982: "This is a really long filename.123.456.789.txt"
//! is THISIS~1.TXT; spaces and all periods but the last dropped, six characters, ~1, the first
//! three of the extension; a taken name moves to ~2), and Wine's path.c 590-875 (test1..test4:
//! an 8.3 component kept as given, "Long Directory" and "Long File test.path" made 8.3 with the
//! extension PAT; GetLongPathNameA of the short path gives the long one back; a relative
//! "Long Directory" stays relative).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const NAME: u32 = 0x2000;
const OUT: u32 = 0x2400;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn short_path(ctx: &mut runtime::Context, long: &str) -> String {
    put_a(ctx, NAME, long);
    let n = GetShortPathNameA(ctx, NAME, OUT, 260);
    assert!(n > 0 && n < 260, "GetShortPathNameA({long}) = {n}");
    ctx.memory.read_str(OUT).to_string()
}

fn long_path_of(ctx: &mut runtime::Context, short: &str) -> String {
    put_a(ctx, NAME, short);
    let n = GetLongPathNameA(ctx, NAME, OUT, 260);
    assert!(n > 0 && n < 260, "GetLongPathNameA({short}) = {n}");
    ctx.memory.read_str(OUT).to_string()
}

#[test]
fn short_names_follow_the_documented_rule() {
    let sn = |names: &[&str], long: &str| super::shortname::short_name(names, long);
    // KB 142982's example.
    let kb = "This is a really long filename.123.456.789.txt";
    assert_eq!(sn(&[kb], kb).as_deref(), Some("THISIS~1.TXT"));
    // path.c's names; an 8.3 name has none (GetShortPathName keeps it).
    let dir = [
        "Long Directory",
        "Long File test.path",
        "pathtest.pth",
        "shortdir",
    ];
    assert_eq!(sn(&dir, "Long Directory").as_deref(), Some("LONGDI~1"));
    assert_eq!(
        sn(&dir, "Long File test.path").as_deref(),
        Some("LONGFI~1.PAT")
    );
    assert_eq!(sn(&dir, "pathtest.pth"), None);
    // Colliding names count up in name order, skipping a real 8.3 name already taken.
    let clash = ["Long File B.txt", "LONGFI~1.TXT", "Long File A.txt"];
    assert_eq!(
        sn(&clash, "Long File A.txt").as_deref(),
        Some("LONGFI~2.TXT")
    );
    assert_eq!(
        sn(&clash, "Long File B.txt").as_deref(),
        Some("LONGFI~3.TXT")
    );
    // Leading periods go; characters 8.3 names forbid become '_'.
    assert_eq!(sn(&[".profile"], ".profile").as_deref(), Some("PROFIL~1"));
    assert_eq!(
        sn(&["a+b=c[1].txt"], "a+b=c[1].txt").as_deref(),
        Some("A_B_C_~1.TXT")
    );
    // And back: a short name names its entry, ignoring case; a long name isn't one.
    let back = |short: &str| super::shortname::long_name(&dir, short);
    assert_eq!(back("longdi~1").as_deref(), Some("Long Directory"));
    assert_eq!(back("LONGFI~1.PAT").as_deref(), Some("Long File test.path"));
    assert_eq!(back("LONGDI~2"), None);
    assert_eq!(back("Long Directory"), None);
}

#[test]
fn short_paths_round_trip_and_open() {
    in_own_process(
        concat!(module_path!(), "::short_paths_round_trip_and_open"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32short");
            std::fs::create_dir_all(dir.join("Long Directory")).unwrap();
            std::fs::create_dir_all(dir.join("shortdir")).unwrap();
            std::fs::write(dir.join("Long Directory/Long File test.path"), b"x").unwrap();
            std::fs::write(dir.join("shortdir/Long File test.path"), b"y").unwrap();

            // path.c 866-869: relative, 8.3, and back to the long name.
            assert_eq!(short_path(&mut ctx, "Long Directory"), "LONGDI~1");
            assert_eq!(long_path_of(&mut ctx, "LONGDI~1"), "Long Directory");
            // test2 / test4: every component 8.3, the extension PAT; an 8.3 one kept as given.
            let s = short_path(&mut ctx, "shortdir\\Long File test.path");
            assert_eq!(s, "shortdir\\LONGFI~1.PAT");
            let s = short_path(&mut ctx, "Long Directory\\Long File test.path");
            assert_eq!(s, "LONGDI~1\\LONGFI~1.PAT");
            // GetShortPathName of a path already short keeps it (test_ValidPathA's fullpathshort).
            assert_eq!(short_path(&mut ctx, &s), s);
            assert_eq!(
                long_path_of(&mut ctx, &s),
                "Long Directory\\Long File test.path"
            );

            // The short path opens the file: attributes, the host path opens resolve to, and
            // FindFirstFile of a short name lists the long entry.
            put_a(&mut ctx, NAME, &s);
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(NAME)), 0xffff_ffff);
            assert_eq!(
                std::fs::read(super::file::resolve_path(&s)).unwrap(),
                b"x".to_vec()
            );
            let found = super::file::find_entries("LONGDI~1");
            assert_eq!(found.len(), 1);
            assert_eq!(
                found.first().map(|e| e.name.as_str()),
                Some("Long Directory")
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
