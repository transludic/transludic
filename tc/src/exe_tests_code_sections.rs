//! tc's PE loader: which sections are code (deusex-web issue 2997). The code range runs from
//! the first section with the CODE or EXECUTE flag to the last; a section with neither that
//! lies between two of them is data all the same (WindowsModule::data_in_code,
//! Module::is_code). The image is built here field by field from Microsoft's PE format
//! (IMAGE_SCN_CNT_CODE 0x20, IMAGE_SCN_MEM_EXECUTE 0x20000000; base relocation blocks of
//! IMAGE_REL_BASED_HIGHLOW entries; the export directory), and its code from x86 encodings.

use crate::{
    BlockType, EntryPoint, Gather, IP, Module, State, WindowsModule, exe::load_exe_at,
    memory::Memory,
};

pub(super) const BASE: u32 = 0x40_0000;

/// push ebp; mov ebp, esp; xor eax, eax; pop ebp; ret: a function, wherever it lies.
const FUNCTION: [u8; 7] = [0x55, 0x8b, 0xec, 0x33, 0xc0, 0x5d, 0xc3];

/// The image's sections: each 0x200 bytes of the file, one page apart from RVA 0x1000 on.
///   .text   0x1000  CODE | EXECUTE | READ           code
///   .rdata  0x2000  INITIALIZED_DATA | READ         data between code sections
///   .data   0x3000  INITIALIZED_DATA | READ | WRITE data between code sections
///   .xonly  0x4000  EXECUTE | READ                  code by the EXECUTE flag alone
///   .conly  0x5000  CODE | READ                     code by the CODE flag alone
///   .after  0x6000  INITIALIZED_DATA | READ         data after the last code section
///   .reloc  0x7000  INITIALIZED_DATA | DISCARDABLE | READ
const SECTIONS: [(&[u8], u32); 7] = [
    (b".text", 0x6000_0020),
    (b".rdata", 0x4000_0040),
    (b".data", 0xc000_0040),
    (b".xonly", 0x6000_0000),
    (b".conly", 0x4000_0020),
    (b".after", 0x4000_0040),
    (b".reloc", 0x4200_0040),
];

