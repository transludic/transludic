//! Far indirect calls in flat DOS programs (issue 1505): `call fword ptr [m]` pushes CS, then
//! EIP (Intel SDM CALL, far call through an m16:32), which the callee's retf or iretd pops.

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::HashMap;

/// The function-mode text of `pushfd; call <op>; ret` at 0x1000 in a 32-bit module.
fn call_function(call: &[u8], flat_dos: bool) -> String {
    let mut code = vec![0x9c];
    code.extend_from_slice(call);
    let ret_at = code.len();
    code.push(0xc3);
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos,
            ..Default::default()
        }),
        ..Default::default()
    };
    let decode = |state: &State, at: usize, len: usize| -> Vec<Instr> {
        iced_x86::Decoder::with_ip(
            32,
            &code[at..at + len],
            0x1000 + at as u64,
            iced_x86::DecoderOptions::NONE,
        )
        .into_iter()
        .map(|iced| Instr {
            ip: state.module.local_addr(iced.ip32()),
            iced,
            hint: None,
        })
        .collect()
    };
    let call_block = decode(&state, 0, ret_at);
    let ret_block = decode(&state, ret_at, 1);
    for (addr, instrs) in [(0x1000, call_block), (0x1000 + ret_at as u32, ret_block)] {
        state.blocks.insert(
            addr,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(&state, false, true, false);
    let f = part
        .funcs
        .iter()
        .find(|f| f.entry == 0x1000)
        .expect("the function at 0x1000");
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    cg.buf
}

#[test]
fn flat_dos_far_indirect_call_pushes_cs_then_eip() {
    // call fword ptr ds:[46220Eh] (FF 1D imm32): X-COM's timer handler chaining to the old
    // int 08h vector. The return address is 0x1007.
    let far = call_function(&[0xff, 0x1d, 0x0e, 0x22, 0x46, 0x00], true);
    let cs = far
        .find("push32(&mut regs, &mut mem, ctx.get_sreg(1) as u32)")
        .expect(&far);
    let eip = far.find("push32(&mut regs, &mut mem, 0x1007)").expect(&far);
    assert!(cs < eip, "CS first:\n{far}");
    // A near indirect call (FF 15 imm32) pushes EIP only.
    let near = call_function(&[0xff, 0x15, 0x0e, 0x22, 0x46, 0x00], true);
    assert!(!near.contains("get_sreg(1) as u32"), "{near}");
    assert!(
        near.contains("push32(&mut regs, &mut mem, 0x1007)"),
        "{near}"
    );
}
