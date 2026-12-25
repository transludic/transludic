//! T1: `target()`'s `live_lo16` partial-register pass-through (`llvm.rs`) must skip `prev` when
//! `self.fold.skip` contains `prev`, so a load folded into a high-half mask never emits an
//! undefined SSA name.

use crate::front;
use crate::ir;
use crate::llvm;
use crate::tests_tcexec_chunks::blocks_of;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, b, interp_until, load, stubs};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::BTreeSet;

#[test]
fn live_lo16_passthrough_does_not_reference_folded_load() {
    let _serial = crate::tests_exec::serial();

    // `mov eax, [esi]; mov ax, cx; jmp L` where `L` overwrites `ax` before reading `eax`.
    // `mov eax, [esi]` is folded into `and(load, 0xffff_0000)` (`fold.skip` contains the load);
    // `live_lo16` marks `L`'s `eax` as high-half-only. Without the `!fold.skip.contains` guard,
    // `target()` substitutes the skipped load's SSA name and emits invalid LLVM IR.
    let asm = b(|a| {
        let mut target = a.create_label();
        a.mov(eax, dword_ptr(esi))?;
        a.mov(ax, cx)?;
        a.jmp(target)?;
        a.nop()?;
        a.set_label(&mut target)?;
        a.mov(ax, dx)?;
        a.ret()
    });
    let code = assemble(&asm, CODE, "t1_folded_lo16");
    let blocks = blocks_of(&code, CODE);
    assert!(blocks.len() >= 2, "expected at least 2 blocks");
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs).unwrap();
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();

    // Compile with LLVM (both portable and target forms): llc rejects undefined SSA names.
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "t1_folded_lo16", &[CODE]) else {
        return;
    };

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    ctx.memory.write::<u32>(DATA, 0xabcd_1234);

    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.ecx = 0x0000_5678;
    ctx.cpu.regs.edx = 0x0000_9999;
    ctx.memory.write::<u32>(STACK, DONE);
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let w = unsafe { (m.fns[0])(stp, mem, CODE) };
    assert_eq!(runtime::exit_kind::unpack(w), (ir::EXIT_RET, DONE));
    let got = ctx.cpu.regs.eax;

    // Interpreter oracle.
    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.ecx = 0x0000_5678;
    ctx.cpu.regs.edx = 0x0000_9999;
    ctx.memory.write::<u32>(STACK, DONE);
    assert_eq!(
        interp_until(&mut ctx, CODE, 1000, Some(DONE)).unwrap(),
        DONE
    );
    assert_eq!(got, ctx.cpu.regs.eax);
    assert_eq!(got, 0xabcd_9999);
}
