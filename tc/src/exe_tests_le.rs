//! load_le on malformed LE programs: errors, not panics (issue 900).

use super::load_le;
use crate::memory::Memory;
use exe::le::{LE, LEObject, flags};

fn le(objects: Vec<LEObject>, entry: (usize, u32), stack: (usize, u32)) -> LE {
    LE {
        stub_offset: 0,
        header_offset: 0,
        objects,
        entry,
        stack,
        fixups: Vec::new(),
    }
}

fn object(base: u32, flags: u32) -> LEObject {
    LEObject {
        base,
        size: 0x1000,
        flags,
        data: vec![0xc3],
    }
}

fn err(le: LE) -> anyhow::Error {
    match load_le(&mut Memory::default(), le) {
        Ok(_) => panic!("loaded"),
        Err(e) => e,
    }
}

#[test]
fn malformed_le_is_an_error() {
    // No executable object and no call/jmp fixup: no code.
    let e = err(le(vec![object(0x10000, flags::READABLE)], (0, 0), (0, 0)));
    assert!(e.to_string().contains("no code object"), "{e}");
    // A stack object that doesn't exist.
    let code = flags::READABLE | flags::EXECUTABLE;
    let e = err(le(vec![object(0x10000, code)], (0, 0), (3, 0)));
    assert!(e.to_string().contains("stack object"), "{e}");
    // A well-formed one loads.
    let m = load_le(
        &mut Memory::default(),
        le(vec![object(0x10000, code)], (0, 0), (0, 0x800)),
    )
    .unwrap();
    assert!(m.flat_dos);
    assert_eq!(m.initial_esp, m.entry_point + 0x800);
}
