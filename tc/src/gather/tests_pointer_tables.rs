//! A table of relocated pointers in a code section is not code to a scan
//! (Module::in_pointer_table, Module::is_code), what a jump leads to there still is, and the
//! memory scan passes over the relocation directory. The module's table and directory are
//! set by hand here (exe_tests_pointer_tables.rs has the loader's side, from an image's
//! relocations); the code is laid out by its x86 encodings, and each test says which blocks
//! discovery must end with.

use super::tests_tables::{Layout, layout_of};
use super::{EntryPoint, Gather, IP, Traverse};
use crate::{Module, State, WindowsModule};

/// The table: three pointers, to 0x401300, 0x401310 and 0x401320.
const TABLE: std::ops::Range<u32> = 0x40_1100..0x40_110c;
/// The same bytes where no relocation says they are pointers.
const COPY: u32 = 0x40_1200;
/// The table's bytes and what follows them. From the second pointer on (+4) they decode as
///   +04: 10 13                adc [ebx], dl
///   +06: 40                   inc eax
///   +07: 00 20                add [eax], ah
///   +09: 13 40 00             adc eax, [eax+0]
///   +0c: 90 (five times)      nop
///   +11: c3                   ret
/// and one byte further (+5), as
///   +05: 13 40 00             adc eax, [eax+0]
///   +08: 20 13                and [ebx], dl
///   +0a: 40                   inc eax
///   +0b: 00 90 90 90 90 90    add [eax-0x6f6f6f70], dl
///   +11: c3                   ret
#[rustfmt::skip]
const BYTES: [u8; 18] = [
    0x00, 0x13, 0x40, 0x00, 0x10, 0x13, 0x40, 0x00, 0x20, 0x13, 0x40, 0x00,
    0x90, 0x90, 0x90, 0x90, 0x90, 0xc3,
];
/// Where the instructions of the decode at +4 and of the one at +5 start, for bytes at `at`.
fn decoded(at: u32, from: u32) -> (u32, Vec<u32>) {
    let starts: &[u32] = match from {
        4 => &[4, 6, 7, 9, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11],
        5 => &[5, 8, 0xa, 0xb, 0x11],
        _ => panic!("{from}"),
    };
    (at + from, starts.iter().map(|s| at + s).collect())
}

/// The relocation directory, a part of the .reloc section.
const DIRECTORY: std::ops::Range<u32> = 0x40_3010..0x40_3030;

/// A 32-bit Windows module: .text at 0x401000 (code), .data at 0x402000 and .reloc at
/// 0x403000, 0x1000 bytes each. BYTES lie at TABLE and at COPY, a ret at each of the table's
/// three targets; `pieces` are added.
fn program(pieces: &[(u32, &[u8])]) -> State {
    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        code_memory: 0x40_1000..0x40_2000,
        pointer_tables: vec![TABLE],
        reloc_dir: DIRECTORY,
        ..Default::default()
    });
    for (name, at) in [
        (".text", 0x40_1000),
        (".data", 0x40_2000),
        (".reloc", 0x40_3000),
    ] {
        state.mem.reserve(name.into(), at, 0x1000);
    }
    for at in [TABLE.start, COPY] {
        state.mem.write_bytes(at, &BYTES);
    }
    for at in [0x40_1300u32, 0x40_1310, 0x40_1320] {
        state.mem.write_bytes(at, &[0xc3]);
    }
    for (at, bytes) in pieces {
        state.mem.write_bytes(*at, bytes);
    }
    state
}

/// What discovery is asked, beyond the entry point.
#[derive(Default)]
struct Scans {
    immediates: bool,
    memory: bool,
    candidates: Vec<u32>,
}

/// One discovery from the entry point `entry`: the blocks (start -> the addresses of its
/// instructions), the addresses made function entries whatever reaches them, and the blocks
/// reported as starting inside a pointer table.
fn discover(mut state: State, entry: u32, scans: Scans) -> (Layout, Vec<u32>, Vec<u32>) {
    if let Module::Windows(m) = &mut state.module {
        m.entry_point = entry;
    }
    let g = Gather {
        scan_immediates: scans.immediates,
        scan_memory: scans.memory,
        scan_prologues: false,
        entry_points: vec![EntryPoint::Single(IP::Flat(entry))],
        candidates: scans.candidates,
    };
    let mut t = Traverse::new(&state, &g);
    t.discover();
    let mut promoted = t.imm_entries.clone();
    promoted.sort_unstable();
    (
        layout_of(t.blocks.iter()),
        promoted,
        t.code_in_pointer_tables(),
    )
}

/// The starts of the blocks inside the table.
fn in_table(layout: &Layout) -> Vec<u32> {
    layout.range(TABLE).map(|(&at, _)| at).collect()
}

/// The predicate's edges: the table's first and last byte are in it, the bytes around it are
/// not, and Module::is_code is the code range without the table.
#[test]
fn the_table_is_not_code_and_the_bytes_around_it_are() {
    let state = program(&[]);
    for (at, table) in [
        (TABLE.start - 1, false),
        (TABLE.start, true),
        (TABLE.start + 5, true),
        (TABLE.end - 1, true),
        (TABLE.end, false),
        (COPY + 4, false),
    ] {
        assert_eq!(state.module.in_pointer_table(at), table, "{at:x}");
        assert_eq!(state.module.is_code(at), !table, "{at:x}");
    }
    assert!(!state.module.is_code(0x40_2000));
    assert!(!state.module.in_pointer_table(0x40_2000));
}

