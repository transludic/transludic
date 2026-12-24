//! Code that runs into a jump table ends there (tables.rs; deusex-web issue 2968). Each test
//! lays bytes out by their x86 encodings, runs discovery as tc does, and compares the blocks
//! (start -> the addresses of its instructions) with what the encodings say. No module here
//! has symbols, and every callee returns: nothing tells discovery that a call doesn't.

use std::collections::{BTreeMap, HashSet};

use super::{EntryPoint, Gather, IP, Traverse};
use crate::{BlockType, Module, State, WindowsModule};

/// A 32-bit Windows module whose code section is `code`, holding `pieces`.
pub(super) fn module(code: std::ops::Range<u32>, pieces: &[(u32, &[u8])]) -> State {
    let mut state = State::default();
    state.module = Module::Windows(WindowsModule {
        bits: 32,
        code_memory: code.clone(),
        ..Default::default()
    });
    state
        .mem
        .reserve("code".into(), code.start, code.end - code.start);
    for (at, bytes) in pieces {
        state.mem.write_bytes(*at, bytes);
    }
    state
}

/// What tc's discovery is asked: the entry points (the first is the module's) and the
/// candidates, addresses that are decoded only if they look like code (scan hits, relocated
/// operands).
pub(super) fn gather(state: &mut State, entries: &[u32], candidates: &[u32]) -> Gather {
    if let Module::Windows(m) = &mut state.module {
        m.entry_point = entries[0];
    }
    Gather {
        entry_points: entries
            .iter()
            .map(|&a| EntryPoint::Single(IP::Flat(a)))
            .collect(),
        candidates: candidates.to_vec(),
        ..Default::default()
    }
}

pub(super) type Layout = BTreeMap<u32, Vec<u32>>;

pub(super) fn layout_of<'a>(blocks: impl Iterator<Item = (&'a u32, &'a crate::Block)>) -> Layout {
    blocks
        .filter_map(|(&at, b)| match &b.ty {
            BlockType::Instrs(instrs) => {
                Some((at, instrs.iter().map(|i| i.ip.to_addr()).collect()))
            }
            _ => None,
        })
        .collect()
}

/// The blocks discovery ends with.
pub(super) fn discover(mut state: State, entries: &[u32], candidates: &[u32]) -> (State, Layout) {
    let g = gather(&mut state, entries, candidates);
    state.gather(g);
    let layout = layout_of(state.blocks.iter());
    (state, layout)
}

/// One pass of discovery alone, which is all tc did before: its blocks, the table starts it
/// found, and the starts a second pass would stop at (None: the pass stands).
fn first_pass(
    mut state: State,
    entries: &[u32],
    candidates: &[u32],
) -> (Layout, HashSet<u32>, Option<HashSet<u32>>) {
    let g = gather(&mut state, entries, candidates);
    let mut t = Traverse::new(&state, &g);
    t.discover();
    (
        layout_of(t.blocks.iter()),
        t.table_starts.clone(),
        t.tables_to_stop_at(),
    )
}

pub(super) fn layout(blocks: &[(u32, &[u32])]) -> Layout {
    blocks.iter().map(|&(at, is)| (at, is.to_vec())).collect()
}

