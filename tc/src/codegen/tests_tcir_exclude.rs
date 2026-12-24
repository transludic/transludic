//! TC_IR_SKIP: the list's format, and which functions it holds back in Rust mode (those are
//! logged and counted as "excluded"; codegen's function loop asks `Selection::excludes`).

use super::tcir::{EXCLUDED, Selection, parse_list};
use std::collections::HashSet;

#[test]
fn skip_list_format() {
    let l =
        parse_list("# invalid IR, until tc is fixed\n13efb3e\n0x401000  # with 0x\n\n  00402000\n");
    assert_eq!(l, Ok(HashSet::from([0x13efb3e, 0x40_1000, 0x40_2000])));
    assert_eq!(parse_list(""), Ok(HashSet::new()));
    assert_eq!(parse_list("# only a comment\n\n"), Ok(HashSet::new()));
    // A line that isn't an address is an error that names it: a name such as the .ll file's
    // isn't taken for one, nor is an address over 32 bits cut short.
    let e = parse_list("401000\nt_402000\n").unwrap_err();
    assert!(e.starts_with("t_402000: "), "{e}");
    let e = parse_list("100000000").unwrap_err();
    assert!(e.starts_with("100000000: "), "{e}");
}

#[test]
fn skip_holds_back_only_what_tc_ir_picks() {
    let sel = |all: bool, list: &[u32], skip: &[u32]| Selection {
        all,
        list: list.iter().copied().collect(),
        skip: skip.iter().copied().collect(),
    };
    // TC_IR=all: every function is tried but the listed one, which is excluded.
    let s = sel(true, &[], &[0x2000]);
    assert!(s.wants(0x1000) && !s.excludes(0x1000));
    assert!(!s.wants(0x2000) && s.excludes(0x2000));
    // TC_IR=<file>: a function outside the file was never to be tried, so the skip list
    // doesn't exclude it (0x3000), and it isn't counted.
    let s = sel(false, &[0x1000, 0x2000], &[0x2000, 0x3000]);
    assert!(s.wants(0x1000) && !s.excludes(0x1000));
    assert!(!s.wants(0x2000) && s.excludes(0x2000));
    assert!(!s.wants(0x3000) && !s.excludes(0x3000));
    assert!(!s.wants(0x4000) && !s.excludes(0x4000));
    // No skip list: nothing is excluded.
    let s = sel(true, &[], &[]);
    assert!(s.wants(0x2000) && !s.excludes(0x2000));
    // The reason is one word: the summary's "stayed Rust" map and unlowered.txt's second
    // column carry it as written.
    assert!(!EXCLUDED.contains(char::is_whitespace));
}