/// A candidate (a relocated instruction operand, as main.rs passes them) inside the table is
/// dropped, on a pointer's first byte (+4) or within one (+5); the same bytes where no table
/// is are decoded.
///   401000: c3    ret
#[test]
fn a_candidate_inside_the_table_is_dropped() {
    for from in [4, 5] {
        let scans = Scans {
            candidates: vec![TABLE.start + from, COPY + from],
            ..Default::default()
        };
        let (layout, _, warned) = discover(program(&[(0x40_1000, &[0xc3])]), 0x40_1000, scans);
        let expected: Layout = [(0x40_1000, vec![0x40_1000]), decoded(COPY, from)].into();
        assert_eq!(layout, expected, "+{from}");
        assert!(warned.is_empty(), "+{from}");
    }
}

/// `push imm32` of an address inside the table makes no code of it with --scan-immediates;
/// the same push of the copy's address still does.
///   401000: 68 04 11 40 00    push 0x401104
///   401005: 68 04 12 40 00    push 0x401204
///   40100a: c3                ret
#[test]
fn an_immediate_into_the_table_is_no_code_pointer() {
    let code = [
        0x68, 0x04, 0x11, 0x40, 0x00, 0x68, 0x04, 0x12, 0x40, 0x00, 0xc3,
    ];
    let scans = Scans {
        immediates: true,
        ..Default::default()
    };
    let (layout, _, warned) = discover(program(&[(0x40_1000, &code)]), 0x40_1000, scans);
    let expected: Layout = [
        (0x40_1000, vec![0x40_1000, 0x40_1005, 0x40_100a]),
        decoded(COPY, 4),
    ]
    .into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// A word in data that reads as an address inside the table is no code pointer to the memory
/// scan; one that reads as the copy's address is.
///   401000: c3    ret
///   402010: 0x401104
///   402020: 0x401204
#[test]
fn the_memory_scan_takes_no_pointer_into_the_table() {
    let state = program(&[
        (0x40_1000, &[0xc3]),
        (0x40_2010, &(TABLE.start + 4).to_le_bytes()),
        (0x40_2020, &(COPY + 4).to_le_bytes()),
    ]);
    let scans = Scans {
        memory: true,
        ..Default::default()
    };
    let (layout, _, warned) = discover(state, 0x40_1000, scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), decoded(COPY, 4)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// A direct jump into the table is followed, as a jump anywhere is, and the block there is
/// reported.
///   401000: e9 ff 00 00 00    jmp 0x401104
#[test]
fn a_jump_into_the_table_is_followed() {
    let code = [0xe9, 0xff, 0x00, 0x00, 0x00];
    let (layout, _, warned) = discover(program(&[(0x40_1000, &code)]), 0x40_1000, Scans::default());
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), decoded(TABLE.start, 4)].into();
    assert_eq!(layout, expected);
    assert_eq!(in_table(&layout), [TABLE.start + 4]);
    assert_eq!(warned, [TABLE.start + 4]);
}

/// The table stays what it was to the search for tables of function pointers in data
/// (recover_tables): a constructor's store of its address reads no table there, so a
/// switch's targets are not made function entries. Nothing else leads to the three rets.
///   401000: c7 00 00 11 40 00    mov dword [eax], 0x401100
///   401006: c3                   ret
#[test]
fn the_table_is_no_table_of_functions_in_data() {
    let code = [0xc7, 0x00, 0x00, 0x11, 0x40, 0x00, 0xc3];
    let scans = Scans {
        immediates: true,
        ..Default::default()
    };
    let (layout, promoted, warned) = discover(program(&[(0x40_1000, &code)]), 0x40_1000, scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000, 0x40_1006])].into();
    assert_eq!(layout, expected);
    assert_eq!(promoted, [0u32; 0]);
    assert!(warned.is_empty());
}

/// The memory scan reads no dword that has a byte of the relocation directory
/// (0x403010..0x403030): the copy's address is found from a dword that ends where the
/// directory starts, from one that starts where it ends and from .data, and from none
/// between.
///   401000: c3    ret
#[test]
fn the_memory_scan_passes_over_the_relocation_directory() {
    for (at, found) in [
        (0x40_2010u32, true),
        (0x40_3008, true),
        (0x40_300c, true),
        (0x40_300d, false),
        (0x40_3010, false),
        (0x40_301e, false),
        (0x40_302c, false),
        (0x40_302f, false),
        (0x40_3030, true),
        (0x40_3040, true),
    ] {
        let state = program(&[(0x40_1000, &[0xc3]), (at, &(COPY + 4).to_le_bytes())]);
        let scans = Scans {
            memory: true,
            ..Default::default()
        };
        let (layout, _, _) = discover(state, 0x40_1000, scans);
        assert_eq!(layout.contains_key(&(COPY + 4)), found, "{at:x}");
    }
}

/// A module without relocations has no table and no directory: nothing is passed over.
#[test]
fn a_module_without_relocations_is_as_before() {
    let mut state = program(&[
        (0x40_1000, &[0xc3]),
        (0x40_3010, &(TABLE.start + 4).to_le_bytes()),
    ]);
    if let Module::Windows(m) = &mut state.module {
        m.pointer_tables.clear();
        m.reloc_dir = 0..0;
    }
    assert!(state.module.is_code(TABLE.start + 4));
    let scans = Scans {
        memory: true,
        ..Default::default()
    };
    let (layout, _, warned) = discover(state, 0x40_1000, scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), decoded(TABLE.start, 4)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}
