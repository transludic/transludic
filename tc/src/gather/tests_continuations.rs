//! Catch-block continuations start a block (continuations.rs; deusex-web issue 2968). The
//! function and its catch block are llvm-test-suite's Shootout-C++ except as Visual C++ 7.1
//! compiled it; the rest is laid out by its x86 encodings. Each test compares the blocks
//! discovery ends with (start -> the addresses of its instructions) with what the encodings
//! say.

use super::Gather;
use super::tests_tables::{Layout, gather, layout, layout_of, module};
use crate::{Module, State};

/// The function at 0x401150 (its try body is the call at 0x40117c):
///   401150: 55                      push ebp
///   401151: 8b ec                   mov ebp, esp
///   401153: 6a ff                   push -1
///   401155: 68 70 fd 40 00          push 0x40fd70
///   40115a: 64 a1 00 00 00 00       mov eax, fs:[0]
///   401160: 50                      push eax
///   401161: 64 89 25 00 00 00 00    mov fs:[0], esp
///   401168: 83 ec 08                sub esp, 8
///   40116b: 8b 45 08                mov eax, [ebp+8]
///   40116e: 53 / 56 / 57            push ebx; push esi; push edi
///   401171: 89 65 f0                mov [ebp-10h], esp
///   401174: 50                      push eax
///   401175: c7 45 fc 00 00 00 00    mov dword [ebp-4], 0
///   40117c: e8 7f ff ff ff          call 0x401100
///   401181: 83 c4 04                add esp, 4
///   401184: 8b 4d f4                mov ecx, [ebp-0ch]        the catch block returns here
///   401187: 5f / 5e                 pop edi; pop esi
///   401189: 64 89 0d 00 00 00 00    mov fs:[0], ecx
///   401190: 5b                      pop ebx
///   401191: 8b e5                   mov esp, ebp
///   401193: 5d                      pop ebp
///   401194: c3                      ret
const FUNCTION: [u8; 69] = [
    0x55, 0x8b, 0xec, 0x6a, 0xff, 0x68, 0x70, 0xfd, 0x40, 0x00, 0x64, 0xa1, 0, 0, 0, 0, 0x50, 0x64,
    0x89, 0x25, 0, 0, 0, 0, 0x83, 0xec, 0x08, 0x8b, 0x45, 0x08, 0x53, 0x56, 0x57, 0x89, 0x65, 0xf0,
    0x50, 0xc7, 0x45, 0xfc, 0, 0, 0, 0, 0xe8, 0x7f, 0xff, 0xff, 0xff, 0x83, 0xc4, 0x04, 0x8b, 0x4d,
    0xf4, 0x5f, 0x5e, 0x64, 0x89, 0x0d, 0, 0, 0, 0, 0x5b, 0x8b, 0xe5, 0x5d, 0xc3,
];
/// Its catch block:
///   401195: ff 05 00 62 41 00       inc dword [0x416200]
///   40119b: b8 84 11 40 00          mov eax, 0x401184
///   4011a0: c3                      ret
const CATCH: [u8; 12] = [
    0xff, 0x05, 0x00, 0x62, 0x41, 0x00, 0xb8, 0x84, 0x11, 0x40, 0x00, 0xc3,
];
/// Another function, not the program's:
///   401200: 55                      push ebp
///   401201: 8b ec                   mov ebp, esp
///   401203: 33 c0                   xor eax, eax
///   401205: 40                      inc eax
///   401206: 5d                      pop ebp
///   401207: c3                      ret
const OTHER: [u8; 8] = [0x55, 0x8b, 0xec, 0x33, 0xc0, 0x40, 0x5d, 0xc3];

