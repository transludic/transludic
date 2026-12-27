//! P18: functions that stop or are not lowered must not pollute a callee's `after` set.

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, Steps, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, HashMap};

type Code<'a> = &'a [(u32, &'a [(u32, &'a [u8])])];

fn run_marks(code: Code, rust: &[u32], steps: Option<Steps>) -> Result<callflags::Marks, String> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ir_steps: steps,
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    for &(pc, bytes) in code.iter().flat_map(|f| f.1) {
        state.mem.write_bytes(pc, bytes);
    }
    let mut blocks = HashMap::new();
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for &(entry, body) in code {
        for &(pc, bytes) in body {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            blocks.insert(
                pc,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
            owner.insert(pc, entry);
        }
        funcs.push(Func {
            entry,
            blocks: body.iter().map(|c| c.0).collect(),
        });
    }
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: blocks.len(),
        funcs,
        owner,
        split: HashMap::new(),
    };
    let mut cg = CodeGen::new(&state, false, false, false);
    if let super::flaglive::CallFlags::Readers { entry, ret } =
        super::func::flag_modes(&part, &blocks, &Default::default())
    {
        cg.ir_call_flags = Some((entry, ret));
    }
    let mut ir = Ir::default();
    for f in part.funcs.iter().filter(|f| !rust.contains(&f.entry)) {
        let r = cg.try_ir(f, &part, &blocks).unwrap();
        ir.regions.push(r);
        ir.steps.extend(cg.step_sites(f, &part, &blocks));
    }
    callflags::marks(
        &ir,
        &part,
        &blocks,
        &[],
        &[],
        &HashMap::new(),
        cg.ir_call_flags.as_ref(),
        &Default::default(),
    )
}

#[test]
fn p18_stopping_caller_does_not_blame_unrelated_callee() {
    const G: u32 = 0x1000;
    const STOPPER: u32 = 0x1040;
    // G: call eax; ret (valid lowered function)
    let g: &[(u32, &[u8])] = &[(G, &[0xff, 0xd0]), (G + 2, &[0xc3])];
    // STOPPER: sldt eax (Kind::Stops); call G; jc +1; ret; ret
    let mut call_g = vec![0xe8];
    call_g.extend(G.wrapping_sub(STOPPER + 3 + 5).to_le_bytes());
    let stopper: &[(u32, &[u8])] = &[
        (STOPPER, &[0x0f, 0x00, 0xc0]),
        (STOPPER + 3, &call_g),
        (STOPPER + 8, &[0x72, 0x01]),
        (STOPPER + 10, &[0xc3]),
        (STOPPER + 11, &[0xc3]),
    ];
    let res = run_marks(&[(G, g), (STOPPER, stopper)], &[], Some(Steps::default()));
    assert!(res.is_ok(), "stopping caller must not fail on G: {res:?}");
}

#[test]
fn p18_unlowered_caller_does_not_blame_unrelated_callee() {
    const G: u32 = 0x1000;
    const READER: u32 = 0x1020;
    const UNLOWERED: u32 = 0x1040;
    // G: call eax; ret (valid lowered function)
    let g: &[(u32, &[u8])] = &[(G, &[0xff, 0xd0]), (G + 2, &[0xc3])];
    // UNLOWERED (stays in Rust mode): call G; ret
    let mut call_g = vec![0xe8];
    call_g.extend(G.wrapping_sub(UNLOWERED + 5).to_le_bytes());
    let unlowered: &[(u32, &[u8])] = &[(UNLOWERED, &call_g), (UNLOWERED + 5, &[0xc3])];
    // READER (lowered): call UNLOWERED; jc +1; ret; ret
    let mut call_u = vec![0xe8];
    call_u.extend(UNLOWERED.wrapping_sub(READER + 5).to_le_bytes());
    let reader: &[(u32, &[u8])] = &[
        (READER, &call_u),
        (READER + 5, &[0x72, 0x01]),
        (READER + 7, &[0xc3]),
        (READER + 8, &[0xc3]),
    ];
    let err = run_marks(
        &[(G, g), (READER, reader), (UNLOWERED, unlowered)],
        &[UNLOWERED],
        None,
    )
    .unwrap_err();
    assert!(
        !err.contains("function 0x1000:"),
        "G must not be blamed through unlowered caller: {err}"
    );
}
