//! A data section between two code sections is not code to a scan (Module::is_code;
//! deusex-web issue 2997), and what a call, a jump or an entry point leads to there still is.
//! The module's sections are set by hand here (exe_tests_code_sections.rs has the loader's
//! side, from section flags); the code is laid out by its x86 encodings, and each test says
//! which blocks discovery must end with.

use super::tests_tables::{Layout, layout_of};
use super::{EntryPoint, Gather, IP, Traverse};
use crate::{AddrInfo, Module, State, WindowsModule};

/// The data section, between .text (0x401000) and a second code section (0x403000).
const DATA: std::ops::Range<u32> = 0x40_2000..0x40_3000;

/// A function, as good to a decoder in the data section as in a code section:
///   55        push ebp
///   8b ec     mov ebp, esp
///   33 c0     xor eax, eax
///   5d        pop ebp
///   c3        ret
const FUNCTION: [u8; 7] = [0x55, 0x8b, 0xec, 0x33, 0xc0, 0x5d, 0xc3];
/// Where its instructions start, for a copy at `at`.
fn function(at: u32) -> (u32, Vec<u32>) {
    (at, vec![at, at + 1, at + 3, at + 5, at + 6])
}
/// int3 padding, as a linker puts between functions.
const PAD: [u8; 16] = [0xcc; 16];

/// A 32-bit Windows module with four sections of 0x1000 bytes: .text at 0x401000 and .text2
/// at 0x403000 (code), .rdata at 0x402000 between them (data: the code range spans it) and
/// .data at 0x404000, after the code range. FUNCTION lies after padding at 0x402100 (in the
/// data section) and at 0x403100 (in the second code section); `pieces` are added.
fn program(pieces: &[(u32, &[u8])]) -> State {
    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        code_memory: 0x40_1000..0x40_4000,
        data_in_code: vec![DATA],
        ..Default::default()
    });
    for (name, at) in [
        (".text", 0x40_1000),
        (".rdata", 0x40_2000),
        (".text2", 0x40_3000),
        (".data", 0x40_4000),
    ] {
        state.mem.reserve(name.into(), at, 0x1000);
    }
    for at in [0x40_2100u32, 0x40_3100] {
        state.mem.write_bytes(at - 16, &PAD);
        state.mem.write_bytes(at, &FUNCTION);
    }
    for (at, bytes) in pieces {
        state.mem.write_bytes(*at, bytes);
    }
    state
}

/// What discovery is asked, beyond the entry points (the first is the module's).
#[derive(Default)]
struct Scans {
    immediates: bool,
    memory: bool,
    prologues: bool,
    candidates: Vec<u32>,
}

/// One discovery: the blocks (start -> the addresses of its instructions), the addresses made
/// function entries whatever reaches them, and the blocks reported as code in a data section.
fn discover(mut state: State, entries: &[u32], scans: Scans) -> (Layout, Vec<u32>, Vec<u32>) {
    if let Module::Windows(m) = &mut state.module {
        m.entry_point = entries[0];
    }
    let g = Gather {
        scan_immediates: scans.immediates,
        scan_memory: scans.memory,
        scan_prologues: scans.prologues,
        entry_points: entries
            .iter()
            .map(|&a| EntryPoint::Single(IP::Flat(a)))
            .collect(),
        candidates: scans.candidates,
    };
    let mut t = Traverse::new(&state, &g);
    t.discover();
    let mut promoted = t.imm_entries.clone();
    promoted.sort_unstable();
    (
        layout_of(t.blocks.iter()),
        promoted,
        t.code_in_data_sections(),
    )
}

/// The starts of the blocks in the data section.
fn in_data(layout: &Layout) -> Vec<u32> {
    layout.range(DATA).map(|(&at, _)| at).collect()
}