/// A switch and, after it, code that calls a function and is followed by padding and the
/// switch's table:
///   1000: 83 f8 03               cmp eax, 3
///   1003: 77 11                  ja 0x1016                (0x1005 + 0x11)
///   1005: ff 24 85 20 10 00 00   jmp [eax*4 + 0x1020]
///   100c: 31 c0 / c3             xor eax, eax / ret       case 0
///   100f: 40 / c3                inc eax / ret            case 1
///   1011: 48 / c3                dec eax / ret            case 2
///   1013: f7 d8 / c3             neg eax / ret            case 3
///   1016: c3                     ret                      default
///   1017: cc
///   1018: <tail>                 8 bytes: a call of 0x1040, then what the compiler pads with
///   1020: 0c 10 00 00  0f 10 00 00  11 10 00 00  13 10 00 00   the table: 100c, 100f, 1011, 1013
///   1030: <after>                16 bytes
///   1040: c3                     the callee
const SWITCH: [u8; 24] = [
    0x83, 0xf8, 0x03, 0x77, 0x11, 0xff, 0x24, 0x85, 0x20, 0x10, 0, 0, 0x31, 0xc0, 0xc3, 0x40, 0xc3,
    0x48, 0xc3, 0xf7, 0xd8, 0xc3, 0xc3, 0xcc,
];
const TABLE: [u8; 16] = [
    0x0c, 0x10, 0, 0, 0x0f, 0x10, 0, 0, 0x11, 0x10, 0, 0, 0x13, 0x10, 0, 0,
];
/// push 1 (6a 01); call 0x1040 (e8 21 00 00 00: 0x101f + 0x21); nop.
const TAIL: [u8; 8] = [0x6a, 0x01, 0xe8, 0x21, 0, 0, 0, 0x90];
const INT3S: [u8; 16] = [0xcc; 16];

fn switch_module(tail: &[u8; 8], after: &[u8; 16]) -> State {
    module(
        0x1000..0x3000,
        &[
            (0x1000, &SWITCH),
            (0x1018, tail),
            (0x1020, &TABLE),
            (0x1030, after),
            (0x1040, &[0xc3]),
        ],
    )
}

/// The switch's own blocks and the callee, by the encodings above.
fn switch_blocks() -> Layout {
    layout(&[
        (0x1000, &[0x1000, 0x1003]),
        (0x1005, &[0x1005]),
        (0x100c, &[0x100c, 0x100e]),
        (0x100f, &[0x100f, 0x1010]),
        (0x1011, &[0x1011, 0x1012]),
        (0x1013, &[0x1013, 0x1015]),
        (0x1016, &[0x1016]),
        (0x1040, &[0x1040]),
    ])
}

/// With the tail `push 1; call; nop`: one block, the push and the call. The nop is padding
/// before the table, so the call's return address has no block.
fn switch_and_tail() -> Layout {
    let mut want = switch_blocks();
    want.extend(layout(&[(0x1018, &[0x1018, 0x101a])]));
    want
}

/// The code before the table ends at its call, whichever of the switch and the tail discovery
/// decodes first: the switch (its entry point given, the tail a candidate) or the tail (the
/// other way round; neither reaches the other). The callee returns; nothing says a call
/// doesn't, and the program then leaves for the call's return address, which has no block.
#[test]
fn table_ends_the_code_before_it() {
    let want = switch_and_tail();
    for (entries, candidates) in [([0x1000], [0x1018]), ([0x1018], [0x1000])] {
        let (state, got) = discover(switch_module(&TAIL, &INT3S), &entries, &candidates);
        assert_eq!(got, want, "entry {entries:x?}");
        assert_eq!(
            state.jump_targets[&0x1005],
            [0x100c, 0x100f, 0x1011, 0x1013]
        );
        // One pass (all tc made before) decodes the table: or al, 10h at 0x1020, then
        // add [eax], al; movups xmm0, [eax]; add [ecx], dl; adc [eax], al; add [ebx], dl;
        // adc [eax], al; add ah, cl (00 cc, with the first int3) and the int3 at 0x1031.
        let (one, starts, stops) = first_pass(switch_module(&TAIL, &INT3S), &entries, &candidates);
        assert_eq!(
            one[&0x101f],
            [
                0x101f, 0x1020, 0x1022, 0x1024, 0x1027, 0x1029, 0x102b, 0x102d, 0x102f, 0x1031
            ],
            "entry {entries:x?}"
        );
        assert_eq!(starts, HashSet::from([0x1020]));
        assert_eq!(stops, Some(HashSet::from([0x1020])));
    }
}

