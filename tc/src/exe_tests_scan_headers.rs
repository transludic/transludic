//! --scan-memory and the image's headers. The headers (Microsoft's PE format: the DOS stub,
//! the COFF file header, the optional header and the section table, SizeOfHeaders bytes in
//! all) hold sizes, RVAs, a time stamp and a checksum, and no pointer into the image: a dword
//! there that reads as a code address is a coincidence. The image is exe_tests_code_sections'
//! (headers 0x400 bytes; 0x404000 is a ret that nothing refers to), with one field set.

use super::tests_code_sections::{BASE, image};
use crate::{BlockType, EntryPoint, Gather, IP, Module, State, exe::load_exe_at, memory::Memory};

/// The image with the dword `value` at the file offset `at`, through discovery with the
/// memory scan alone, given what main.rs gives it: the starts of the blocks.
fn blocks_with(at: usize, value: u32) -> (Vec<u32>, std::ops::Range<u32>) {
    let mut file = image();
    file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    let mut mem = Memory::default();
    let Module::Windows(m) = load_exe_at(&mut mem, file, None, None).unwrap() else {
        panic!("not a Windows module");
    };
    let headers = m.headers.clone();
    let entry_points = (m.exports.iter())
        .chain(&m.reloc_entries)
        .map(|&a| EntryPoint::Single(IP::Flat(a)))
        .collect();
    let candidates = m.reloc_pointers.clone();
    let mut state = State {
        module: Module::Windows(m),
        mem,
        ..Default::default()
    };
    state.gather(Gather {
        scan_immediates: false,
        scan_memory: true,
        scan_prologues: false,
        entry_points,
        candidates,
    });
    let mut blocks: Vec<u32> = (state.blocks.iter())
        .filter(|(_, b)| matches!(b.ty, BlockType::Instrs(_)))
        .map(|(&at, _)| at)
        .collect();
    blocks.sort_unstable();
    (blocks, headers)
}

/// The headers' range is SizeOfHeaders bytes from the image base.
#[test]
fn the_headers_are_size_of_headers_long() {
    let (_, headers) = blocks_with(0x48, 0);
    assert_eq!(headers, BASE..BASE + 0x400);
}

/// The COFF header's TimeDateStamp (file offset 0x48: the PE signature is at 0x40, the field
/// 8 bytes on) set to 0x00404000, a time in February 1970 and the address of the ret in
/// .xonly: no code is found there. The same dword in .data (RVA 0x3010, file offset 0x810)
/// is a stored pointer, and the ret is found; so the image alone doesn't lead there.
#[test]
fn a_header_field_that_reads_as_a_code_address_is_no_pointer() {
    let ret = BASE + 0x4000;
    let (blocks, _) = blocks_with(0x48, ret);
    assert!(!blocks.contains(&ret), "{blocks:x?}");
    let (blocks, _) = blocks_with(0x810, ret);
    assert!(blocks.contains(&ret), "{blocks:x?}");
    let (blocks, _) = blocks_with(0x48, 0);
    assert!(!blocks.contains(&ret), "{blocks:x?}");
}
