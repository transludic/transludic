//! tc's PE loader: tables of relocated pointers in the code, and the relocation directory.
//! - Three or more relocated dwords in a row in a code section are a table of pointers
//!   (WindowsModule::pointer_tables, pointer_runs): an x86 instruction has at most two 4-byte
//!   address fields, a displacement and an immediate (c7 05 disp32 imm32), and the next
//!   instruction starts with an opcode byte. A relocated pointer into such a table is no code
//!   pointer, wherever it is stored.
//! - The directory itself (Microsoft's PE format, "The .reloc Section": blocks of a page RVA,
//!   a block size and 16-bit entries, type << 12 | offset, a block padded to 4 bytes with an
//!   entry of zeros) holds no pointers: --scan-memory passes over it.
//!
//! The image is built here field by field from the format, and its code from x86 encodings.

use crate::{
    BlockType, EntryPoint, Gather, IP, Module, State, WindowsModule, exe::load_exe_at,
    memory::Memory, pointer_runs,
};

const BASE: u32 = 0x10f_0000;
/// .data, .text and .reloc as loaded.
const D: u32 = BASE + 0x1000;
const T: u32 = BASE + 0x1_0000;
const R: u32 = BASE + 0x1_2000;

/// (name, RVA, bytes in the file, flags).
///   .data   INITIALIZED_DATA | READ | WRITE
///   .text   CODE | EXECUTE | READ: two pages
///   .reloc  INITIALIZED_DATA | DISCARDABLE | READ
const SECTIONS: [(&[u8], u32, u32, u32); 3] = [
    (b".data", 0x1000, 0x200, 0xc000_0040),
    (b".text", 0x1_0000, 0x1200, 0x6000_0020),
    (b".reloc", 0x1_2000, 0x200, 0x4200_0040),
];

/// The relocation directory: 68 bytes.
///   page 0x1000:   0x000, 0x008, 0x010, padding
///   page 0x10000:  0x011, 0x01d, 0x030, 0x034, 0x038, 0x042, 0x046, 0x083, 0x087, 0x08b,
///                  0x091, 0x103, 0x120, 0x124, 0x128, padding
///   page 0x11000:  0x001, padding
/// The padding before the last block and that block's page RVA are the bytes 00 00 | 00 10
/// 01 00: read as a dword one byte in, 0x01100000, the address of .text's first byte.
const RELOCS: [(u32, &[u16]); 3] = [
    (0x1000, &[0x3000, 0x3008, 0x3010, 0]),
    (
        0x1_0000,
        &[
            0x3011, 0x301d, 0x3030, 0x3034, 0x3038, 0x3042, 0x3046, 0x3083, 0x3087, 0x308b, 0x3091,
            0x3103, 0x3120, 0x3124, 0x3128, 0,
        ],
    ),
    (0x1_1000, &[0x3001, 0]),
];
const RELOCS_SIZE: u32 = 68;