/// Padding of one three-byte instruction, call 0x1040 (e8 23 00 00 00: 0x101d + 0x23), then
/// lea ecx, [ecx+0] (8d 49 00), or of two bytes after a nop, call 0x1040 (e8 23 00 00 00);
/// nop; mov edi, edi (8b ff): no block, also when a scan names the padding's instructions
/// (0x101d; 0x101d and 0x101e) as code.
#[test]
fn padding_before_a_table_is_not_code() {
    for (tail, padding) in [
        ([0xe8, 0x23, 0, 0, 0, 0x8d, 0x49, 0x00], &[0x101d][..]),
        ([0xe8, 0x23, 0, 0, 0, 0x90, 0x8b, 0xff], &[0x101d, 0x101e]),
    ] {
        for named in [&[][..], padding] {
            let candidates = [&[0x1018][..], named].concat();
            let (_, got) = discover(switch_module(&tail, &INT3S), &[0x1000], &candidates);
            let mut want = switch_blocks();
            want.extend(layout(&[(0x1018, &[0x1018])]));
            assert_eq!(got, want, "{tail:x?} {candidates:x?}");
        }
    }
}

/// An instruction before the table that is not padding, here inc eax (40) after the call,
/// stays a block: the program leaves it for the address of the table, which has no block.
#[test]
fn table_ends_a_block_that_falls_into_it() {
    let tail = [0x6a, 0x01, 0xe8, 0x21, 0, 0, 0, 0x40];
    for (entries, candidates) in [([0x1000], [0x1018]), ([0x1018], [0x1000])] {
        let (_, got) = discover(switch_module(&tail, &INT3S), &entries, &candidates);
        let mut want = switch_blocks();
        want.extend(layout(&[(0x1018, &[0x1018, 0x101a]), (0x101f, &[0x101f])]));
        assert_eq!(got, want, "entry {entries:x?}");
    }
}

/// No padding, the call's last byte is the byte before the table: push 1; nop; call 0x1040
/// (e8 20 00 00 00: 0x1020 + 0x20). The call's return address is the table's: no block.
#[test]
fn table_ends_a_block_at_its_call() {
    let tail = [0x6a, 0x01, 0x90, 0xe8, 0x20, 0, 0, 0];
    for (entries, candidates) in [([0x1000], [0x1018]), ([0x1018], [0x1000])] {
        let (_, got) = discover(switch_module(&tail, &INT3S), &entries, &candidates);
        let mut want = switch_blocks();
        want.extend(layout(&[(0x1018, &[0x1018, 0x101a, 0x101b])]));
        assert_eq!(got, want, "entry {entries:x?}");
    }
}

/// The table's own address, and the address after the call, named as code: as an entry point
/// (an export, a relocated pointer in data) and as candidates (the jmp's displacement has a
/// relocation, so every table is one). Nothing is decoded at the table; the rest is the same.
#[test]
fn table_start_named_as_code_is_not_decoded() {
    let (_, got) = discover(
        switch_module(&TAIL, &INT3S),
        &[0x1000, 0x1020],
        &[0x1018, 0x101f, 0x1020],
    );
    assert_eq!(got, switch_and_tail());
    let (_, got) = discover(
        switch_module(&TAIL, &INT3S),
        &[0x1020, 0x101f],
        &[0x1020, 0x1018, 0x1000],
    );
    assert_eq!(got, switch_and_tail());
}

/// Code next to the table on both sides: a function right after it, mov eax, 1 (b8 01 00 00
/// 00) and ret at 0x1030, known from a scan. One pass loses it: the decode of the table goes
/// on into it (00 b8 01 00 00 00 at 0x102f is add [eax+1], bh), and a scan hit inside a
/// block is dropped.
#[test]
fn function_after_the_table_is_found() {
    let mut after = INT3S;
    after[..6].copy_from_slice(&[0xb8, 1, 0, 0, 0, 0xc3]);
    let (one, _, _) = first_pass(switch_module(&TAIL, &after), &[0x1000], &[0x1018, 0x1030]);
    assert!(!one.contains_key(&0x1030));
    assert_eq!(one[&0x101f].last(), Some(&0x1035));
    let (_, got) = discover(switch_module(&TAIL, &after), &[0x1000], &[0x1018, 0x1030]);
    let mut want = switch_and_tail();
    want.extend(layout(&[(0x1030, &[0x1030, 0x1035])]));
    assert_eq!(got, want);
}

