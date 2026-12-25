//! IR mode lowers a function with loop-barrier heads (deusex-web issue 2734; it refused them:
//! "loop barrier"). `ir::Op::Barrier` heads exactly the blocks that Rust mode starts with
//! `runtime::loop_barrier();` (func.rs gen_block: func::barrier_heads, with TC_LOOP_BARRIER on
//! and not in a flat DOS module), as each such block's first op.

use super::CodeGen;
use super::tests_x87p::state;
use crate::ir::Op;
use std::collections::{BTreeSet, HashMap};

const RUST: &str = "runtime::loop_barrier();";

/// The function at 0x1000 and its callee at 0x1100. Three loops:
/// - 0x1000: a wait on a word at a fixed address (a head: another thread may write it);
/// - 0x1009: a counted loop that stores through a pointer (no head: func.rs barrier_heads
///   leaves those to LLVM);
/// - 0x1011: a loop around a call (a head).
fn code() -> Vec<(u32, Vec<u8>)> {
    vec![
        // cmp dword [0C0000h], 0; je 1000h
        (
            0x1000,
            vec![0x83, 0x3d, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x74, 0xf7],
        ),
        // mov [esi], ecx; add esi, 4; dec ecx; jnz 1009h
        (0x1009, vec![0x89, 0x0e, 0x83, 0xc6, 0x04, 0x49, 0x75, 0xf8]),
        // call 1100h
        (0x1011, vec![0xe8, 0xea, 0x00, 0x00, 0x00]),
        // test eax, eax; jnz 1011h
        (0x1016, vec![0x85, 0xc0, 0x75, 0xf7]),
        // ret
        (0x101a, vec![0xc3]),
        // xor eax, eax; ret
        (0x1100, vec![0x31, 0xc0, 0xc3]),
    ]
}

/// For the function at 0x1000, translated with or without TC_LOOP_BARRIER in a Win32 or a flat
/// DOS module: func::barrier_heads, how many barriers its Rust-mode text has, and the blocks of
/// the lowered region whose first op is `Op::Barrier` (with no other `Op::Barrier` anywhere).
fn heads(dos: bool, barriers: bool) -> (BTreeSet<u32>, usize, BTreeSet<u32>) {
    let code = code();
    let refs: Vec<(u32, &[u8])> = code.iter().map(|(a, b)| (*a, &b[..])).collect();
    let state = state(dos, &refs);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    assert_eq!(
        f.blocks.iter().copied().collect::<Vec<_>>(),
        [0x1000, 0x1009, 0x1011, 0x1016, 0x101a]
    );
    let named = super::func::barrier_heads(&state.module, f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(Some(barriers));
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    let text = cg.buf.clone();
    let r = CodeGen::new(&state, false, true, false).try_ir(f, &part, &state.blocks);
    super::LOOP_BARRIER_TEST.set(None);
    let r = r.unwrap_or_else(|e| panic!("dos {dos}, barriers {barriers}: not lowered: {e:?}"));
    let rust = text.matches(RUST).count();
    let mut ir = BTreeSet::new();
    for b in &r.blocks {
        let at: Vec<usize> = (0..b.ops.len())
            .filter(|&i| matches!(b.ops[i], Op::Barrier))
            .collect();
        match at[..] {
            [] => {}
            // Nothing that reads or writes guest memory, calls or leaves comes before it.
            [i] => {
                assert!(
                    b.ops[..i]
                        .iter()
                        .all(|op| matches!(op, Op::Param(_) | Op::Const(_) | Op::LoadState(_))),
                    "block {:#x}: {:?}",
                    b.pc,
                    &b.ops[..=i]
                );
                assert!(ir.insert(b.pc), "two blocks at {:#x}", b.pc);
            }
            _ => panic!("block {:#x}: {} barriers", b.pc, at.len()),
        }
    }
    (named.into_iter().collect(), rust, ir)
}

#[test]
fn the_ir_has_a_barrier_where_rust_mode_has_one() {
    let (named, rust, ir) = heads(false, true);
    assert_eq!(named, BTreeSet::from([0x1000, 0x1011]));
    assert_eq!(rust, 2);
    assert_eq!(ir, named);
}

#[test]
fn no_barrier_with_barriers_off() {
    let (named, rust, ir) = heads(false, false);
    // The heads are still what barrier_heads names: nothing asks it.
    assert_eq!(named, BTreeSet::from([0x1000, 0x1011]));
    assert_eq!((rust, ir), (0, BTreeSet::new()));
}

/// A flat DOS module has none in either mode (its threads are the DOS extender's, one at a
/// time), and IR mode no longer refuses its functions with such loops.
#[test]
fn no_barrier_in_a_flat_dos_module() {
    let (_, rust, ir) = heads(true, true);
    assert_eq!((rust, ir), (0, BTreeSet::new()));
}

/// Web builds (`--target wasm`) always run in Turn mode, so loop barriers default to off there
/// while remaining on by default for native builds (unless TC_LOOP_BARRIER/TC_ATOMICS overrides).
#[test]
fn wasm_target_defaults_barriers_off() {
    if std::env::var_os("TC_LOOP_BARRIER").is_some()
        || std::env::var("TC_ATOMICS").as_deref() == Ok("0")
    {
        return;
    }
    super::LOOP_BARRIER_TEST.set(None);
    assert!(!super::func::loop_barriers_for(Some(super::Target::Wasm)));
    assert!(super::func::loop_barriers_for(Some(super::Target::Native)));
    assert!(super::func::loop_barriers_for(None));
}
