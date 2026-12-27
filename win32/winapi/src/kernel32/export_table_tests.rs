//! `module_exports!`'s tables: every export is found and nothing else is, whatever their number;
//! rows that make no right table stop the compiler (here, called as functions, they panic), and
//! a wrong table gives no address.

use super::export_table::{ModuleExports, ends, names, names_len};

/// Names that begin with one another, an empty one, and one that isn't ASCII.
const ROWS: [(&str, u32); 7] = [
    ("", 1),
    ("A", 2),
    ("AB", 3),
    ("ABC", 4),
    ("B", 5),
    ("ordinal2", 6),
    ("\u{e9}", 7),
];

fn table(rows: &[(&'static str, u32)]) -> ModuleExports {
    let mut at = 0;
    let ends: Vec<(u32, u32)> = rows
        .iter()
        .map(|(name, addr)| {
            at += name.len() as u32;
            (at, *addr)
        })
        .collect();
    ModuleExports {
        dll: "test",
        names: String::leak(rows.iter().map(|(name, _)| *name).collect()),
        ends: Vec::leak(ends),
    }
}

/// What the compiler makes of rows is what `table` makes of them.
#[test]
fn constants_of_the_rows() {
    let made = crate::module_exports!("test", ROWS);
    let same = table(&ROWS);
    assert_eq!(names_len(&ROWS), made.names.len());
    assert_eq!((made.dll, made.names), (same.dll, same.names));
    assert_eq!(made.ends, same.ends);
    let none = crate::module_exports!("none", []);
    assert_eq!((none.names, none.ends.len()), ("", 0));
    assert_eq!(none.find(""), None);
}

/// Each name in tables of 0 to 7 exports, and the names that aren't in them.
#[test]
fn finds_each_export_and_no_other() {
    for n in 0..=ROWS.len() {
        let (rows, others) = ROWS.split_at(n);
        let t = table(rows);
        for (name, addr) in rows {
            assert_eq!(t.find(name), Some(*addr), "{name:?} of {n}");
        }
        for (name, _) in others {
            assert_eq!(t.find(name), None, "{name:?} of {n}");
        }
        for name in ["AA", "ABCD", "a", "ordinal", "ordinal20", "z"] {
            assert_eq!(t.find(name), None, "{name:?} of {n}");
        }
    }
}

/// A table whose offsets don't fit its names: a miss, never another export's address.
#[test]
fn a_wrong_table_finds_nothing() {
    for ends in [
        // Past the names' end, and running backwards.
        &[(9, 1)][..],
        &[(2, 1), (1, 2), (5, 3)][..],
    ] {
        let t = ModuleExports {
            dll: "test",
            names: "Sleep",
            ends,
        };
        assert_eq!(t.find("Sleep"), None, "{ends:?}");
    }
}

#[test]
#[should_panic(expected = "exports out of order")]
fn names_out_of_order_are_no_table() {
    names_len(&[("B", 1), ("A", 2)]);
}

#[test]
#[should_panic(expected = "exports out of order")]
fn a_name_twice_is_no_table() {
    names_len(&[("A", 1), ("A", 2)]);
}

#[test]
#[should_panic(expected = "longer than LEN")]
fn names_past_their_length_are_no_table() {
    names::<4>(&[("Beep", 1), ("Sleep", 2)]);
}

#[test]
#[should_panic(expected = "shorter than LEN")]
fn names_that_leave_a_gap_are_no_table() {
    names::<10>(&[("Beep", 1), ("Sleep", 2)]);
}

#[test]
#[should_panic(expected = "not the number of exports")]
fn more_exports_than_ends_are_no_table() {
    ends::<1>(&[("Beep", 1), ("Sleep", 2)]);
}

#[test]
#[should_panic(expected = "not the number of exports")]
fn fewer_exports_than_ends_are_no_table() {
    ends::<3>(&[("Beep", 1), ("Sleep", 2)]);
}