/// bc.exe's own bytes (bench-strings, MSVC 7.1): two switches whose tables lie back to back
/// after a call of exit and one nop.
///   401160: 83 fa 03                cmp edx, 3
///   401163: 0f 87 fc 00 00 00       ja 0x401265
///   401169: ff 24 95 d0 1f 40 00    jmp [edx*4 + 0x401fd0]
///   401307: 83 f8 60                cmp eax, 60h
///   40130a: 0f 87 78 0c 00 00       ja 0x401f88
///   401310: ff 24 85 e0 1f 40 00    jmp [eax*4 + 0x401fe0]
///   401fc9: 53                      push ebx
///   401fca: e8 d9 68 00 00          call 0x4088a8             exit
///   401fcf: 90                      nop
///   401fd0: 4011d8 4011f0 4011f0 401170                       the first table
///   401fe0: 401317 401f88 401345 401345 40134f 401a6a 401f88 401f88 ...   the second (its start)
/// A ret stands for the code at each target. Decoded, the first table is fcom [ecx]; inc eax;
/// add al, dh; adc [eax+0], eax; lock adc [eax+0], eax (the instruction IR mode refused the
/// function for); jo 0x401fef.
#[test]
fn bc_switch_tables() {
    let ret: &[u8] = &[0xc3];
    let pieces: &[(u32, &[u8])] = &[
        (
            0x401160,
            &[
                0x83, 0xfa, 0x03, 0x0f, 0x87, 0xfc, 0, 0, 0, 0xff, 0x24, 0x95, 0xd0, 0x1f, 0x40, 0,
            ],
        ),
        (
            0x401307,
            &[
                0x83, 0xf8, 0x60, 0x0f, 0x87, 0x78, 0x0c, 0, 0, 0xff, 0x24, 0x85, 0xe0, 0x1f, 0x40,
                0,
            ],
        ),
        (
            0x401fc9,
            &[
                0x53, 0xe8, 0xd9, 0x68, 0, 0, 0x90, // the code
                0xd8, 0x11, 0x40, 0, 0xf0, 0x11, 0x40, 0, 0xf0, 0x11, 0x40, 0, 0x70, 0x11, 0x40, 0,
                0x17, 0x13, 0x40, 0, 0x88, 0x1f, 0x40, 0, 0x45, 0x13, 0x40, 0, 0x45, 0x13, 0x40, 0,
                0x4f, 0x13, 0x40, 0, 0x6a, 0x1a, 0x40, 0, 0x88, 0x1f, 0x40, 0, 0x88, 0x1f, 0x40, 0,
            ],
        ),
        (0x401170, ret),
        (0x4011d8, ret),
        (0x4011f0, ret),
        (0x401265, ret),
        (0x401317, ret),
        (0x401345, ret),
        (0x40134f, ret),
        (0x401a6a, ret),
        (0x401f88, ret),
        (0x4088a8, ret),
    ];
    let entries = [0x401160, 0x401307];
    let (one, starts, _) = first_pass(module(0x401000..0x40f000, pieces), &entries, &[0x401fc9]);
    assert_eq!(starts, HashSet::from([0x401fd0, 0x401fe0]));
    assert_eq!(
        one[&0x401fcf],
        [
            0x401fcf, 0x401fd0, 0x401fd2, 0x401fd3, 0x401fd5, 0x401fd8, 0x401fdc
        ]
    );
    let (state, got) = discover(module(0x401000..0x40f000, pieces), &entries, &[0x401fc9]);
    // The nop before the tables is padding: the call of exit ends the code.
    assert_eq!(got[&0x401fc9], [0x401fc9, 0x401fca]);
    assert!(!got.contains_key(&0x401fcf));
    let in_tables: Vec<u32> = got
        .values()
        .flatten()
        .copied()
        .filter(|a| (0x401fd0..0x402000).contains(a))
        .collect();
    assert_eq!(in_tables, [0u32; 0]);
    for (jmp, targets) in [
        (0x401169, &[0x401170, 0x4011d8, 0x4011f0][..]),
        (0x401310, &[0x401317, 0x401345, 0x40134f]),
    ] {
        let found = &state.jump_targets[&jmp];
        assert!(
            targets.iter().all(|t| found.contains(t)),
            "{jmp:x}: {found:x?}"
        );
    }
}

