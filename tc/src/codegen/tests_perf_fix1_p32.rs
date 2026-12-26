//! P32: looplist::unseen must recognise self-loops of rep movs / rep stos bulk forms.

use super::CodeGen;
use super::func;
use super::looplist;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeSet, HashMap};

fn check_unseen(bytes: &[u8]) -> BTreeSet<(u32, u32)> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    state.mem.write_bytes(0x1000, bytes);
    let instrs: Vec<Instr> =
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
    let mut blocks = HashMap::new();
    blocks.insert(
        0x1000,
        Block {
            name: None,
            ty: BlockType::Instrs(instrs),
        },
    );
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let f = &part.funcs[0];
    super::LOOP_BARRIER_TEST.set(Some(true));
    let r = CodeGen::new(&state, false, true, false)
        .try_ir(f, &part, &blocks)
        .unwrap();
    super::LOOP_BARRIER_TEST.set(None);
    let pieces = func::pieces(f, &blocks);
    let back = looplist::jumps_back(&pieces, &part);
    let reps = looplist::reps(f, &blocks);
    looplist::unseen(&r, &back, &reps)
}

#[test]
fn p32_rep_movs_and_rep_stos_not_reported_as_unseen_loops() {
    // rep movsd; ret
    assert!(check_unseen(&[0xf3, 0xa5, 0xc3]).is_empty());
    // mov ecx, 4; rep movsd; ret
    assert!(check_unseen(&[0xb9, 0x04, 0x00, 0x00, 0x00, 0xf3, 0xa5, 0xc3]).is_empty());
    // rep stosd; ret
    assert!(check_unseen(&[0xf3, 0xab, 0xc3]).is_empty());
    // mov ecx, 4; rep stosb; ret
    assert!(check_unseen(&[0xb9, 0x04, 0x00, 0x00, 0x00, 0xf3, 0xaa, 0xc3]).is_empty());
}
