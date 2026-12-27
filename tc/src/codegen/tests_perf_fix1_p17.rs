//! P17: callflags scan must stop walking past calls that never return (`exit`, `ExitProcess`).

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, HashMap};

/// `cmp eax, ebx; jne L1; call [0x2000]; L1: jge L2; ret; L2: ret`
/// where the call at 0x1004 has `hint`.
fn run_with_call_hint(hint: &str) -> Result<callflags::Marks, String> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    let b0: &[u8] = &[0x39, 0xd8, 0x75, 0x06]; // 0x1000: cmp eax, ebx; jne 0x100a
    let b1: &[u8] = &[0xff, 0x15, 0x00, 0x20, 0x00, 0x00]; // 0x1004: call dword [0x2000]
    let b2: &[u8] = &[0x7d, 0x01]; // 0x100a: jge 0x100d
    let b3: &[u8] = &[0xc3]; // 0x100c: ret
    let b4: &[u8] = &[0xc3]; // 0x100d: ret
    let pieces: &[(u32, &[u8], Option<&str>)] = &[
        (0x1000, b0, None),
        (0x1004, b1, Some(hint)),
        (0x100a, b2, None),
        (0x100c, b3, None),
        (0x100d, b4, None),
    ];
    let mut blocks = HashMap::new();
    let mut owner = BTreeMap::new();
    for &(pc, bytes, h) in pieces {
        state.mem.write_bytes(pc, bytes);
        let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: h.map(str::to_string),
            })
            .collect();
        blocks.insert(
            pc,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
        owner.insert(pc, 0x1000);
    }
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: blocks.len(),
        funcs: vec![Func {
            entry: 0x1000,
            blocks: pieces.iter().map(|p| p.0).collect(),
        }],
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
    let r = cg.try_ir(&part.funcs[0], &part, &blocks).unwrap();
    ir.regions.push(r);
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
fn p17_noreturn_calls_stop_flag_scan() {
    for hint in [
        "msvcrt::exit_stdcall",
        "kernel32::ExitProcess_stdcall",
        "msvcrt::abort_stdcall",
    ] {
        let res = run_with_call_hint(hint);
        assert!(res.is_ok(), "{hint} does not return: {res:?}");
    }
    // Control: a returning Windows call followed by jge must still fail.
    let err = run_with_call_hint("kernel32::GetTickCount_stdcall").unwrap_err();
    assert!(err.contains("at 0x1004,"), "{err}");
}