/// The dispatches and tables at the end of bc.exe's memcpy (bench-strings; Microsoft's C run
/// time for Visual C++ 7.1, memcpy.asm, the copy-up half), each at its own address. Only the
/// dispatch code, the padding and the tables are the program's bytes; a ret stands for the
/// code at every case.
///   40bc93: 83 e9 04                sub ecx, 4
///   40bc96: 72 0c                   jb 0x40bca4
///   40bc98: 83 e0 03                and eax, 3
///   40bc9b: 03 c8                   add ecx, eax
///   40bc9d: ff 24 85 b0 bc 40 00    jmp [eax*4 + 0x40bcb0]    eax is 1..3: the table is at 40bcb4
///   40bca4: ff 24 8d ac bd 40 00    jmp [ecx*4 + 0x40bdac]    ecx is -4..-1: it ends at 40bdac
///   40bcab: 90                      nop
///   40bcac: ff 24 8d 30 bd 40 00    jmp [ecx*4 + 0x40bd30]    (0x40bcb0 is its fifth byte;
///                                   the cases jump back here)
///   40bcb3: 90                      nop
///   40bcb4: 40bcc0 40bcec 40bd10
///   40bd2d: 8d 49 00                lea ecx, [ecx+0]
///   40bd30: 40bd93 40bd80 40bd78 40bd70 40bd68 40bd60 40bd58 40bd50
///   40bd93: ff 24 95 9c bd 40 00    jmp [edx*4 + 0x40bd9c]
///   40bd9a: 8b ff                   mov edi, edi
///   40bd9c: 40bdac 40bdb4 40bdc0 40bdd4
///   40bdac: 8b 45 08 / 5e / 5f / c9 / c3   mov eax, [ebp+8]; pop esi; pop edi; leave; ret
///   40bdb3: 90                      nop
const MEMCPY_DISPATCH: [u8; 45] = [
    0x83, 0xe9, 0x04, 0x72, 0x0c, 0x83, 0xe0, 0x03, 0x03, 0xc8, 0xff, 0x24, 0x85, 0xb0, 0xbc, 0x40,
    0x00, 0xff, 0x24, 0x8d, 0xac, 0xbd, 0x40, 0x00, 0x90, 0xff, 0x24, 0x8d, 0x30, 0xbd, 0x40, 0x00,
    0x90, 0xc0, 0xbc, 0x40, 0x00, 0xec, 0xbc, 0x40, 0x00, 0x10, 0xbd, 0x40, 0x00,
];
const MEMCPY_TABLE8: [u8; 35] = [
    0x8d, 0x49, 0x00, 0x93, 0xbd, 0x40, 0x00, 0x80, 0xbd, 0x40, 0x00, 0x78, 0xbd, 0x40, 0x00, 0x70,
    0xbd, 0x40, 0x00, 0x68, 0xbd, 0x40, 0x00, 0x60, 0xbd, 0x40, 0x00, 0x58, 0xbd, 0x40, 0x00, 0x50,
    0xbd, 0x40, 0x00,
];
const MEMCPY_TABLE4: [u8; 33] = [
    0xff, 0x24, 0x95, 0x9c, 0xbd, 0x40, 0x00, 0x8b, 0xff, 0xac, 0xbd, 0x40, 0x00, 0xb4, 0xbd, 0x40,
    0x00, 0xc0, 0xbd, 0x40, 0x00, 0xd4, 0xbd, 0x40, 0x00, 0x8b, 0x45, 0x08, 0x5e, 0x5f, 0xc9, 0xc3,
    0x90,
];