/// A PE32 image at 0x10f0000, its entry point at T+0x10 (T = 0x1100000, .text; D = 0x10f1000,
/// .data). `*` marks a relocated dword.
///   T+00: 33 c0                    xor eax, eax       nothing refers to it but the bytes of
///   T+02: c3                       ret                the relocation directory
///   T+10: b8 34 00 10 01           mov eax, T+0x34*   an immediate into the first table
///   T+15: 83 f9 02                 cmp ecx, 2
///   T+18: 77 08                    ja T+0x22
///   T+1a: ff 24 8d 30 00 10 01     jmp [ecx*4+T+0x30*]
///   T+21: cc
///   T+22: e9 d9 00 00 00           jmp T+0x100
///   T+30: T+0x50*, T+0x60*, T+0x70*                   the switch's table: three in a row
///   T+40: c7 05 20 10 0f 01 50 00 10 01
///                                  mov dword [D+0x20*], T+0x50*   two in a row: an instruction
///   T+4a: c3                       ret
///   T+50: c3      T+60: c3
///   T+70: eb 0e                    jmp T+0x80
///   T+80: ff 24 8d 87 00 10 01     jmp [ecx*4+T+0x87*] its table follows at once: the jmp's
///   T+87: T+0x50*, T+0x60*                            displacement and two entries, three in a row
///   T+90: 68 60 00 10 01           push T+0x60*
///   T+95: c3                       ret
///   T+100: 2e ff 96 20 01 10 01    call cs:[esi+T+0x120*]
///   T+107: eb 37                   jmp T+0x140
///   T+120: T+0x141*, T+0x150*, T+0x60*                the call's table: three in a row
///   T+140: 43                      inc ebx            runs into the table's first function
///   T+141: 40 / c3                 inc eax; ret
///   T+150: 00 c8 / c3              add al, cl; ret    its second starts with a zero byte
///   T+1000: b8 50 00 10 01         mov eax, T+0x50*   a relocation on .text's second page
///   T+1005: c3                     ret
///   D+00: T+0x60*                  a code pointer in data
///   D+08: T+0x38*                  a pointer in data to the table's third entry
///   D+10: D+0x20*                  a data pointer
///   R: the relocations
fn image() -> Vec<u8> {
    let n = SECTIONS.len();
    let mut f = vec![0u8; 0x400 + SECTIONS.iter().map(|s| s.2 as usize).sum::<usize>()];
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
    w32(&mut f, opt + 16, 0x1_0010); // entry
    w32(&mut f, opt + 28, BASE); // ImageBase
    w32(&mut f, opt + 32, 0x1000); // SectionAlignment
    w32(&mut f, opt + 36, 0x200); // FileAlignment
    w16(&mut f, opt + 40, 4); // OS version
    w16(&mut f, opt + 48, 4); // subsystem version
    w32(&mut f, opt + 56, 0x1_3000); // SizeOfImage
    w32(&mut f, opt + 60, 0x400); // SizeOfHeaders
    w16(&mut f, opt + 68, 3); // console
    w32(&mut f, opt + 72, 0x10_0000); // stack reserve
    w32(&mut f, opt + 76, 0x1000); // stack commit
    w32(&mut f, opt + 80, 0x10_0000); // heap reserve
    w32(&mut f, opt + 84, 0x1000); // heap commit
    w32(&mut f, opt + 92, 16); // NumberOfRvaAndSizes
    // Data directory 5 (RVA, size): the base relocations.
    w32(&mut f, opt + 96 + 8 * 5, R - BASE);
    w32(&mut f, opt + 100 + 8 * 5, RELOCS_SIZE);
    let sec = opt + 0xe0;
    // Each section's place in the file.
    let mut raw = [0usize; 3];
    let mut next = 0x400;
    for (k, (name, rva, size, flags)) in SECTIONS.iter().enumerate() {
        let s = sec + 40 * k;
        put(&mut f, s, name);
        w32(&mut f, s + 8, *size); // VirtualSize
        w32(&mut f, s + 12, *rva); // VirtualAddress
        w32(&mut f, s + 16, *size); // SizeOfRawData
        w32(&mut f, s + 20, next as u32); // PointerToRawData
        w32(&mut f, s + 36, *flags);
        raw[k] = next;
        next += *size as usize;
    }
    let (data, text, reloc) = (raw[0], raw[1], raw[2]);
    #[rustfmt::skip]
    let code: [(usize, &[u8]); 14] = [
        (0x00, &[0x33, 0xc0, 0xc3]),
        (0x10, &[
            0xb8, 0x34, 0x00, 0x10, 0x01,
            0x83, 0xf9, 0x02,
            0x77, 0x08,
            0xff, 0x24, 0x8d, 0x30, 0x00, 0x10, 0x01,
            0xcc,
            0xe9, 0xd9, 0x00, 0x00, 0x00,
        ]),
        (0x27, &[0xcc; 9]),
        (0x3c, &[0xcc; 4]),
        (0x40, &[0xc7, 0x05, 0x20, 0x10, 0x0f, 0x01, 0x50, 0x00, 0x10, 0x01, 0xc3]),
        (0x50, &[0xc3]),
        (0x60, &[0xc3]),
        (0x70, &[0xeb, 0x0e]),
        (0x80, &[0xff, 0x24, 0x8d, 0x87, 0x00, 0x10, 0x01]),
        (0x8f, &[0xcc, 0x68, 0x60, 0x00, 0x10, 0x01, 0xc3]),
        (0x100, &[0x2e, 0xff, 0x96, 0x20, 0x01, 0x10, 0x01, 0xeb, 0x37]),
        (0x140, &[0x43, 0x40, 0xc3]),
        (0x150, &[0x00, 0xc8, 0xc3]),
        (0x1000, &[0xb8, 0x50, 0x00, 0x10, 0x01, 0xc3]),
    ];
    for (at, bytes) in code {
        put(&mut f, text + at, bytes);
    }
    for (at, v) in [
        (0x30, T + 0x50),
        (0x34, T + 0x60),
        (0x38, T + 0x70),
        (0x87, T + 0x50),
        (0x8b, T + 0x60),
        (0x120, T + 0x141),
        (0x124, T + 0x150),
        (0x128, T + 0x60),
    ] {
        w32(&mut f, text + at, v);
    }
    for (at, v) in [(0x00, T + 0x60), (0x08, T + 0x38), (0x10, D + 0x20)] {
        w32(&mut f, data + at, v);
    }
    let mut r = reloc;
    for (page, entries) in RELOCS {
        w32(&mut f, r, page);
        w32(&mut f, r + 4, 8 + 2 * entries.len() as u32);
        for (k, e) in entries.iter().enumerate() {
            w16(&mut f, r + 8 + 2 * k, *e);
        }
        r += 8 + 2 * entries.len();
    }
    assert_eq!(r, reloc + RELOCS_SIZE as usize);
    f
}