/// The two, a ret at 0x401100 for the function the try body calls, OTHER, and `more`. The module
/// has a relocated word (of data): without relocations every operand that is an instruction's
/// address splits its block (taken.rs), and these tests are of the ones that do in any module.
fn program(more: &[(u32, &[u8])]) -> State {
    let mut pieces: Vec<(u32, &[u8])> = vec![
        (0x401100, &[0xc3]),
        (0x401150, &FUNCTION),
        (0x401195, &CATCH),
        (0x401200, &OTHER),
    ];
    pieces.extend_from_slice(more);
    let mut state = module(0x401000..0x402000, &pieces);
    if let Module::Windows(m) = &mut state.module {
        m.reloc_data = vec![(0x401157, 0x40fd70)];
    }
    state
}

/// Discovery with --scan-immediates (or without): the blocks, and the addresses made function
/// entries whatever reaches them.
fn discover(
    mut state: State,
    scan_immediates: bool,
    entries: &[u32],
    candidates: &[u32],
) -> (Layout, Vec<u32>) {
    let g = Gather {
        scan_immediates,
        ..gather(&mut state, entries, candidates)
    };
    state.gather(g);
    (layout_of(state.blocks.iter()), state.entries)
}

/// The blocks of FUNCTION's code after the call (one, or split at 0x401184), with the rest of
/// the program's: the callee, the function up to its call, the catch block and OTHER whole.
fn blocks(split: bool, other: &[(u32, &[u32])]) -> Layout {
    let mut want = layout(&[
        (0x401100, &[0x401100]),
        (
            0x401150,
            &[
                0x401150, 0x401151, 0x401153, 0x401155, 0x40115a, 0x401160, 0x401161, 0x401168,
                0x40116b, 0x40116e, 0x40116f, 0x401170, 0x401171, 0x401174, 0x401175, 0x40117c,
            ],
        ),
        (0x401195, &[0x401195, 0x40119b, 0x4011a0]),
    ]);
    let tail = [
        0x401184, 0x401187, 0x401188, 0x401189, 0x401190, 0x401191, 0x401193, 0x401194,
    ];
    if split {
        want.insert(0x401181, vec![0x401181]);
        want.insert(0x401184, tail.to_vec());
    } else {
        want.insert(0x401181, [&[0x401181][..], &tail].concat());
    }
    want.extend(layout(other));
    want
}

const OTHER_WHOLE: (u32, &[u32]) = (
    0x401200,
    &[0x401200, 0x401201, 0x401203, 0x401205, 0x401206, 0x401207],
);

/// The catch block (found by a scan, as the program's is: its address is in the function's
/// exception tables) returns 0x401184, the second instruction of the block after the call.
/// That block is split there. The new block is not made a function entry: the add before it
/// falls into it. Without --scan-immediates the blocks are as they were.
#[test]
fn catch_continuation_starts_a_block() {
    let (got, entries) = discover(program(&[]), true, &[0x401150, 0x401200], &[0x401195]);
    assert_eq!(got, blocks(true, &[OTHER_WHOLE]));
    assert!(!entries.contains(&0x401184), "{entries:x?}");
    let (got, _) = discover(program(&[]), false, &[0x401150, 0x401200], &[0x401195]);
    assert_eq!(got, blocks(false, &[OTHER_WHOLE]));
}

/// The same blocks when the catch block is decoded first and its function is not yet known:
/// the returned address is then a scan hit outside any block and is decoded from there
/// (push 0x401150; ret at 0x4011b0, 68 50 11 40 00 / c3, is what names the function, after
/// the catch block named 0x401184).
#[test]
fn continuation_seen_before_its_function() {
    let state = program(&[(0x4011b0, &[0x68, 0x50, 0x11, 0x40, 0x00, 0xc3])]);
    let (got, entries) = discover(state, true, &[0x401195, 0x4011b0, 0x401200], &[]);
    assert_eq!(
        got,
        blocks(true, &[OTHER_WHOLE, (0x4011b0, &[0x4011b0, 0x4011b5])])
    );
    assert!(!entries.contains(&0x401184), "{entries:x?}");
}