/// `push imm32` of an address in the data section (what `push offset string` is) makes no
/// code of it with --scan-immediates; the same push of the function in the code section
/// still finds that one and makes it a function entry.
///   401000: 68 00 21 40 00    push 0x402100
///   401005: 68 00 31 40 00    push 0x403100
///   40100a: c3                ret
#[test]
fn an_immediate_into_the_data_section_is_no_code_pointer() {
    let code = [
        0x68, 0x00, 0x21, 0x40, 0x00, 0x68, 0x00, 0x31, 0x40, 0x00, 0xc3,
    ];
    let scans = Scans {
        immediates: true,
        ..Default::default()
    };
    let (layout, promoted, warned) = discover(program(&[(0x40_1000, &code)]), &[0x40_1000], scans);
    let expected: Layout = [
        (0x40_1000, vec![0x40_1000, 0x40_1005, 0x40_100a]),
        function(0x40_3100),
    ]
    .into();
    assert_eq!(layout, expected);
    assert_eq!(promoted, [0x40_3100]);
    assert!(warned.is_empty());
}

/// A candidate (a relocated instruction operand, as main.rs passes them) in the data section
/// is dropped, one in the code section is decoded.
#[test]
fn a_candidate_in_the_data_section_is_dropped() {
    let scans = Scans {
        candidates: vec![0x40_2100, 0x40_3100],
        ..Default::default()
    };
    let (layout, _, warned) = discover(program(&[(0x40_1000, &[0xc3])]), &[0x40_1000], scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), function(0x40_3100)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// --scan-memory: of two words in .data, the address in the code section is taken for a code
/// pointer and the one in the data section isn't.
#[test]
fn a_word_in_memory_naming_the_data_section_is_no_code_pointer() {
    let words = [0x00, 0x21, 0x40, 0x00, 0x00, 0x31, 0x40, 0x00];
    let scans = Scans {
        memory: true,
        ..Default::default()
    };
    let state = program(&[(0x40_1000, &[0xc3]), (0x40_4000, &words)]);
    let (layout, _, warned) = discover(state, &[0x40_1000], scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), function(0x40_3100)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// --scan-prologues: `55 8b ec` (push ebp; mov ebp, esp) is a function's start in the code
/// section; the same bytes in the data section are data.
#[test]
fn a_prologue_in_the_data_section_is_data() {
    let scans = Scans {
        prologues: true,
        ..Default::default()
    };
    let (layout, _, warned) = discover(program(&[(0x40_1000, &[0xc3])]), &[0x40_1000], scans);
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), function(0x40_3100)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// --scan-prologues ends though hits stay uncovered, here in a module that is all code: at
/// 402200 the bytes don't look like code, at 402300 they do and fail to decode, and 402400 is
/// provided from outside (AddrInfo::is_extern). The two functions are found.
///   402200: 55 8b ec ff ff       push ebp; mov ebp, esp; (invalid)
///   402300: 55 8b ec e6 20 c3    push ebp; mov ebp, esp; out 0x20, al; ret
#[test]
fn prologues_that_stay_undecoded_end_the_scan() {
    let mut state = program(&[
        (0x40_1000, &[0xc3]),
        (0x40_2200, &[0x55, 0x8b, 0xec, 0xff, 0xff]),
        (0x40_2300, &[0x55, 0x8b, 0xec, 0xe6, 0x20, 0xc3]),
        (0x40_2400, &FUNCTION),
    ]);
    if let Module::Windows(m) = &mut state.module {
        m.data_in_code.clear();
    }
    let info = AddrInfo {
        name: "outside".into(),
        is_extern: true,
    };
    state.addr_info.insert(0x40_2400, info);
    let scans = Scans {
        prologues: true,
        ..Default::default()
    };
    let (layout, _, _) = discover(state, &[0x40_1000], scans);
    let expected: Layout = [
        (0x40_1000, vec![0x40_1000]),
        function(0x40_2100),
        function(0x40_3100),
    ]
    .into();
    assert_eq!(layout, expected);
}

/// The scan refuses the prologue in the data section first; the function it finds after that
/// calls it, and the call is followed.
///   403200: 55 8b ec          push ebp; mov ebp, esp
///   403203: e8 f8 ee ff ff    call 0x402100
///   403208: 5d c3             pop ebp; ret
#[test]
fn a_call_to_a_refused_prologue_is_followed() {
    let caller = [0x55, 0x8b, 0xec, 0xe8, 0xf8, 0xee, 0xff, 0xff, 0x5d, 0xc3];
    let scans = Scans {
        prologues: true,
        ..Default::default()
    };
    let state = program(&[(0x40_1000, &[0xc3]), (0x40_3200, &caller)]);
    let (layout, _, warned) = discover(state, &[0x40_1000], scans);
    assert!(layout.contains_key(&0x40_3200));
    assert_eq!(layout.get(&0x40_2100), Some(&function(0x40_2100).1));
    assert_eq!(warned, [0x40_2100]);
}

/// A switch's table whose second entry is an address in the data section: the table ends
/// before it.
///   401000: ff 24 85 00 12 40 00    jmp [eax*4 + 0x401200]
///   401200: 0x403100, 0x402100
#[test]
fn a_jump_table_entry_in_the_data_section_is_no_case() {
    let jmp = [0xff, 0x24, 0x85, 0x00, 0x12, 0x40, 0x00];
    let table = [0x00, 0x31, 0x40, 0x00, 0x00, 0x21, 0x40, 0x00];
    let state = program(&[(0x40_1000, &jmp), (0x40_1200, &table)]);
    let (layout, _, warned) = discover(state, &[0x40_1000], Scans::default());
    let expected: Layout = [(0x40_1000, vec![0x40_1000]), function(0x40_3100)].into();
    assert_eq!(layout, expected);
    assert!(warned.is_empty());
}

/// A computed jump into an unrolled loop (unrolled.rs): the loop's end is the displacement
/// of a lea. Eight units `40 90` (inc eax; nop) end at 0x4031f0 + 16 in the code section and
/// are found; the same bytes ending at 0x4021f0 + 16 in the data section are a table the lea
/// indexes, not a loop.
///   401000: 8d 0c 4d <end>    lea ecx, [ecx*2 + end]
///   401007: ff e1             jmp ecx
#[test]
fn a_lea_of_the_data_section_ends_no_unrolled_loop() {
    let units = [0x40, 0x90].repeat(8);
    for (end, found) in [(0x40_2200u32, false), (0x40_3200, true)] {
        let mut code = vec![0x8d, 0x0c, 0x4d];
        code.extend_from_slice(&end.to_le_bytes());
        code.extend_from_slice(&[0xff, 0xe1]);
        let state = program(&[
            (0x40_1000, &code),
            (0x40_21f0, &units),
            (0x40_2200, &[0xc3]),
            (0x40_31f0, &units),
            (0x40_3200, &[0xc3]),
        ]);
        let (layout, _, warned) = discover(state, &[0x40_1000], Scans::default());
        assert_eq!(layout[&0x40_1000], [0x40_1000, 0x40_1007], "{end:x}");
        assert_eq!(in_data(&layout), [0u32; 0], "{end:x}");
        // The first unit's start and the loop's end (the units between are blocks too).
        assert_eq!(layout.contains_key(&0x40_31f0), found, "{end:x}");
        assert_eq!(layout.contains_key(&0x40_3200), found, "{end:x}");
        assert!(warned.is_empty(), "{end:x}");
    }
}

/// The other side of the same rule: the data section is data, so a table of code pointers a
/// constructor stores from it is found there (recover_tables), as it is in a data section
/// that follows the code. Its two functions are reached through it alone.
///   401000: c7 00 00 28 40 00    mov dword [eax], 0x402800
///   401006: c3                   ret
///   402800: 0x403100, 0x403120, 0
#[test]
fn a_table_of_code_pointers_in_the_data_section_is_found() {
    let code = [0xc7, 0x00, 0x00, 0x28, 0x40, 0x00, 0xc3];
    let table = [0x00, 0x31, 0x40, 0x00, 0x20, 0x31, 0x40, 0x00, 0, 0, 0, 0];
    let state = program(&[
        (0x40_1000, &code),
        (0x40_2800, &table),
        (0x40_3110, &PAD),
        (0x40_3120, &FUNCTION),
    ]);
    let scans = Scans {
        immediates: true,
        ..Default::default()
    };
    let (layout, promoted, warned) = discover(state, &[0x40_1000], scans);
    let expected: Layout = [
        (0x40_1000, vec![0x40_1000, 0x40_1006]),
        function(0x40_3100),
        function(0x40_3120),
    ]
    .into();
    assert_eq!(layout, expected);
    assert_eq!(promoted, [0x40_3100, 0x40_3120]);
    assert!(warned.is_empty());
}

/// A direct call and a direct jump into the data section are followed, as before: some old
/// programs run code from their data sections. The block there is reported.
///   401000: e8 fb 10 00 00    call 0x402100        (or e9: jmp 0x402100)
///   401005: c3                ret
#[test]
fn a_call_or_jump_into_the_data_section_is_followed() {
    for op in [0xe8, 0xe9] {
        let code = [op, 0xfb, 0x10, 0x00, 0x00, 0xc3];
        let (layout, _, warned) = discover(
            program(&[(0x40_1000, &code)]),
            &[0x40_1000],
            Scans::default(),
        );
        assert_eq!(layout[&0x40_1000], [0x40_1000], "{op:x}");
        assert_eq!(
            layout.get(&0x40_2100),
            Some(&function(0x40_2100).1),
            "{op:x}"
        );
        assert_eq!(in_data(&layout), [0x40_2100], "{op:x}");
        assert_eq!(warned, [0x40_2100], "{op:x}");
    }
}

/// A `jmp [mem]` whose word names the data section, and a word a memory scan reads: neither
/// makes code of what it names, and where a call led to code there both make its block
/// enterable by address (Traverse::taken).
///   401000: e8 fb 10 00 00       call 0x402100
///   401005: ff 25 00 40 40 00    jmp [0x404000]
///   402100: xor eax, eax; 402102: inc eax; dec ecx; jnz 402102; 402108: ret
///   404000: 0x402102 (the loop's head) or 0x402200 (nothing leads there)
#[test]
fn a_stored_word_names_code_that_a_call_reached_in_the_data_section() {
    let code = [
        0xe8, 0xfb, 0x10, 0x00, 0x00, 0xff, 0x25, 0x00, 0x40, 0x40, 0x00,
    ];
    let looped = [0x31, 0xc0, 0xff, 0xc0, 0xff, 0xc9, 0x75, 0xfa, 0xc3];
    // The jump's own word, or one that only the scan reads.
    for scan in [false, true] {
        let code = if scan {
            [&code[..5], &[0xc3]].concat()
        } else {
            code.to_vec()
        };
        for (word, named) in [(0x40_2102u32, &[0x40_2102][..]), (0x40_2200, &[])] {
            let mut state = program(&[
                (0x40_1000, &code),
                (0x40_2100, &looped),
                (0x40_2200, &FUNCTION),
                (0x40_4000, &word.to_le_bytes()),
            ]);
            if let Module::Windows(m) = &mut state.module {
                m.entry_point = 0x40_1000;
            }
            let g = Gather {
                scan_memory: scan,
                entry_points: vec![EntryPoint::Single(IP::Flat(0x40_1000))],
                ..Default::default()
            };
            let mut t = Traverse::new(&state, &g);
            t.discover();
            let layout = layout_of(t.blocks.iter());
            let blocks = [0x40_2100, 0x40_2102, 0x40_2108];
            assert_eq!(in_data(&layout), blocks, "{word:x}, scan {scan}");
            let mut taken = t.taken();
            taken.retain(|a| DATA.contains(a));
            assert_eq!(taken, named, "{word:x}, scan {scan}");
        }
    }
}

/// An entry point in the data section is decoded: the module's own, and one given to
/// discovery (an export, an address of --entry-point or of --entry-points-file, forced or
/// not: main.rs passes them all this way). Scans are on, to show they don't interfere.
#[test]
fn an_entry_point_in_the_data_section_is_decoded() {
    for entries in [vec![0x40_2100], vec![0x40_1000, 0x40_2100]] {
        let scans = Scans {
            immediates: true,
            memory: true,
            prologues: true,
            ..Default::default()
        };
        let (layout, _, warned) = discover(program(&[(0x40_1000, &[0xc3])]), &entries, scans);
        assert_eq!(
            layout.get(&0x40_2100),
            Some(&function(0x40_2100).1),
            "{entries:x?}"
        );
        assert_eq!(in_data(&layout), [0x40_2100], "{entries:x?}");
        assert_eq!(warned, [0x40_2100], "{entries:x?}");
    }
}

/// A module without such a section: nothing is reported, and Module::is_code is the code
/// range.
#[test]
fn a_module_without_a_data_section_in_its_code_is_as_before() {
    let mut state = program(&[(0x40_1000, &[0xe8, 0xfb, 0x10, 0x00, 0x00, 0xc3])]);
    if let Module::Windows(m) = &mut state.module {
        m.data_in_code.clear();
    }
    for at in [0x40_1000, 0x40_2100, 0x40_3fff] {
        assert!(state.module.is_code(at), "{at:x}");
        assert!(!state.module.in_data_section(at), "{at:x}");
    }
    for at in [0x40_0fff, 0x40_4000] {
        assert!(!state.module.is_code(at), "{at:x}");
    }
    let scans = Scans {
        candidates: vec![0x40_3100],
        ..Default::default()
    };
    let (layout, _, warned) = discover(state, &[0x40_1000], scans);
    assert_eq!(in_data(&layout), [0x40_2100]);
    assert!(layout.contains_key(&0x40_3100));
    assert!(warned.is_empty());
}

/// The words of a table in the code section that its jump is known to stay in make none of its
/// cases enterable by address (Traverse::taken), nor do the bytes of two of them together. A word
/// that isn't the table's does, wherever it is and at any alignment: in an instruction, in data.
///   401000: 83 e0 01                and eax, 1
///   401003: ff 24 85 0c 10 40 00    jmp [eax*4 + 0x40100c]
///   40100c: 0x401020, 0x401030
///   401020: 81 05 01 40 40 00 20 10 40 00    add dword [0x404001], 0x401020, 0x401030 (or 0x403100)
///   40102a: ret
///   401030: ret
///   404005: 0x401030 (or 0)
#[test]
fn a_known_table_s_words_open_no_case() {
    let jump = [0x83, 0xe0, 0x01, 0xff, 0x24, 0x85, 0x0c, 0x10, 0x40, 0x00];
    let table = [0x20, 0x10, 0x40, 0x00, 0x30, 0x10, 0x40, 0x00];
    for (operand, word, named) in [
        (0x40_3100u32, 0u32, &[][..]),
        (0x40_1030, 0, &[0x40_1030]),
        (0x40_3100, 0x40_1030, &[0x40_1030]),
        (0x40_1020, 0x40_1030, &[0x40_1020, 0x40_1030]),
    ] {
        let add = [0x81, 0x05, 0x01, 0x40, 0x40, 0x00];
        let add = [&add[..], &operand.to_le_bytes(), &[0xc3]].concat();
        let state = program(&[
            (0x40_1000, &jump),
            (0x40_100c, &table),
            (0x40_1020, &add),
            (0x40_1030, &[0xc3]),
            (0x40_4005, &word.to_le_bytes()),
        ]);
        for scan in [false, true] {
            let g = Gather {
                scan_memory: scan,
                entry_points: vec![EntryPoint::Single(IP::Flat(0x40_1000))],
                ..Default::default()
            };
            let mut t = Traverse::new(&state, &g);
            t.discover();
            let cases = [0x40_1020, 0x40_1030];
            let what = format!("{operand:x}, {word:x}, scan {scan}");
            assert!(cases.iter().all(|c| t.blocks.contains_key(c)), "{what}");
            assert!(t.jump_table_of.contains_key(&0x40_1003), "{what}");
            let mut taken = t.taken();
            taken.retain(|a| cases.contains(a));
            assert_eq!(taken, named, "{what}");
        }
    }
}