fn memcpy_module() -> State {
    let ret: &[u8] = &[0xc3];
    let mut pieces: Vec<(u32, &[u8])> = vec![
        (0x40bc93, &MEMCPY_DISPATCH),
        (0x40bd2d, &MEMCPY_TABLE8),
        (0x40bd93, &MEMCPY_TABLE4),
    ];
    let cases = [
        0x40bcc0, 0x40bcec, 0x40bd10, 0x40bd50, 0x40bd58, 0x40bd60, 0x40bd68, 0x40bd70, 0x40bd78,
        0x40bd80, 0x40bdb4, 0x40bdc0, 0x40bdd4,
    ];
    pieces.extend(cases.map(|a| (a, ret)));
    module(0x401000..0x40f000, &pieces)
}

/// A displacement is not a table. memcpy's code doesn't run into its tables and one pass
/// stands, as before:
/// - 0x40bcb0 (the words there are 900040bd and 40bcc0) is the middle of the jmp at 0x40bcac,
///   which stays one seven-byte instruction;
/// - 0x40bdac (5e08458b and 90c3c95f) is where the code after the table starts, and stays
///   code: the jmp at 0x40bca4 names the table by its end.
/// The two tables named by their start are found. With the padding before them taken for
/// code (scan hits), a second pass leaves the padding out, and the nop at 0x40bcab, before
/// code, is the one-instruction block it was.
#[test]
fn msvc_memcpy_tables() {
    // 0x40bcac is where the cases (the rets here) jump back to.
    let entries = [0x40bc93, 0x40bcac];
    let (one, starts, stops) = first_pass(memcpy_module(), &entries, &[]);
    assert_eq!(starts, HashSet::from([0x40bd30, 0x40bd9c]));
    assert_eq!(stops, None);
    let (state, got) = discover(memcpy_module(), &entries, &[]);
    assert_eq!(got, one);
    assert_eq!(got[&0x40bcac], [0x40bcac]);
    let BlockType::Instrs(jmp) = &state.blocks[&0x40bcac].ty else {
        panic!()
    };
    assert_eq!(jmp[0].next_ip().to_addr(), 0x40bcb3);
    assert_eq!(
        got[&0x40bdac],
        [0x40bdac, 0x40bdaf, 0x40bdb0, 0x40bdb1, 0x40bdb2]
    );
    assert_eq!(
        state.jump_targets[&0x40bc9d],
        [0x40bcc0, 0x40bcec, 0x40bd10]
    );
    assert_eq!(
        state.jump_targets[&0x40bca4],
        [0x40bdac, 0x40bdb4, 0x40bdc0, 0x40bdd4]
    );
    assert_eq!(
        state.jump_targets[&0x40bcac],
        [
            0x40bd50, 0x40bd58, 0x40bd60, 0x40bd68, 0x40bd70, 0x40bd78, 0x40bd80, 0x40bd93
        ]
    );
    let padding = [0x40bcab, 0x40bd2d, 0x40bd9a];
    // One pass takes the mov edi, edi and the table after it for code: lodsb at 0x40bd9c.
    let (one, _, stops) = first_pass(memcpy_module(), &entries, &padding);
    assert_eq!(one[&0x40bd9a][..2], [0x40bd9a, 0x40bd9c]);
    assert_eq!(stops, Some(HashSet::from([0x40bd30, 0x40bd9c])));
    let (_, with_padding) = discover(memcpy_module(), &entries, &padding);
    let mut want = got;
    want.insert(0x40bcab, vec![0x40bcab]);
    assert_eq!(with_padding, want);
}

