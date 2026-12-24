//! tc's code for a function whose code ends at a jump table (gather/tables.rs; deusex-web
//! issue 2968): its last block falls through, or its call returns, to an address that has no
//! block: the table's, or that of the padding before it. Rust mode leaves through
//! `ctx.dispatch`, the IR with an exit of kind EXIT_NEXT, so both hand the address to the
//! runtime's dispatch (the interpreter, there being no function): what would run if the
//! program ever got there. The function is lowered.

use super::CodeGen;
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule, ir};
use std::collections::HashMap;

/// The switch of gather/tests_tables.rs and, at 0x1018, eight bytes of code that end at its
/// table (0x1020: the case addresses 100c, 100f, 1011, 1013), discovered as tc does:
///   1000: 83 f8 03               cmp eax, 3
///   1003: 77 11                  ja 0x1016
///   1005: ff 24 85 20 10 00 00   jmp [eax*4 + 0x1020]
///   100c: 31 c0 / c3    100f: 40 / c3    1011: 48 / c3    1013: f7 d8 / c3    1016: c3
///   1030: cc x 16                int3 after the table
///   1040: c3                     the callee
fn discovered(tail: &[u8; 8], candidates: &[u32]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x3000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    let pieces: [(u32, &[u8]); 5] = [
        (
            0x1000,
            &[
                0x83, 0xf8, 0x03, 0x77, 0x11, 0xff, 0x24, 0x85, 0x20, 0x10, 0, 0, 0x31, 0xc0, 0xc3,
                0x40, 0xc3, 0x48, 0xc3, 0xf7, 0xd8, 0xc3, 0xc3, 0xcc,
            ],
        ),
        (0x1018, tail),
        (
            0x1020,
            &[
                0x0c, 0x10, 0, 0, 0x0f, 0x10, 0, 0, 0x11, 0x10, 0, 0, 0x13, 0x10, 0, 0,
            ],
        ),
        (0x1030, &[0xcc; 16]),
        (0x1040, &[0xc3]),
    ];
    for (at, bytes) in pieces {
        state.mem.write_bytes(at, bytes);
    }
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(0x1000))],
        candidates: candidates.to_vec(),
        ..Default::default()
    });
    state
}

/// The function at 0x1018 in both modes: its blocks (every block from 0x1018 to the table's
/// end, none of which starts another function), its Rust text and its IR. Every function of
/// the module is lowered.
fn tail_function(tail: &[u8; 8], candidates: &[u32]) -> (Vec<u32>, String, ir::Region) {
    let state = discovered(tail, candidates);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    // The blocks from 0x1018 to the table's end, all the one function's.
    let mut blocks: Vec<u32> = state.blocks.keys().copied().collect();
    blocks.retain(|a| (0x1018..0x1030).contains(a));
    blocks.sort();
    assert!(
        part.funcs
            .iter()
            .all(|f| f.entry == 0x1018 || !(0x1018..0x1030).contains(&f.entry)),
        "a function between 0x1018 and the table's end"
    );
    let f = part
        .funcs
        .iter()
        .find(|f| f.entry == 0x1018)
        .expect("the function at 0x1018");
    let cg = CodeGen::new(&state, false, false, false);
    for g in &part.funcs {
        if let Err(e) = cg.try_ir(g, &part, &state.blocks) {
            panic!("function {:#x} stays Rust: {e:?}", g.entry);
        }
    }
    let region = cg.try_ir(f, &part, &state.blocks).unwrap();
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    assert_eq!(f.blocks.iter().copied().collect::<Vec<u32>>(), blocks);
    (blocks, cg.buf, region)
}

/// The exits of `r` that leave for the interpreter at a constant address: (kind, address).
fn exits_to(r: &ir::Region) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for b in &r.blocks {
        for op in &b.ops {
            let (ir::Op::Br(ir::Target::Out(e)) | ir::Op::BrIf(_, ir::Target::Out(e))) = op else {
                continue;
            };
            if let Some(ir::Op::Const(pc)) = b.ops.get(e.pc as usize) {
                out.push((e.kind, *pc));
            }
        }
    }
    out
}

/// The calls of `r`: (return address, the block the call continues in, the exit after it).
fn calls_of(r: &ir::Region) -> Vec<(u32, Option<u32>, u32)> {
    let ops = r.blocks.iter().flat_map(|b| &b.ops);
    ops.filter_map(|op| match op {
        ir::Op::Call(c) => Some((c.exit.next, c.cont, c.after)),
        _ => None,
    })
    .collect()
}

/// push 1; call 0x1040; nop (6a 01 / e8 21 00 00 00 / 90): the nop is padding before the
/// table, no block and no function, also when a scan names it as code. The call returns to it
/// through dispatch.
#[test]
fn padding_before_a_table_is_no_function() {
    for candidates in [&[0x1018][..], &[0x1018, 0x101f]] {
        let (blocks, rust, region) =
            tail_function(&[0x6a, 0x01, 0xe8, 0x21, 0, 0, 0, 0x90], candidates);
        assert_eq!(blocks, [0x1018]);
        assert!(rust.contains("if ret != 0x101f"), "{rust}");
        assert!(rust.contains("return ctx.dispatch(0x101f);"), "{rust}");
        assert_eq!(calls_of(&region), [(0x101f, None, ir::EXIT_NEXT)]);
    }
}

/// push 1; nop; call 0x1040 (6a 01 / 90 / e8 20 00 00 00): the call's return address is the
/// table's.
#[test]
fn call_before_a_table_returns_through_dispatch() {
    let (blocks, rust, region) = tail_function(&[0x6a, 0x01, 0x90, 0xe8, 0x20, 0, 0, 0], &[0x1018]);
    assert_eq!(blocks, [0x1018]);
    assert!(rust.contains("if ret != 0x1020"), "{rust}");
    assert!(rust.contains("return ctx.dispatch(0x1020);"), "{rust}");
    assert_eq!(calls_of(&region), [(0x1020, None, ir::EXIT_NEXT)]);
}

/// push 1; call 0x1040; inc eax (6a 01 / e8 21 00 00 00 / 40): the inc is the function's
/// second block, and falls into the table's address through dispatch.
#[test]
fn code_before_a_table_leaves_through_dispatch() {
    let (blocks, rust, region) = tail_function(&[0x6a, 0x01, 0xe8, 0x21, 0, 0, 0, 0x40], &[0x1018]);
    assert_eq!(blocks, [0x1018, 0x101f]);
    assert!(rust.contains("return ctx.dispatch(0x1020);"), "{rust}");
    assert!(exits_to(&region).contains(&(ir::EXIT_NEXT, 0x1020)));
}
