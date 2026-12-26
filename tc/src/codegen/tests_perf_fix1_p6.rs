//! P6: an unresolved pointer call plus an unrelated address-taken function that reads flags at
//! entry warns instead of failing the build.

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, HashMap};

type Code<'a> = &'a [(u32, &'a [(u32, &'a [u8])])];

fn run_marks(code: Code) -> Result<callflags::Marks, String> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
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
        trimmed_jump_targets: Default::default(),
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
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &blocks).unwrap();
        ir.regions.push(r);
    }
    let image: Vec<u8> = code.iter().flat_map(|f| f.0.to_le_bytes()).collect();
    let exports: Vec<u32> = code.iter().map(|f| f.0).collect();
    callflags::marks(
        &ir,
        &part,
        &blocks,
        &image,
        &exports,
        None,
        &HashMap::new(),
        cg.ir_call_flags.as_ref(),
        &Default::default(),
    )
}

#[test]
fn p6_unrelated_pointer_call_and_flag_reader_warns_not_fails() {
    const ADD: u32 = 0x1000;
    const PASSER: u32 = 0x1040;
    const ADC: u32 = 0x1060;
    let add: &[(u32, &[u8])] = &[(ADD, &[0x83, 0xc0, 0x01, 0xc3])]; // add eax, 1; ret
    let passer: &[(u32, &[u8])] = &[(PASSER, &[0xff, 0xd0]), (PASSER + 2, &[0xc3])]; // call eax; ret
    let adc: &[(u32, &[u8])] = &[(ADC, &[0x83, 0xd0, 0x00, 0xc3])]; // adc eax, 0; ret
    let m = run_marks(&[(ADD, add), (PASSER, passer), (ADC, adc)])
        .expect("must warn instead of failing build");
    assert!(
        m.warnings
            .iter()
            .any(|w| w.contains("function 0x1060") && w.contains("CF")),
        "warning must name function and flag: {:?}",
        m.warnings
    );
}
