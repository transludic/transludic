//! Atom tables as Wine's kernel32 atom tests check them (ported from Wine's
//! dlls/kernel32/tests/atom.c: test_add_atom, test_get_atom_name, test_error_handling,
//! test_local_add_atom, test_local_get_atom_name, test_local_error_handling). Expected values
//! are those tests' (Windows' behaviour). A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/atom.c (test expectations)

use super::*;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const DEADBEEF: u32 = 0xdead_beef;
/// Strings live above 64 KB, so their pointers aren't MAKEINTATOM values.
const S: u32 = 0x1_0000;
const BUF: u32 = 0x2_0000;

fn ctx() -> Context {
    context_with(0x4_0000)
}

fn put_a(ctx: &mut Context, at: u32, s: &[u8]) -> u32 {
    let mut v = s.to_vec();
    v.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &v));
    at
}

fn put_w(ctx: &mut Context, at: u32, s: &str) -> u32 {
    let mut v: Vec<u8> = s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    v.extend([0, 0]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &v));
    at
}

fn fill(ctx: &mut Context, n: usize, byte: u8) {
    assert!(crate::guest::fill(&mut ctx.memory, BUF, n, byte));
}

fn bytes(ctx: &Context, n: usize) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, BUF, n).unwrap().to_vec()
}

