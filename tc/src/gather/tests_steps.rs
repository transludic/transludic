//! A block ends at an instruction tc IR mode leaves to an interpreter step (steps.rs;
//! deusex-web issue 2958). The expected blocks (start -> the addresses of its instructions)
//! are what the code's x86 encodings say, cut after the stepped instructions.

use super::tests_tables::{Layout, gather, layout, layout_of, module};
use crate::codegen::Steps;
use crate::{Module, State};

/// A function with a loop, and one it calls:
///   401000: 33 c9            xor ecx, ecx
///   401002: 8b 06            mov eax, [esi]           the loop
///   401004: 0f 00 e0         verr ax                  no lowering
///   401007: 75 01            jne 0x40100a
///   401009: 41               inc ecx
///   40100a: 46               inc esi
///   40100b: 4a               dec edx
///   40100c: 75 f4            jne 0x401002
///   40100e: e8 0d 00 00 00   call 0x401020
///   401013: c3               ret
///   401020: 0f 00 e0         verr ax
///   401023: 0f 00 e1         verr cx
///   401026: 90               nop
///   401027: c3               ret
const LOOP: [u8; 20] = [
    0x33, 0xc9, 0x8b, 0x06, 0x0f, 0x00, 0xe0, 0x75, 0x01, 0x41, 0x46, 0x4a, 0x75, 0xf4, 0xe8, 0x0d,
    0x00, 0x00, 0x00, 0xc3,
];
const CALLED: [u8; 8] = [0x0f, 0x00, 0xe0, 0x0f, 0x00, 0xe1, 0x90, 0xc3];

/// Discovery with `steps`: the blocks, and the addresses made function entries.
fn discover(steps: Option<Steps>, dos: bool) -> (Layout, Vec<u32>) {
    let mut state = module(
        0x401000..0x402000,
        &[(0x401000, &LOOP), (0x401020, &CALLED)],
    );
    if let Module::Windows(m) = &mut state.module {
        m.flat_dos = dos;
    }
    state.ir_steps = steps;
    let g = gather(&mut state, &[0x401000], &[]);
    state.gather(g);
    (layout_of(state.blocks.iter()), state.entries)
}

fn whole() -> Layout {
    layout(&[
        (0x401000, &[0x401000]),
        (0x401002, &[0x401002, 0x401004, 0x401007]),
        (0x401009, &[0x401009]),
        (0x40100a, &[0x40100a, 0x40100b, 0x40100c]),
        (0x40100e, &[0x40100e]),
        (0x401013, &[0x401013]),
        (0x401020, &[0x401020, 0x401023, 0x401026, 0x401027]),
    ])
}

fn steps(interp: bool, forced: &[u32]) -> Option<Steps> {
    Some(Steps {
        interp,
        forced: forced.iter().copied().collect(),
    })
}

/// Each verr ends its block; the code after it is a block, not a function's entry.
#[test]
fn a_block_ends_at_a_step() {
    let mut want = whole();
    want.extend(layout(&[
        (0x401002, &[0x401002, 0x401004]),
        (0x401007, &[0x401007]),
        (0x401020, &[0x401020]),
        (0x401023, &[0x401023]),
        (0x401026, &[0x401026, 0x401027]),
    ]));
    let (got, entries) = discover(steps(true, &[]), false);
    assert_eq!(got, want);
    assert_eq!(entries, [0u32; 0]);
}

/// No split without steps: neither in an ordinary build, nor where the functions that would
/// need them stay in Rust mode, nor in a DOS program.
#[test]
fn blocks_stay_whole_without_steps() {
    assert_eq!(discover(None, false).0, whole());
    assert_eq!(discover(steps(false, &[]), false).0, whole());
    assert_eq!(discover(steps(true, &[]), true).0, whole());
}

/// TC_IR_STEP: an instruction the IR lowers, in the middle of a block (inc esi), and one that
/// ends its block already (the call), which changes nothing.
#[test]
fn a_block_ends_at_a_forced_step() {
    let mut want = whole();
    want.extend(layout(&[
        (0x40100a, &[0x40100a]),
        (0x40100b, &[0x40100b, 0x40100c]),
    ]));
    assert_eq!(discover(steps(false, &[0x40100a, 0x40100e]), false).0, want);
}

/// State::default() steps nothing.
#[test]
fn no_steps_by_default() {
    assert!(State::default().ir_steps.is_none());
}
