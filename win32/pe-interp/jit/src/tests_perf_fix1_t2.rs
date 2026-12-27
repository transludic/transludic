//! T2: in `llvm_predicate::rounding`, the arithmetic pass seeds every entry block (including
//! return addresses and split chunks) with `Nearest` so x87 arithmetic after a call in a function
//! with `fldcw` stays inline (no `tcir_x87` call), while conversions still start with `Unknown`.

use crate::front;
use crate::ir;
use crate::llvm;
use crate::tests_tcexec_chunks::blocks_of;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, b, interp_until, load, stubs};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};
use std::collections::BTreeSet;

#[test]
fn x87_arith_after_return_address_stays_inline_while_conversion_uses_unknown() {
    let _serial = crate::tests_exec::serial();

    // Case 1: Function with `fldcw` (nearest) before a call, then x87 arithmetic after the
    // return address. The return-address block is an entry block; arithmetic must stay inline
    // (no `@tcir_x87` call) in both normal and split functions.
    let arith_asm = b(|a| {
        a.mov(word_ptr(esp - 4), 0x037fu32)?;
        a.fldcw(word_ptr(esp - 4))?;
        a.call(CODE as u64 + 0x200)?;
        a.fld(qword_ptr(esi))?;
        a.fadd(qword_ptr(esi + 8))?;
        a.fmul(qword_ptr(esi))?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    let code = assemble(&arith_asm, CODE, "t2_arith_after_call");
    let blocks = blocks_of(&code, CODE);
    assert!(blocks.len() >= 2, "expected call continuation block");
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs).unwrap();
    let mut r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();

    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    assert!(
        !ll.contains("call double @tcir_x87") && !ll.contains("call float @tcir_x87"),
        "x87 arithmetic after a return address must stay inline without @tcir_x87:\n{ll}"
    );

    // Same for a split-function piece.
    r.split = true;
    let ll_split = llvm::module_tc_target(&[&r], &|_| None, false);
    assert!(
        !ll_split.contains("call double @tcir_x87") && !ll_split.contains("call float @tcir_x87"),
        "x87 arithmetic in a split piece must stay inline without @tcir_x87:\n{ll_split}"
    );

    // Case 2: A conversion (`fistp`) after a return address in a function whose block 0 loads
    // nearest (`0x037f`) must still use `Unknown` and honor an incoming chop FCW (`0x0f7f`).
    let conv_asm = b(|a| {
        a.mov(word_ptr(esp - 4), 0x037fu32)?;
        a.fldcw(word_ptr(esp - 4))?;
        a.call(CODE as u64 + 0x200)?;
        a.fld(qword_ptr(esi))?;
        a.fistp(dword_ptr(edi))?;
        a.ret()
    });
    let conv_code = assemble(&conv_asm, CODE, "t2_conv_after_call");
    let conv_blocks = blocks_of(&conv_code, CODE);
    assert!(conv_blocks.len() >= 2);
    let ret_pc = conv_blocks[1].0;
    let conv_refs: Vec<_> = conv_blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let conv_f = front::tcfn::form(CODE, &conv_refs).unwrap();
    let conv_r = front::tcfn::lower(&conv_f).0;
    ir::verify(&conv_r).unwrap();

    let conv_ll = llvm::module_tc_target(&[&conv_r], &|_| None, false);
    let Some(m) = load(
        &conv_ll,
        &stubs(&BTreeSet::new()),
        "t2_conv_after_call",
        &[CODE],
    ) else {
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
    ctx.memory.bytes[CODE as usize..][..conv_code.len()].copy_from_slice(&conv_code);
    ctx.memory.write::<u64>(DATA, 1.9f64.to_bits());
    ctx.memory.write::<u32>(DATA + 8, 0);
    ctx.memory.write::<u32>(STACK, DONE);

    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 8;
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.cpu.fpu.control = 0x0f7f; // chop
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let w = unsafe { (m.fns[0])(stp, mem, ret_pc) };
    assert_eq!(runtime::exit_kind::unpack(w), (ir::EXIT_RET, DONE));
    let got = ctx.memory.read::<i32>(DATA + 8);

    ctx.cpu = CPU::default();
    ctx.cpu.regs.esp = STACK;
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 8;
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.cpu.fpu.control = 0x0f7f;
    ctx.memory.write::<u32>(DATA + 8, 0);
    ctx.memory.write::<u32>(STACK, DONE);
    assert_eq!(
        interp_until(&mut ctx, ret_pc, 1000, Some(DONE)).unwrap(),
        DONE
    );
    assert_eq!(got, ctx.memory.read::<i32>(DATA + 8));
    assert_eq!(got, 1);
}