/// A PE32 image at 0x400000 with SECTIONS, its entry point at 0x401000:
///   401000: b8 30 10 40 00    mov eax, 0x401030     relocated: a code address in code
///   401005: 68 40 20 40 00    push 0x402040         relocated: `push offset string`
///   40100a: e8 f1 10 00 00    call 0x402100         a call into .rdata
///   40100f: c3                ret
///   401010, 401020, 401030: c3
///   402020, 402040, 402060, 402100: FUNCTION (bytes in .rdata that decode as code)
///   403000: 0x401020                                relocated: a code pointer in .data
///   404000, 405000: c3
///   406000: 0x401010, 0x402060, 0x405000            relocated: pointers in .after
///   406100: the export directory: three functions, at 0x401010, 0x402020 and 0x406000
///   407000: the relocations
pub(super) fn image() -> Vec<u8> {
    let n = SECTIONS.len() as u32;
    let mut f = vec![0u8; 0x400 + 0x200 * n as usize];
    fn put(f: &mut [u8], at: usize, bytes: &[u8]) {
        f[at..at + bytes.len()].copy_from_slice(bytes);
    }
    let w16 = |f: &mut Vec<u8>, at: usize, v: u16| put(f, at, &v.to_le_bytes());
    let w32 = |f: &mut Vec<u8>, at: usize, v: u32| put(f, at, &v.to_le_bytes());
    put(&mut f, 0, b"MZ");
    w32(&mut f, 0x3c, 0x40);
    let pe = 0x40;
    put(&mut f, pe, b"PE\0\0");
    w16(&mut f, pe + 4, 0x14c); // i386
    w16(&mut f, pe + 6, n as u16);
    w16(&mut f, pe + 20, 0xe0); // optional header size
    w16(&mut f, pe + 22, 0x0102); // executable, 32-bit
    let opt = pe + 24;
    w16(&mut f, opt, 0x10b);
    w32(&mut f, opt + 16, 0x1000); // entry
    w32(&mut f, opt + 28, BASE); // ImageBase
    w32(&mut f, opt + 32, 0x1000); // SectionAlignment
    w32(&mut f, opt + 36, 0x200); // FileAlignment
    w16(&mut f, opt + 40, 4); // OS version
    w16(&mut f, opt + 48, 4); // subsystem version
    w32(&mut f, opt + 56, 0x1000 * (n + 1)); // SizeOfImage
    w32(&mut f, opt + 60, 0x400); // SizeOfHeaders
    w16(&mut f, opt + 68, 3); // console
    w32(&mut f, opt + 72, 0x10_0000); // stack reserve
    w32(&mut f, opt + 76, 0x1000); // stack commit
    w32(&mut f, opt + 80, 0x10_0000); // heap reserve
    w32(&mut f, opt + 84, 0x1000); // heap commit
    w32(&mut f, opt + 92, 16); // NumberOfRvaAndSizes
    // Data directories (RVA, size): 0 the exports, 5 the base relocations.
    w32(&mut f, opt + 96, 0x6100);
    w32(&mut f, opt + 100, 0x28);
    w32(&mut f, opt + 96 + 8 * 5, 0x7000);
    w32(&mut f, opt + 100 + 8 * 5, 40);
    let sec = opt + 0xe0;
    for (k, (name, flags)) in SECTIONS.iter().enumerate() {
        let s = sec + 40 * k;
        put(&mut f, s, name);
        w32(&mut f, s + 8, 0x200); // VirtualSize
        w32(&mut f, s + 12, 0x1000 * (k as u32 + 1)); // VirtualAddress
        w32(&mut f, s + 16, 0x200); // SizeOfRawData
        w32(&mut f, s + 20, 0x400 + 0x200 * k as u32); // PointerToRawData
        w32(&mut f, s + 36, *flags);
    }
    // Where an RVA's byte is in the file.
    let at = |rva: u32| (0x400 + 0x200 * (rva / 0x1000 - 1) + (rva & 0xfff)) as usize;
    let code = [
        0xb8, 0x30, 0x10, 0x40, 0x00, 0x68, 0x40, 0x20, 0x40, 0x00, 0xe8, 0xf1, 0x10, 0x00, 0x00,
        0xc3,
    ];
    put(&mut f, at(0x1000), &code);
    for rva in [0x1010, 0x1020, 0x1030, 0x4000, 0x5000] {
        f[at(rva)] = 0xc3;
    }
    for rva in [0x2020, 0x2040, 0x2060, 0x2100] {
        put(&mut f, at(rva), &FUNCTION);
    }
    w32(&mut f, at(0x3000), BASE + 0x1020);
    for (k, target) in [0x1010, 0x2060, 0x5000].into_iter().enumerate() {
        w32(&mut f, at(0x6000) + 4 * k, BASE + target);
    }
    // IMAGE_EXPORT_DIRECTORY: Name +12, Base +16, NumberOfFunctions +20, NumberOfNames +24,
    // AddressOfFunctions +28.
    let dir = at(0x6100);
    w32(&mut f, dir + 12, 0x6180);
    w32(&mut f, dir + 16, 1);
    w32(&mut f, dir + 20, 3);
    w32(&mut f, dir + 28, 0x6140);
    for (k, rva) in [0x1010, 0x2020, 0x6000].into_iter().enumerate() {
        w32(&mut f, at(0x6140) + 4 * k, rva);
    }
    put(&mut f, at(0x6180), b"t.dll\0");
    // Base relocation blocks (page RVA, block size, then type << 12 | offset; type 3 is
    // HIGHLOW, an entry of zeros pads a block to four bytes).
    let blocks: [(u32, &[u16]); 3] = [
        (0x1000, &[0x3001, 0x3006]),
        (0x3000, &[0x3000, 0]),
        (0x6000, &[0x3000, 0x3004, 0x3008, 0]),
    ];
    let mut r = at(0x7000);
    for (page, entries) in blocks {
        w32(&mut f, r, page);
        w32(&mut f, r + 4, 8 + 2 * entries.len() as u32);
        for (k, e) in entries.iter().enumerate() {
            w16(&mut f, r + 8 + 2 * k, *e);
        }
        r += 8 + 2 * entries.len();
    }
    assert_eq!(r, at(0x7000) + 40);
    f
}

fn load() -> (Memory, WindowsModule) {
    let mut mem = Memory::default();
    let Module::Windows(m) = load_exe_at(&mut mem, image(), None, None).unwrap() else {
        panic!("not a Windows module");
    };
    (mem, m)
}

/// A section is code when it has the CODE flag or the EXECUTE flag; the two data sections
/// between code sections are inside the code range and are not code; the data section after
/// the last code section is outside the range, as it always was.
#[test]
fn the_flags_say_which_sections_are_code() {
    let (_, m) = load();
    assert_eq!(
        m.data_in_code,
        [BASE + 0x2000..BASE + 0x3000, BASE + 0x3000..BASE + 0x4000]
    );
    // As much of them as the file holds.
    let data = [0x2000, 0x3000, 0x6000, 0x7000].map(|rva| BASE + rva..BASE + rva + 0x200);
    assert_eq!(m.initialized_data, data);
    let module = Module::Windows(m);
    let code = module.code_memory();
    for (name, rva, is_code, in_range) in [
        (".text", 0x1000, true, true),
        (".rdata", 0x2000, false, true),
        (".data", 0x3000, false, true),
        (".xonly", 0x4000, true, true),
        (".conly", 0x5000, true, true),
        (".after", 0x6000, false, false),
        (".reloc", 0x7000, false, false),
    ] {
        // The section's first byte and the last of its raw data.
        for at in [BASE + rva, BASE + rva + 0x1ff] {
            assert_eq!(module.is_code(at), is_code, "{name} {at:x}");
            assert_eq!(code.contains(&at), in_range, "{name} {at:x}");
            assert_eq!(
                module.in_data_section(at),
                in_range && !is_code,
                "{name} {at:x}"
            );
        }
    }
}