fn units(ctx: &Context, n: usize) -> Vec<u16> {
    bytes(ctx, n * 2)
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect()
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// "abcdefghij" repeated to `n` characters (the tests' do_initA/do_initW).
fn pattern(n: usize) -> String {
    "abcdefghij".chars().cycle().take(n).collect()
}

fn err() -> u32 {
    last_error()
}

fn set_err(e: u32) {
    set_last_error(e);
}

/// atom.c test_add_atom 79-131: the W forms share the A forms' table, find names
/// case-insensitively and leave the last error alone; integral atoms are themselves from 1 to
/// 0xBFFF and refused from 0xC000; MAKEINTATOM(0) is 0 with no error.
#[test]
fn global_w_forms_share_the_table() {
    in_own_process(
        concat!(module_path!(), "::global_w_forms_share_the_table"),
        || {
            let mut ctx = ctx();
            let p = put_a(&mut ctx, S, b"foobar");
            set_err(DEADBEEF);
            let atom = GlobalAddAtomA(&mut ctx, p);
            assert!(atom >= 0xc000);
            assert_eq!(err(), DEADBEEF);
            let p = put_w(&mut ctx, S, "foobar");
            set_err(DEADBEEF);
            assert_eq!(GlobalAddAtomW(&mut ctx, p), atom);
            assert_eq!(err(), DEADBEEF);
            assert_eq!(GlobalFindAtomW(&mut ctx, p), atom);
            let p = put_w(&mut ctx, S, "FOOBAR");
            assert_eq!(GlobalFindAtomW(&mut ctx, p), atom);
            let p = put_w(&mut ctx, S, "_foobar");
            assert_eq!(GlobalFindAtomW(&mut ctx, p), 0);
            assert_eq!(err(), 2); // ERROR_FILE_NOT_FOUND
            set_err(DEADBEEF);
            assert_eq!(GlobalAddAtomW(&mut ctx, 0), 0);
            assert_eq!(err(), DEADBEEF);
            for i in [1u32, 0x1234, 0xbfff] {
                set_err(DEADBEEF);
                assert_eq!(GlobalAddAtomW(&mut ctx, i), i as u16);
                assert_eq!(err(), DEADBEEF);
            }
            for i in [0xc000u32, 0xffff] {
                assert_eq!(GlobalAddAtomW(&mut ctx, i), 0);
                assert_eq!(err(), 87);
            }
        },
    );
}

/// atom.c test_get_atom_name 141-214: GlobalGetAtomNameA/W of a string atom and of integral
/// atoms ("#n"), with buffers of 10, 6, 2, 1 and 0.
#[test]
fn global_get_atom_name() {
    in_own_process(concat!(module_path!(), "::global_get_atom_name"), || {
        let mut ctx = ctx();
        let p = put_a(&mut ctx, S, b"foobar");
        let atom = GlobalAddAtomA(&mut ctx, p);

        fill(&mut ctx, 10, b'.');
        assert_eq!(GlobalGetAtomNameA(&mut ctx, atom, BUF, 10), 6);
        assert_eq!(bytes(&ctx, 10), b"foobar\0...");

        fill(&mut ctx, 20, b'.');
        set_err(DEADBEEF);
        assert_eq!(GlobalGetAtomNameW(&mut ctx, atom, BUF, 10), 6);
        assert_eq!(err(), DEADBEEF);
        let mut want = w("foobar");
        want.push(0);
        want.extend([0x2e2e; 3]);
        assert_eq!(units(&ctx, 10), want);

        fill(&mut ctx, 20, b'.');
        assert_eq!(GlobalGetAtomNameA(&mut ctx, atom, BUF, 0), 0);
        assert_eq!(GlobalGetAtomNameW(&mut ctx, atom, BUF, 0), 0);
        assert_eq!(bytes(&ctx, 20), [b'.'; 20]);

        // Integral atoms: "#n"; a 2-byte buffer is too small.
        for i in [1u16, 42, 0xbfff] {
            fill(&mut ctx, 10, b'a');
            let len = GlobalGetAtomNameA(&mut ctx, i, BUF, 10) as usize;
            let s = format!("#{i}");
            assert_eq!(len, s.len());
            assert_eq!(
                &bytes(&ctx, len + 2)[..len + 1],
                format!("{s}\0").as_bytes()
            );
            set_err(DEADBEEF);
            assert_eq!(GlobalGetAtomNameA(&mut ctx, i, BUF, 2), 0);
            assert_eq!(err(), 234); // ERROR_MORE_DATA
        }
        assert_eq!(GlobalGetAtomNameA(&mut ctx, 0, BUF, 10), 0);

        // A 6-byte buffer: cut short, 0, ERROR_MORE_DATA.
        fill(&mut ctx, 10, b'.');
        assert_eq!(GlobalGetAtomNameA(&mut ctx, atom, BUF, 6), 0);
        assert_eq!(bytes(&ctx, 10), b"fooba\0....");

        // W with exactly the name's length: the name, unterminated, not an error.
        fill(&mut ctx, 20, b'.');
        set_err(DEADBEEF);
        assert_eq!(GlobalGetAtomNameW(&mut ctx, atom, BUF, 6), 6);
        assert_eq!(err(), DEADBEEF);
        let mut want = w("foobar");
        want.extend([0x2e2e; 4]);
        assert_eq!(units(&ctx, 10), want);

        // W integral atoms; a 1-unit buffer gets one unit, ERROR_MORE_DATA, 1; atom 0 is
        // ERROR_INVALID_PARAMETER.
        for i in [1u16, 42, 0xbfff] {
            fill(&mut ctx, 20, b'a');
            let len = GlobalGetAtomNameW(&mut ctx, i, BUF, 10) as usize;
            let mut s = w(&format!("#{i}"));
            assert_eq!(len, s.len());
            s.push(0);
            assert_eq!(units(&ctx, len + 1), s);
            fill(&mut ctx, 20, b'.');
            assert_eq!(GlobalGetAtomNameW(&mut ctx, i, BUF, 1), 1);
            assert_eq!(err(), 234);
            assert_eq!(units(&ctx, 2)[1], 0x2e2e);
        }
        set_err(DEADBEEF);
        assert_eq!(GlobalGetAtomNameW(&mut ctx, 0, BUF, 1), 0);
        assert_eq!(err(), 87);
    });
}

/// atom.c test_get_atom_name 216-297: 255 characters is the longest name, A or W; reading it
/// into 10 bytes is 0 and ERROR_MORE_DATA (A) or 10 unterminated units (W); 256 is refused.
#[test]
fn global_name_limits() {
    in_own_process(concat!(module_path!(), "::global_name_limits"), || {
        let mut ctx = ctx();
        let long = pattern(255);
        let p = put_a(&mut ctx, S, long.as_bytes());
        let atom = GlobalAddAtomA(&mut ctx, p);
        assert_ne!(atom, 0);
        assert_eq!(GlobalGetAtomNameA(&mut ctx, atom, BUF, 257), 255);
        assert_eq!(bytes(&ctx, 256), format!("{long}\0").as_bytes());
        fill(&mut ctx, 257, b'.');
        set_err(DEADBEEF);
        assert_eq!(GlobalGetAtomNameA(&mut ctx, atom, BUF, 10), 0);
        assert_eq!(err(), 234);
        assert_eq!(bytes(&ctx, 11), b"abcdefghi\0.");
        let p = put_a(&mut ctx, S, pattern(256).as_bytes());
        assert_eq!(GlobalAddAtomA(&mut ctx, p), 0);

        let p = put_w(&mut ctx, S, &long);
        let atom = GlobalAddAtomW(&mut ctx, p);
        assert_ne!(atom, 0);
        assert_eq!(GlobalGetAtomNameW(&mut ctx, atom, BUF, 257), 255);
        let mut want = w(&long);
        want.push(0);
        assert_eq!(units(&ctx, 256), want);
        fill(&mut ctx, 600, b'.');
        assert_eq!(GlobalGetAtomNameW(&mut ctx, atom, BUF, 10), 10);
        let mut want = w(&long[..10]);
        want.push(0x2e2e);
        assert_eq!(units(&ctx, 11), want);
        let p = put_w(&mut ctx, S, &pattern(256));
        assert_eq!(GlobalAddAtomW(&mut ctx, p), 0);
        assert_eq!(err(), 87);
        // test_error_handling: neither form finds a name too long to be one.
        let p = put_a(&mut ctx, S, &[b'a'; 256]);
        assert_eq!(GlobalFindAtomA(&mut ctx, p), 0);
        let p = put_w(&mut ctx, S, &"b".repeat(256));
        assert_eq!(GlobalAddAtomW(&mut ctx, p), 0);
        assert_eq!(GlobalFindAtomW(&mut ctx, p), 0);
    });
}

/// atom.c test_local_add_atom 320-386: the local table, A and W, as the global one; it is a
/// table of its own (a global atom's name isn't found in it).
#[test]
fn local_add_and_find() {
    in_own_process(concat!(module_path!(), "::local_add_and_find"), || {
        let mut ctx = ctx();
        let p = put_a(&mut ctx, S, b"localonly");
        let g = GlobalAddAtomA(&mut ctx, p);
        assert_ne!(g, 0);
        assert_eq!(FindAtomA(&mut ctx, p), 0);
        assert_eq!(err(), 2);

        let p = put_a(&mut ctx, S, b"foobar");
        set_err(DEADBEEF);
        let atom = AddAtomA(&mut ctx, p);
        assert!(atom >= 0xc000);
        assert_eq!(err(), DEADBEEF);
        assert_eq!(FindAtomA(&mut ctx, p), atom);
        let p = put_a(&mut ctx, S, b"FOOBAR");
        assert_eq!(FindAtomA(&mut ctx, p), atom);
        let p = put_a(&mut ctx, S, b"_foobar");
        assert_eq!(FindAtomA(&mut ctx, p), 0);
        let p = put_w(&mut ctx, S, "foobar");
        set_err(DEADBEEF);
        assert_eq!(AddAtomW(&mut ctx, p), atom);
        assert_eq!(err(), DEADBEEF);
        assert_eq!(FindAtomW(&mut ctx, p), atom);
        let p = put_w(&mut ctx, S, "FOOBAR");
        assert_eq!(FindAtomW(&mut ctx, p), atom);
        let p = put_w(&mut ctx, S, "_foobar");
        assert_eq!(FindAtomW(&mut ctx, p), 0);

        set_err(DEADBEEF);
        assert_eq!(AddAtomA(&mut ctx, 0), 0);
        assert_eq!(AddAtomW(&mut ctx, 0), 0);
        assert_eq!(err(), DEADBEEF);
        for i in [1u32, 0xbfff] {
            set_err(DEADBEEF);
            assert_eq!(AddAtomA(&mut ctx, i), i as u16);
            assert_eq!(AddAtomW(&mut ctx, i), i as u16);
            assert_eq!(err(), DEADBEEF);
        }
        for i in [0xc000u32, 0xffff] {
            assert_eq!(AddAtomA(&mut ctx, i), 0);
            assert_eq!(AddAtomW(&mut ctx, i), 0);
        }
        // test_local_error_handling: 256 characters is too long to add or find.
        let p = put_a(&mut ctx, S, &[b'a'; 256]);
        assert_eq!(AddAtomA(&mut ctx, p), 0);
        assert_eq!(FindAtomA(&mut ctx, p), 0);
        let p = put_w(&mut ctx, S, &"b".repeat(256));
        assert_eq!(AddAtomW(&mut ctx, p), 0);
        assert_eq!(FindAtomW(&mut ctx, p), 0);
        // Deleting: one reference each; then gone.
        assert_eq!(DeleteAtom(&mut ctx, atom), 0); // the A add
        assert_eq!(DeleteAtom(&mut ctx, atom), 0); // the W add
        assert_eq!(DeleteAtom(&mut ctx, atom), atom);
        assert_eq!(err(), 6);
        assert!(InitAtomTable(&mut ctx, 37));
    });
}

/// atom.c test_local_get_atom_name 388-555: GetAtomNameA/W cut a long name short silently
/// (the A form says ERROR_MORE_DATA but returns what it copied); a 1-unit buffer is 0.
#[test]
fn local_get_atom_name() {
    in_own_process(concat!(module_path!(), "::local_get_atom_name"), || {
        let mut ctx = ctx();
        let p = put_a(&mut ctx, S, b"foobar");
        let atom = AddAtomA(&mut ctx, p);

        fill(&mut ctx, 10, b'.');
        assert_eq!(GetAtomNameA(&mut ctx, atom, BUF, 10), 6);
        assert_eq!(bytes(&ctx, 10), b"foobar\0...");
        fill(&mut ctx, 20, b'.');
        set_err(DEADBEEF);
        assert_eq!(GetAtomNameW(&mut ctx, atom, BUF, 10), 6);
        assert_eq!(err(), DEADBEEF);

        fill(&mut ctx, 10, b'.');
        assert_eq!(GetAtomNameA(&mut ctx, atom, BUF, 6), 5);
        assert_eq!(bytes(&ctx, 10), b"fooba\0....");
        fill(&mut ctx, 20, b'.');
        set_err(DEADBEEF);
        assert_eq!(GetAtomNameW(&mut ctx, atom, BUF, 6), 5);
        assert_eq!(err(), DEADBEEF);
        let mut want = w("fooba");
        want.push(0);
        want.extend([0x2e2e; 4]);
        assert_eq!(units(&ctx, 10), want);

        fill(&mut ctx, 20, b'.');
        assert_eq!(GetAtomNameA(&mut ctx, atom, BUF, 0), 0);
        assert_eq!(GetAtomNameW(&mut ctx, atom, BUF, 0), 0);
        assert_eq!(bytes(&ctx, 20), [b'.'; 20]);

        for i in [1u16, 42, 0xbfff] {
            fill(&mut ctx, 10, b'a');
            let len = GetAtomNameA(&mut ctx, i, BUF, 10) as usize;
            assert_eq!(&bytes(&ctx, len + 1), format!("#{i}\0").as_bytes());
            assert_eq!(GetAtomNameA(&mut ctx, i, BUF, 1), 0);
            assert!(matches!(err(), 122 | 234));
            assert_eq!(GetAtomNameW(&mut ctx, i, BUF, 10) as usize, len);
            assert_eq!(GetAtomNameW(&mut ctx, i, BUF, 1), 0);
            assert!(matches!(err(), 122 | 234));
        }
        assert_eq!(GetAtomNameA(&mut ctx, 0, BUF, 1), 0);
        assert!(matches!(err(), 87 | 234));
        assert_eq!(GetAtomNameW(&mut ctx, 0, BUF, 1), 0);
        assert!(matches!(err(), 87 | 234));

        let long = pattern(255);
        let p = put_a(&mut ctx, S, long.as_bytes());
        let atom = AddAtomA(&mut ctx, p);
        assert_ne!(atom, 0);
        assert_eq!(GetAtomNameA(&mut ctx, atom, BUF, 257), 255);
        fill(&mut ctx, 257, b'.');
        assert_eq!(GetAtomNameA(&mut ctx, atom, BUF, 10), 9);
        assert_eq!(bytes(&ctx, 11), b"abcdefghi\0.");
        let p = put_a(&mut ctx, S, pattern(256).as_bytes());
        assert_eq!(AddAtomA(&mut ctx, p), 0);
        assert!(matches!(err(), 87 | 234));

        let p = put_w(&mut ctx, S, &long);
        assert_eq!(AddAtomW(&mut ctx, p), atom);
        assert_eq!(GetAtomNameW(&mut ctx, atom, BUF, 257), 255);
        fill(&mut ctx, 600, b'.');
        assert_eq!(GetAtomNameW(&mut ctx, atom, BUF, 10), 9);
        let mut want = w(&long[..9]);
        want.extend([0, 0x2e2e]);
        assert_eq!(units(&ctx, 11), want);
    });
}

/// is_integral_atom (dlls/ntdll/unix/sync.c): "#digits" names are integral atoms, and an empty
/// W name is ERROR_INVALID_NAME (STATUS_OBJECT_NAME_INVALID). Wine: GlobalAddAtomA converts
/// strlen(str) characters, so an empty A name is ERROR_INVALID_PARAMETER.
#[test]
fn integral_names_and_empty_names() {
    in_own_process(
        concat!(module_path!(), "::integral_names_and_empty_names"),
        || {
            let mut ctx = ctx();
            let p = put_w(&mut ctx, S, "#1234");
            assert_eq!(GlobalAddAtomW(&mut ctx, p), 1234);
            assert_eq!(AddAtomW(&mut ctx, p), 1234);
            let p = put_w(&mut ctx, S, "#49152");
            assert_eq!(GlobalAddAtomW(&mut ctx, p), 0);
            assert_eq!(err(), 87);
            let p = put_w(&mut ctx, S, "");
            assert_eq!(GlobalAddAtomW(&mut ctx, p), 0);
            assert_eq!(err(), 123);
            let p = put_a(&mut ctx, S, b"");
            assert_eq!(GlobalAddAtomA(&mut ctx, p), 0);
            assert_eq!(err(), 87);
            assert_eq!(AddAtomA(&mut ctx, p), 0);
            assert_eq!(err(), 123);
            // FindAtomW goes straight to RtlLookupAtomInAtomTable: MAKEINTATOM(0) is invalid.
            assert_eq!(FindAtomW(&mut ctx, 0), 0);
            assert_eq!(err(), 87);
        },
    );
}