/// One word that reads as a code address doesn't make a table. The table here is indexed by
/// -4..-1, so the jmp names its end, where code follows whose first four bytes are a code
/// address:
///   1000: 83 e9 04               sub ecx, 4
///   1003: ff 24 8d 30 10 00 00   jmp [ecx*4 + 0x1030]
///   100a: c3 c3 c3 c3            four cases
///   1020: 0a 10 00 00  0b 10 00 00  0c 10 00 00  0d 10 00 00
///   1030: b0 20                  mov al, 20h       (b0 20 00 00: 0x20b0, where a ret is)
///   1032: 00 00                  add [eax], al
///   1034: c3                     ret
/// The second word (c3 and zeros) is no address, so 0x1030 stays code.
#[test]
fn one_code_address_is_not_a_table() {
    let state = || {
        module(
            0x1000..0x3000,
            &[
                (
                    0x1000,
                    &[
                        0x83, 0xe9, 0x04, 0xff, 0x24, 0x8d, 0x30, 0x10, 0, 0, 0xc3, 0xc3, 0xc3,
                        0xc3,
                    ],
                ),
                (
                    0x1020,
                    &[
                        0x0a, 0x10, 0, 0, 0x0b, 0x10, 0, 0, 0x0c, 0x10, 0, 0, 0x0d, 0x10, 0, 0,
                    ],
                ),
                (0x1030, &[0xb0, 0x20, 0, 0, 0xc3]),
                (0x20b0, &[0xc3]),
            ],
        )
    };
    let (_, starts, stops) = first_pass(state(), &[0x1000, 0x1030], &[]);
    assert_eq!((starts, stops), (HashSet::new(), None));
    let (state, got) = discover(state(), &[0x1000, 0x1030], &[]);
    assert_eq!(got[&0x1030], [0x1030, 0x1032, 0x1034]);
    let cases = &state.jump_targets[&0x1003];
    assert!(
        [0x100a, 0x100b, 0x100c, 0x100d]
            .iter()
            .all(|c| cases.contains(c)),
        "{cases:x?}"
    );
}

/// A stop that only wrongly decoded bytes named is dropped again. Here the bytes after a
/// two-entry table read as a jmp through 0x1050, where a function starts whose first eight
/// bytes are two code addresses:
///   1000: 83 f8 01               cmp eax, 1
///   1003: 77 11                  ja 0x1016
///   1005: ff 24 85 20 10 00 00   jmp [eax*4 + 0x1020]
///   100c: 31 c0 / c3             case 0
///   1014: 40 / c3                case 1
///   1016: c3
///   1018: 6a 01                  push 1
///   101a: e8 51 00 00 00         call 0x1070              (0x101f + 0x51)
///   101f: 90                     nop
///   1020: 0c 10 00 00  14 10 00 00                        the table: 100c, 1014
///   1028: ff 24 85 50 10 00 00   not code; decoded after the table (or al, 10h; add [eax], al;
///                                adc al, 10h; add [eax], al) it is jmp [eax*4 + 0x1050]
///   1050: b0 10 / 00 00          mov al, 10h; add [eax], al      (0x10b0)
///   1054: b4 10 / 00 00          mov ah, 10h; add [eax], al      (0x10b4)
///   1058: c3                     ret
///   1070: c3                     the callee
///   10b0: c3      10b4: c3
/// The first pass finds two table starts. The second stops at both and never decodes the jmp
/// at 0x1028, so 0x1050 is not a table to it; the third stops at 0x1020 alone, and the
/// function at 0x1050 is code again.
#[test]
fn stop_that_only_wrong_code_named_is_dropped() {
    let state = || {
        module(
            0x1000..0x3000,
            &[
                (
                    0x1000,
                    &[
                        0x83, 0xf8, 0x01, 0x77, 0x11, 0xff, 0x24, 0x85, 0x20, 0x10, 0, 0, 0x31,
                        0xc0, 0xc3,
                    ],
                ),
                (0x1014, &[0x40, 0xc3, 0xc3]),
                (0x1018, &[0x6a, 0x01, 0xe8, 0x51, 0, 0, 0, 0x90]),
                (0x1020, &[0x0c, 0x10, 0, 0, 0x14, 0x10, 0, 0]),
                (0x1028, &[0xff, 0x24, 0x85, 0x50, 0x10, 0, 0]),
                (0x1050, &[0xb0, 0x10, 0, 0, 0xb4, 0x10, 0, 0, 0xc3]),
                (0x1070, &[0xc3]),
                (0x10b0, &[0xc3]),
                (0x10b4, &[0xc3]),
            ],
        )
    };
    let (one, starts, stops) = first_pass(state(), &[0x1000, 0x1050], &[0x1018]);
    assert_eq!(
        one[&0x101f],
        [0x101f, 0x1020, 0x1022, 0x1024, 0x1026, 0x1028]
    );
    assert_eq!(starts, HashSet::from([0x1020, 0x1050]));
    assert_eq!(stops, Some(HashSet::from([0x1020, 0x1050])));
    let (_, got) = discover(state(), &[0x1000, 0x1050], &[0x1018]);
    let want = layout(&[
        (0x1000, &[0x1000, 0x1003]),
        (0x1005, &[0x1005]),
        (0x100c, &[0x100c, 0x100e]),
        (0x1014, &[0x1014, 0x1015]),
        (0x1016, &[0x1016]),
        (0x1018, &[0x1018, 0x101a]),
        (0x1050, &[0x1050, 0x1052, 0x1054, 0x1056, 0x1058]),
        (0x1070, &[0x1070]),
    ]);
    assert_eq!(got, want);
}

