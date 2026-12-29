//! --scan-memory and the image's headers. The headers (Microsoft's PE format: the DOS stub,
//! the COFF file header, the optional header and the section table, SizeOfHeaders bytes in
//! all) hold sizes, RVAs, a time stamp and a checksum, and no pointer into the image: a dword
//! there that reads as a code address is a coincidence. The image is exe_tests_code_sections'
//! (headers 0x400 bytes; 0x404000 is a ret that nothing refers to), with one field set.
//! And the headers in the translated program: winapi reads the exe's TimeDateStamp, Magic and
//! SizeOfImage from guest memory at start-up (cpu_info.rs), so its image must hold them.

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

/// The image as PE32+ (machine 0x8664, a 0xf0-byte optional header) at 0x140000000.
fn image_x64() -> Vec<u8> {
    let old = image();
    let mut f = old.clone();
    let mut put = |at: usize, bytes: &[u8]| f[at..at + bytes.len()].copy_from_slice(bytes);
    let opt = 0x40 + 24;
    put(0x44, &0x8664u16.to_le_bytes());
    put(0x54, &0xf0u16.to_le_bytes());
    put(opt, &0x20bu16.to_le_bytes());
    put(opt + 24, &0x1_4000_0000u64.to_le_bytes());
    // Stack and heap sizes (8 bytes each), LoaderFlags, NumberOfRvaAndSizes, no directories.
    put(opt + 72, &[0; 40 + 128]);
    put(opt + 72, &0x10_0000u64.to_le_bytes());
    put(opt + 80, &0x1000u64.to_le_bytes());
    put(opt + 88, &0x10_0000u64.to_le_bytes());
    put(opt + 96, &0x1000u64.to_le_bytes());
    put(opt + 108, &16u32.to_le_bytes());
    // The seven section headers, after the longer optional header.
    put(opt + 0xf0, &old[opt + 0xe0..][..7 * 40]);
    f
}

/// The mapped image, whose pages the generated init copies to guest memory, starts with the
/// file's headers: for a 32-bit exe, one moved to another base, and a 64-bit exe.
#[test]
fn the_image_holds_the_headers() {
    for (what, mut file, base) in [
        ("PE32", image(), None),
        ("PE32, moved", image(), Some(0x100_0000)),
        ("PE32+", image_x64(), None),
    ] {
        file[0x48..0x4c].copy_from_slice(&0x4567_89abu32.to_le_bytes());
        let mut mem = Memory::default();
        let Module::Windows(m) = load_exe_at(&mut mem, file.clone(), None, base).unwrap() else {
            panic!("not a Windows module");
        };
        assert_eq!(mem.read::<u32>(m.image_base + 0x48), 0x4567_89ab, "{what}");
        assert_eq!(mem.slice(m.image_base, 0x400), &file[..0x400], "{what}");
        let mapped = (mem.mappings.vec().iter())
            .any(|x| x.addr == m.image_base && x.section && x.size >= 0x400);
        assert!(mapped, "{what}: the generated init copies no header page");
    }
}