fn load() -> (Memory, WindowsModule) {
    let mut mem = Memory::default();
    let Module::Windows(m) = load_exe_at(&mut mem, image(), None, None).unwrap() else {
        panic!("not a Windows module");
    };
    (mem, m)
}

/// The image's own bytes are what the comments above say: every relocation entry names a
/// dword that holds an address of the image, and the directory read one byte before its last
/// block's page RVA is the address of .text's first byte.
#[test]
fn the_image_is_as_described() {
    let (mem, _) = load();
    for (page, entries) in RELOCS {
        for e in entries.iter().filter(|e| **e != 0) {
            let at = BASE + page + (*e & 0xfff) as u32;
            let v = mem.read::<u32>(at);
            assert!((BASE..BASE + 0x1_3000).contains(&v), "{at:x}: {v:x}");
        }
    }
    assert_eq!(mem.read::<u32>(R + 56), 0x1_1000);
    assert_eq!(mem.read::<u32>(R + 55), T);
}

/// The runs: three relocated dwords 4 bytes apart are a table, two are not (an instruction's
/// displacement and immediate), and 5 bytes apart is not in a row.
#[test]
// Comparing single-range slices against `pointer_runs` output.
#[allow(clippy::single_range_in_vec_init)]
fn three_relocated_dwords_in_a_row_are_a_table() {
    let code = |a: u32| (0x1000..0x2000).contains(&a);
    let runs = |relocated: &[u32]| pointer_runs(relocated, code);
    const NONE: [std::ops::Range<u32>; 0] = [];
    assert_eq!(runs(&[]), NONE);
    assert_eq!(runs(&[0x1100, 0x1104]), NONE);
    assert_eq!(
        runs(&[0x1100, 0x1104, 0x1108]),
        std::slice::from_ref(&(0x1100..0x110c))
    );
    assert_eq!(runs(&[0x1100, 0x1104, 0x1109, 0x110d]), NONE);
    assert_eq!(
        runs(&[0x1100, 0x1105, 0x1109, 0x110d]),
        std::slice::from_ref(&(0x1105..0x1111)),
        "the first is an operand of its own"
    );
    assert_eq!(
        runs(&[
            0x1002, 0x1006, 0x1100, 0x1104, 0x1108, 0x110c, 0x1200, 0x1300, 0x1304, 0x1308
        ]),
        [0x1100..0x1110, 0x1300..0x130c]
    );
    // Outside the code, or not wholly inside it: no table in the code.
    assert_eq!(runs(&[0x2000, 0x2004, 0x2008]), NONE);
    assert_eq!(runs(&[0x0ffc, 0x1000, 0x1004]), NONE);
    assert_eq!(runs(&[0x1ff6, 0x1ffa, 0x1ffe]), NONE);
    assert_eq!(
        runs(&[0x1ff4, 0x1ff8, 0x1ffc]),
        std::slice::from_ref(&(0x1ff4..0x2000))
    );
}