/// When the passes don't settle, tables don't end code and the result is the first pass's.
/// A function whose own first eight bytes are two code addresses and that jumps through
/// itself:
///   1000: b0 10 / 00 00          mov al, 10h; add [eax], al
///   1004: b4 10 / 00 00          mov ah, 10h; add [eax], al
///   1008: ff 24 85 00 10 00 00   jmp [eax*4 + 0x1000]
///   10b0: c3      10b4: c3
/// Decoded, it names 0x1000 a table; stopped there, nothing names it.
#[test]
fn passes_that_do_not_settle_leave_code_as_it_was() {
    let state = || {
        module(
            0x1000..0x3000,
            &[
                (
                    0x1000,
                    &[
                        0xb0, 0x10, 0, 0, 0xb4, 0x10, 0, 0, 0xff, 0x24, 0x85, 0x00, 0x10, 0, 0,
                    ],
                ),
                (0x10b0, &[0xc3]),
                (0x10b4, &[0xc3]),
            ],
        )
    };
    let (one, starts, stops) = first_pass(state(), &[0x1000], &[]);
    assert_eq!(starts, HashSet::from([0x1000]));
    assert_eq!(stops, Some(HashSet::from([0x1000])));
    let (_, got) = discover(state(), &[0x1000], &[]);
    assert_eq!(got, one);
    assert_eq!(
        got,
        layout(&[
            (0x1000, &[0x1000, 0x1002, 0x1004, 0x1006, 0x1008]),
            (0x10b0, &[0x10b0]),
            (0x10b4, &[0x10b4]),
        ])
    );
}

/// Only 32-bit Windows modules: a flat DOS program's discovery is one pass, as it was.
#[test]
fn flat_dos_tables_do_not_end_code() {
    let dos = || {
        let mut state = switch_module(&TAIL, &INT3S);
        if let Module::Windows(m) = &mut state.module {
            m.flat_dos = true;
        }
        state
    };
    let (one, starts, stops) = first_pass(dos(), &[0x1000], &[0x1018]);
    assert_eq!((starts, stops), (HashSet::new(), None));
    let (_, got) = discover(dos(), &[0x1000], &[0x1018]);
    assert_eq!(got, one);
    assert_eq!(got[&0x101f].len(), 10);
}
