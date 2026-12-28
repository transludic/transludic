//! 64-bit modules (PE32+): parsing, relocations, import slots; 32-bit ones next to them.

use super::{Pe, parse_pe, rd32, rd64, relocate};

const RELOCS: u32 = 0x1100;
const RELOCS_STRIPPED: u16 = 1;

/// A module of one section at 0x1000 (0x200 bytes at file offset 0x200): an import table at
/// 0x1000 (one DLL, a function by name and one by ordinal), and relocations at RELOCS for a
/// pointer at 0x11c0.
fn module(wide: bool, relocs: bool, flags: u16) -> Vec<u8> {
    let mut f = vec![0u8; 0x400];
    let put = |f: &mut Vec<u8>, at: usize, b: &[u8]| f[at..at + b.len()].copy_from_slice(b);
    put(&mut f, 0, b"MZ");
    put(&mut f, 0x3c, &0x40u32.to_le_bytes());
    put(&mut f, 0x40, b"PE");
    let (machine, magic, opt_size) = if wide {
        (0x8664u16, 0x20bu16, 240u16)
    } else {
        (0x14c, 0x10b, 224)
    };
    put(&mut f, 0x44, &machine.to_le_bytes());
    put(&mut f, 0x46, &1u16.to_le_bytes());
    put(&mut f, 0x54, &opt_size.to_le_bytes());
    put(&mut f, 0x56, &(0x2102 | flags).to_le_bytes());
    let opt = 0x58;
    put(&mut f, opt, &magic.to_le_bytes());
    if wide {
        put(&mut f, opt + 24, &0x1_8000_0000u64.to_le_bytes());
    } else {
        put(&mut f, opt + 28, &0x1000_0000u32.to_le_bytes());
    }
    for (at, v) in [(32, 0x1000u32), (36, 0x200), (56, 0x2000), (60, 0x200)] {
        put(&mut f, opt + at, &v.to_le_bytes());
    }
    let count = opt + if wide { 108 } else { 92 };
    put(&mut f, count, &16u32.to_le_bytes());
    put(&mut f, count + 4 + 8, &0x1000u32.to_le_bytes());
    put(&mut f, count + 8 + 8, &40u32.to_le_bytes());
    if relocs {
        put(&mut f, count + 4 + 40, &RELOCS.to_le_bytes());
        put(&mut f, count + 8 + 40, &12u32.to_le_bytes());
    }
    let section = opt + opt_size as usize;
    put(&mut f, section, b".data");
    for (at, v) in [(8, 0x200u32), (12, 0x1000), (16, 0x200), (20, 0x200)] {
        put(&mut f, section + at, &v.to_le_bytes());
    }
    let at = |rva: u32| rva as usize - 0x1000 + 0x200;
    // IMAGE_IMPORT_DESCRIPTOR: OriginalFirstThunk, Name, FirstThunk.
    for (o, v) in [(0, 0x1040u32), (12, 0x10a0), (16, 0x1070)] {
        put(&mut f, at(0x1000) + o, &v.to_le_bytes());
    }
    for table in [0x1040, 0x1070] {
        if wide {
            put(&mut f, at(table), &0x10b0u64.to_le_bytes());
            put(&mut f, at(table) + 8, &(1u64 << 63 | 7).to_le_bytes());
        } else {
            put(&mut f, at(table), &0x10b0u32.to_le_bytes());
            put(&mut f, at(table) + 4, &(1u32 << 31 | 7).to_le_bytes());
        }
    }
    put(&mut f, at(0x10a0), b"some.dll");
    put(&mut f, at(0x10b2), b"Function");
    let entry = 0x1c0 | if wide { 10 << 12 } else { 3 << 12 };
    put(&mut f, at(RELOCS), &0x1000u32.to_le_bytes());
    put(&mut f, at(RELOCS) + 4, &12u32.to_le_bytes());
    put(&mut f, at(RELOCS) + 8, &(entry as u16).to_le_bytes());
    if wide {
        put(&mut f, at(0x11c0), &0x1_8000_1234u64.to_le_bytes());
    } else {
        put(&mut f, at(0x11c0), &0x1000_1234u32.to_le_bytes());
    }
    f
}

fn parse(wide: bool, relocs: bool, flags: u16) -> Pe {
    parse_pe("a.dll".into(), "a.dll".into(), &module(wide, relocs, flags)).unwrap()
}

#[test]
fn headers_and_import_slots() {
    let pe = parse(true, true, 0);
    assert!(pe.wide && pe.is_dll && !pe.fixed);
    assert_eq!(pe.preferred, 0x1_8000_0000);
    let slots: Vec<u32> = pe.imports.iter().map(|i| i.slot).collect();
    assert_eq!(slots, [0x1070, 0x1078]);
    let pe = parse(false, true, RELOCS_STRIPPED);
    assert!(!pe.wide && pe.fixed);
    assert_eq!(pe.preferred, 0x1000_0000);
    let slots: Vec<u32> = pe.imports.iter().map(|i| i.slot).collect();
    assert_eq!(slots, [0x1070, 0x1074]);
}

#[test]
fn relocated_pointers() {
    let mut pe = parse(true, true, 0);
    relocate(&mut pe, 0x0100_0000).unwrap();
    assert_eq!(rd64(&pe.image, 0x11c0), Ok(0x0100_1234));
    // The flag beside a table: the table counts, in a 32-bit module as before.
    for (wide, flags) in [
        (false, 0),
        (false, RELOCS_STRIPPED),
        (true, RELOCS_STRIPPED),
    ] {
        let mut pe = parse(wide, true, flags);
        relocate(&mut pe, 0x0100_0000).unwrap();
        assert_eq!(rd32(&pe.image, 0x11c0), Ok(0x0100_1234), "{wide} {flags}");
    }
}

/// Without a table: a 64-bit module that doesn't say RELOCS_STRIPPED runs anywhere.
#[test]
fn no_relocation_table() {
    let mut pe = parse(true, false, 0);
    relocate(&mut pe, 0x0100_0000).unwrap();
    assert_eq!(rd64(&pe.image, 0x11c0), Ok(0x1_8000_1234));
    for (wide, flags) in [
        (true, RELOCS_STRIPPED),
        (false, 0),
        (false, RELOCS_STRIPPED),
    ] {
        let err = relocate(&mut parse(wide, false, flags), 0x0100_0000);
        assert!(err.is_err(), "{wide} {flags}");
    }
}

/// A module cut anywhere is refused or parsed, never a panic.
#[test]
fn truncated_modules() {
    let whole = module(true, true, 0);
    for n in 0..whole.len() {
        if let Ok(mut pe) = parse_pe("a.dll".into(), "a.dll".into(), &whole[..n]) {
            let _ = relocate(&mut pe, 0x0100_0000);
        }
    }
}

/// The two tables name the same function at the same index, and it is at the same address for
/// 32-bit programs as it was.
#[cfg(feature = "x64")]
#[test]
fn builtin_tables() {
    assert_eq!(winapi::BUILTIN_TABLE64.len(), winapi::BUILTIN_TABLE.len());
    let none = winapi::BUILTIN_TABLE64.iter().filter(|e| e.is_none());
    assert!(none.count() < winapi::BUILTIN_TABLE.len() / 10);
    for i in [0, 1, winapi::BUILTIN_TABLE.len() - 1] {
        assert_eq!(super::builtin_at(i), super::BUILTIN_BASE + i as u32);
        assert_eq!(super::builtin_index(super::builtin_at(i)), Some(i));
    }
}