/// The loaded image's tables: the switch's three entries, the jmp's displacement with the
/// two entries that follow it, and the three the call reads. The mov's displacement and immediate are no table. The
/// directory's range is the header's.
#[test]
fn the_loader_finds_the_tables_and_the_directory() {
    let (_, m) = load();
    assert_eq!(
        m.pointer_tables,
        [T + 0x30..T + 0x3c, T + 0x83..T + 0x8f, T + 0x120..T + 0x12c]
    );
    assert_eq!(m.reloc_dir, R..R + RELOCS_SIZE);
    let module = Module::Windows(m);
    for (at, table) in [
        (T + 0x2f, false),
        (T + 0x30, true),
        (T + 0x34, true),
        (T + 0x3b, true),
        (T + 0x3c, false),
        (T + 0x42, false),
        (T + 0x46, false),
        (T + 0x80, false),
        (T + 0x82, false),
        (T + 0x83, true),
        (T + 0x8e, true),
        (T + 0x8f, false),
    ] {
        assert_eq!(module.in_pointer_table(at), table, "{at:x}");
        assert_eq!(module.is_code(at), !table, "{at:x}");
        assert!(!module.in_data_section(at), "{at:x}");
    }
}

/// Relocated pointers. Into a table they are no code pointers: the mov's immediate T+0x34
/// (stored in code) is no candidate, and D+8's T+0x38 (stored in data) is no entry point. The
/// tables' own entries stay candidates, with the other operands that point to code; D's
/// pointer to T+0x60 stays an entry point, and so do the entries of the table called through
/// [esi+T+0x120], exact code addresses.
#[test]
fn a_relocated_pointer_into_a_table_is_no_code_pointer() {
    let (_, m) = load();
    assert_eq!(m.reloc_entries, [T + 0x60, T + 0x141, T + 0x150]);
    assert_eq!(
        m.reloc_pointers,
        [T + 0x50, T + 0x60, T + 0x70, T + 0x141, T + 0x150]
    );
}

/// The loaded image through discovery with the immediate and memory scans on, given what
/// main.rs gives it. No block starts inside a table, and none at T, which only the
/// directory's bytes name; the code that jumps and the tables lead to is all there. The
/// called table's functions are entries, though other code runs into one and the other starts
/// with a zero byte: a mere candidate is dropped for either.
#[test]
fn discovery_over_the_loaded_image() {
    let (mem, m) = load();
    let entry_points = (m.exports.iter())
        .chain(&m.reloc_entries)
        .map(|&a| EntryPoint::Single(IP::Flat(a)))
        .collect();
    let candidates = m.reloc_pointers.clone();
    let tables = m.pointer_tables.clone();
    let mut state = State {
        module: Module::Windows(m),
        mem,
        ..Default::default()
    };
    state.gather(Gather {
        scan_immediates: true,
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
    let in_tables: Vec<u32> = (blocks.iter().copied())
        .filter(|at| tables.iter().any(|r| r.contains(at)))
        .collect();
    assert_eq!(in_tables, [0u32; 0], "{blocks:x?}");
    assert!(!blocks.contains(&T), "{blocks:x?}");
    for at in [T + 0x10, T + 0x22, T + 0x50, T + 0x60, T + 0x70, T + 0x80] {
        assert!(blocks.contains(&at), "{at:x}: {blocks:x?}");
    }
    for at in [T + 0x141, T + 0x150] {
        assert!(blocks.contains(&at), "{at:x}: {blocks:x?}");
        assert!(state.taken.contains(&at), "{at:x}: {:x?}", state.taken);
    }
}
