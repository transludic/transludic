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

#[test]
fn malformed_le_objects_and_fixups_are_errors() {
    let code = flags::READABLE | flags::EXECUTABLE;
    // An object near 4 GB: past the address space once its size is added.
    let mut big = object(0xffff_f000, code);
    big.size = 0x2000;
    let e = err(le(vec![big], (0, 0), (0, 0)));
    assert!(e.to_string().contains("past 4 GB"), "{e}");
    // Two objects at the same address.
    let e = err(le(
        vec![object(0x50_0000, code), object(0x50_0000, flags::READABLE)],
        (0, 0),
        (0, 0),
    ));
    assert!(e.to_string().contains("overlap"), "{e}");
    // A fixup past the end of its object.
    let mut l = le(vec![object(0x50_0000, code)], (0, 0), (0, 0));
    l.fixups.push(exe::le::LEFixup {
        src_obj: 0,
        src_off: 0xffe,
        kind: 7,
        target_obj: 0,
        target_off: 0,
    });
    let e = err(l);
    assert!(e.to_string().contains("outside its object"), "{e}");
}

#[test]
fn straddling_fixup_into_the_previous_object_loads() {
    // A fixup 2 bytes before its object's start (src_off -2) writes across the end of the
    // object before it, which touches it: accepted.
    let code = flags::READABLE | flags::EXECUTABLE;
    let mut l = le(
        vec![object(0x50_0000, code), object(0x50_1000, flags::READABLE)],
        (0, 0),
        (0, 0),
    );
    l.fixups.push(exe::le::LEFixup {
        src_obj: 1,
        src_off: -2,
        kind: 7,
        target_obj: 0,
        target_off: 0,
    });
    assert!(load_le(&mut Memory::default(), l).is_ok());
}