/// Relocated pointers. One that points into a data section between code sections is no code
/// pointer: the push's operand 0x402040, and 0x402060 stored in .after (which was an entry
/// point, decoded unchecked). One stored in such a section is stored in data, an exact code
/// address like those stored in .after (0x401020 in .data), not an instruction's operand to
/// be checked as a candidate. The mov's operand 0x401030 is still a candidate.
#[test]
fn relocated_pointers_into_and_in_a_data_section() {
    let (_, m) = load();
    assert_eq!(
        m.reloc_entries,
        [BASE + 0x1010, BASE + 0x1020, BASE + 0x5000]
    );
    assert_eq!(m.reloc_pointers, [BASE + 0x1030]);
}

/// An export in a data section between code sections stays an entry point (0x402020), as an
/// export in a code section is (0x401010); one outside the code range was never one
/// (0x406000).
#[test]
fn an_export_in_a_data_section_stays_an_entry() {
    let (_, m) = load();
    assert_eq!(m.exports, [BASE + 0x1010, BASE + 0x2020]);
}

/// A relocated pointer into a data section makes no code there, but code that something else
/// leads to there is as enterable by address as any (State::taken): the image's call into
/// .rdata, with a function that has a loop there, and the loop's head stored in .after.
///   402100: 31 c0    xor eax, eax
///   402102: ff c0    inc eax
///   402104: ff c9    dec ecx
///   402106: 75 fa    jnz 402102
///   402108: c3       ret
/// The other pointer in .after that the image has into .rdata, 0x402060, names no block.
#[test]
fn a_stored_pointer_to_code_a_call_reached_in_a_data_section_is_kept() {
    let mut f = image();
    f[0x700..0x709].copy_from_slice(&[0x31, 0xc0, 0xff, 0xc0, 0xff, 0xc9, 0x75, 0xfa, 0xc3]);
    f[0xe00..0xe04].copy_from_slice(&(BASE + 0x2102).to_le_bytes()); // was 0x401010
    let mut mem = Memory::default();
    let Module::Windows(m) = load_exe_at(&mut mem, f, None, None).unwrap() else {
        panic!("not a Windows module");
    };
    assert_eq!(m.reloc_entries, [BASE + 0x1020, BASE + 0x5000]);
    let word = |at: u32, v: u32| m.reloc_code.contains(&(BASE + at, BASE + v));
    assert!(word(0x6000, 0x2102) && word(0x6004, 0x2060));
    let mut state = State {
        module: Module::Windows(m),
        mem,
        ..Default::default()
    };
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(BASE + 0x1000))],
        ..Default::default()
    });
    let in_rdata = |at: &u32| (BASE + 0x2000..BASE + 0x3000).contains(at);
    let mut blocks: Vec<u32> = state.blocks.keys().copied().filter(in_rdata).collect();
    blocks.sort_unstable();
    assert_eq!(blocks, [BASE + 0x2100, BASE + 0x2102, BASE + 0x2108]);
    let taken: Vec<u32> = state.taken.iter().copied().filter(in_rdata).collect();
    assert_eq!(taken, [BASE + 0x2102]);
}

/// The loaded image through discovery with every scan on, given what main.rs gives it (the
/// exports and the pointers stored in data as entry points, the operands as candidates). In
/// .rdata the export and the call's target are decoded; the pushed address, the pointer
/// stored in .after and whatever the memory scan reads are not. The function that only the
/// pointer in .data names is found, and so is .conly's.
#[test]
fn discovery_over_the_loaded_image() {
    let (mem, m) = load();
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
        scan_immediates: true,
        scan_memory: true,
        scan_prologues: true,
        entry_points,
        candidates,
    });
    let mut blocks: Vec<u32> = (state.blocks.iter())
        .filter(|(_, b)| matches!(b.ty, BlockType::Instrs(_)))
        .map(|(&at, _)| at)
        .collect();
    blocks.sort_unstable();
    let in_rdata: Vec<u32> = (blocks.iter().copied())
        .filter(|at| (BASE + 0x2000..BASE + 0x3000).contains(at))
        .collect();
    assert_eq!(in_rdata, [BASE + 0x2020, BASE + 0x2100], "{blocks:x?}");
    for at in [BASE + 0x1000, BASE + 0x1010, BASE + 0x1020, BASE + 0x5000] {
        assert!(blocks.contains(&at), "{at:x}: {blocks:x?}");
    }
}