/// A catch block of another function: code at 0x4011c0 that returns 0x401205, OTHER's inc eax
/// (b8 05 12 40 00 / c3). OTHER's block is split there, and 0x401205 is not a function entry.
#[test]
fn continuation_in_another_function() {
    let state = program(&[(0x4011c0, &[0xb8, 0x05, 0x12, 0x40, 0x00, 0xc3])]);
    let (got, entries) = discover(state, true, &[0x401150, 0x401200], &[0x401195, 0x4011c0]);
    let want = blocks(
        true,
        &[
            (0x4011c0, &[0x4011c0, 0x4011c5]),
            (0x401200, &[0x401200, 0x401201, 0x401203]),
            (0x401205, &[0x401205, 0x401206, 0x401207]),
        ],
    );
    assert_eq!(got, want);
    assert!(
        !entries.contains(&0x401205) && !entries.contains(&0x401184),
        "{entries:x?}"
    );
}

/// What does not split a block, each as the code at 0x4011c0:
/// - mov eax, 0x401200; ret (b8 00 12 40 00 / c3): a block starts there already;
/// - mov eax, 0x401202; ret: the middle of mov ebp, esp, not an instruction;
/// - mov ecx, 0x401205; ret (b9 ...): not what a catch block returns;
/// - mov eax, 0x401205; nop; ret: not returned at once;
/// - push 0x401205; ret (68 ...): not a mov.
#[test]
fn other_immediates_do_not_split() {
    let codes: [&[u8]; 5] = [
        &[0xb8, 0x00, 0x12, 0x40, 0x00, 0xc3],
        &[0xb8, 0x02, 0x12, 0x40, 0x00, 0xc3],
        &[0xb9, 0x05, 0x12, 0x40, 0x00, 0xc3],
        &[0xb8, 0x05, 0x12, 0x40, 0x00, 0x90, 0xc3],
        &[0x68, 0x05, 0x12, 0x40, 0x00, 0xc3],
    ];
    for code in codes {
        let state = program(&[(0x4011c0, code)]);
        let (got, _) = discover(state, true, &[0x401150, 0x401200], &[0x401195, 0x4011c0]);
        let last = 0x4011c0 + code.len() as u32 - 1;
        let at_c0: Vec<u32> = if code.len() == 7 {
            vec![0x4011c0, 0x4011c5, last]
        } else {
            vec![0x4011c0, last]
        };
        let mut want = blocks(true, &[OTHER_WHOLE]);
        want.insert(0x4011c0, at_c0);
        assert_eq!(got, want, "{code:x?}");
    }
}

/// Without relocations every whole operand that is the address of an instruction in a block splits
/// it, --scan-immediates or not: the code may go there (taken.rs). Here mov ecx, 0x401205; ret, and
/// the catch block's mov eax, 0x401184.
#[test]
fn without_relocations_any_operand_splits() {
    for scan_immediates in [false, true] {
        let mut state = program(&[(0x4011c0, &[0xb9, 0x05, 0x12, 0x40, 0x00, 0xc3])]);
        if let Module::Windows(m) = &mut state.module {
            m.reloc_data.clear();
        }
        let entries = [0x401150, 0x401200, 0x4011c0];
        let (got, entries) = discover(state, scan_immediates, &entries, &[0x401195]);
        let want = blocks(
            true,
            &[
                (0x4011c0, &[0x4011c0, 0x4011c5]),
                (0x401200, &[0x401200, 0x401201, 0x401203]),
                (0x401205, &[0x401205, 0x401206, 0x401207]),
            ],
        );
        assert_eq!(got, want, "{scan_immediates}");
        assert!(!entries.contains(&0x401205), "{entries:x?}");
    }
}

/// Only 32-bit Windows modules: a flat DOS program's blocks are as they were.
#[test]
fn flat_dos_blocks_are_not_split() {
    let mut state = program(&[]);
    if let Module::Windows(m) = &mut state.module {
        m.flat_dos = true;
    }
    let (got, _) = discover(state, true, &[0x401150, 0x401200], &[0x401195]);
    assert_eq!(got, blocks(false, &[OTHER_WHOLE]));
}
