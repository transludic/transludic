//! P24: rounding-mode analysis (`llvm_predicate.rs`) must seed every entry block with an unknown
//! rounding mode so entering a middle entry directly honors the caller's FCW instead of assuming
//! the mode set by block 0.

use crate::front;
use crate::ir;
use crate::llvm;
use crate::tests_tcexec_body::{at, link_regions};
use crate::tests_tcexec_chunks::{blocks_of, lower};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, STACK, assemble, b, diff, init, interp_until, load, out, stubs,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};
use std::collections::BTreeSet;

#[test]
fn middle_entry_honors_incoming_fcw_instead_of_block0_fldcw() {
    let _serial = crate::tests_exec::serial();

    // Case 1 (portable `fn_X`): block 0 loads nearest (`0x037f`), jumps to block 1 (`b1`) which
    // runs `fld qword [esi]; fistp dword [edi]; ret`. Entering `b1` directly with FCW = chop
    // (`0x0f7f`) and input 1.9 must store 1 (truncated), not 2 (nearest from block 0).
    {
        let asm = b(|a| {
            let mut mid = a.create_label();
            a.mov(word_ptr(esp - 4), 0x037fu32)?;
            a.fldcw(word_ptr(esp - 4))?;
            a.jmp(mid)?;
            a.nop()?;
            a.set_label(&mut mid)?;
            a.fld(qword_ptr(esi))?;
            a.fistp(dword_ptr(edi))?;
            a.ret()
        });
        let code = assemble(&asm, CODE, "p24_portable_fistp");
        let blocks = blocks_of(&code, CODE);
        assert!(blocks.len() >= 2, "expected at least 2 blocks");
        let mid_pc = blocks[1].0;
        let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
        let f = front::tcfn::form(CODE, &refs).unwrap();
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();

        let ll = llvm::module_tc_target(&[&r], &|_| None, false);
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "p24_portable_fistp", &[CODE]) else {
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
        ctx.memory.write::<u16>(DATA, 0x037f); // nearest
        ctx.memory.write::<u64>(DATA + 8, 1.9f64.to_bits());
        ctx.memory.write::<u32>(DATA + 16, 0);
        ctx.memory.write::<u32>(STACK, DONE);

        // Compiled run entering directly at `mid_pc` with FCW = chop (0x0f7f).
        ctx.cpu = CPU::default();
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.esi = DATA + 8;
        ctx.cpu.regs.edi = DATA + 16;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.cpu.fpu.control = 0x0f7f; // RC = 3 (toward zero / chop)
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let w = unsafe { (m.fns[0])(stp, mem, mid_pc) };
        assert_eq!(runtime::exit_kind::unpack(w), (ir::EXIT_RET, DONE));
        let got = ctx.memory.read::<i32>(DATA + 16);

        // Interpreter oracle entering directly at `mid_pc` with FCW = chop (0x0f7f).
        ctx.cpu = CPU::default();
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.esi = DATA + 8;
        ctx.cpu.regs.edi = DATA + 16;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.cpu.fpu.control = 0x0f7f;
        ctx.memory.write::<u32>(DATA + 16, 0);
        ctx.memory.write::<u32>(STACK, DONE);
        let ret_pc = interp_until(&mut ctx, mid_pc, 1000, Some(DONE)).unwrap();
        assert_eq!(ret_pc, DONE);
        let want = ctx.memory.read::<i32>(DATA + 16);

        assert_eq!(want, 1);
        assert_eq!(
            got, want,
            "middle entry fistp with incoming chop FCW must truncate 1.9 to 1, not use block 0's nearest"
        );
    }

    // Case 2 (body form `m_X`): caller sets chop (`0x0f7f`) via `fldcw` and jumps directly into
    // `callee`'s middle entry `b1` (where `callee`'s block 0 has `fldcw [nearest]`).
    {
        let callee_asm = b(|a| {
            let mut mid = a.create_label();
            a.mov(word_ptr(esp - 4), 0x037fu32)?;
            a.fldcw(word_ptr(esp - 4))?;
            a.jmp(mid)?;
            a.nop()?;
            a.set_label(&mut mid)?;
            a.fld(qword_ptr(esi))?;
            a.frndint()?;
            a.fistp(dword_ptr(edi))?;
            a.ret()
        });
        let callee_code = assemble(&callee_asm, at(1), "p24_body_callee");
        let callee_blocks = blocks_of(&callee_code, at(1));
        assert!(callee_blocks.len() >= 2);
        let mid_pc = callee_blocks[1].0;

        let caller_asm = b(move |a| {
            a.fldcw(word_ptr(DATA + 2))?; // chop (0x0f7f)
            a.jmp(mid_pc as u64)
        });
        let caller_code = assemble(&caller_asm, at(0), "p24_body_caller");
        let caller_blocks = blocks_of(&caller_code, at(0));

        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        ctx.memory.bytes[at(0) as usize..][..caller_code.len()].copy_from_slice(&caller_code);
        ctx.memory.bytes[at(1) as usize..][..callee_code.len()].copy_from_slice(&callee_code);

        let mut regions = Vec::new();
        let mut owner = std::collections::HashMap::new();
        for (pc, blocks) in [(at(0), &caller_blocks), (at(1), &callee_blocks)] {
            for (r, starts) in lower(pc, blocks, &[]) {
                for s in starts {
                    owner.insert(s, r.pc);
                }
                regions.push(r);
            }
        }
        let Some(mut l) = link_regions(
            "p24_body_mid_fcw",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| owner.get(&pc).copied().unwrap_or(pc),
            |plan| {
                plan.return_flags(BTreeSet::from([at(0)]));
            },
        ) else {
            return;
        };

        let prep = |ctx: &mut Context| {
            ctx.memory.write::<u16>(DATA, 0x037f); // nearest
            ctx.memory.write::<u16>(DATA + 2, 0x0f7f); // chop
            ctx.memory.write::<u64>(DATA + 8, 2.9f64.to_bits());
            ctx.memory.write::<u32>(DATA + 16, 0);
            ctx.cpu.regs.esi = DATA + 8;
            ctx.cpu.regs.edi = DATA + 16;
        };
        init(&mut l.ctx, 2);
        prep(&mut l.ctx);
        interp_until(&mut l.ctx, CODE, 10_000, Some(DONE)).unwrap();
        let expected = out(&l.ctx, DONE);
        assert_eq!(l.ctx.memory.read::<i32>(DATA + 16), 2);

        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        prep(&mut l.ctx);
        let ret_pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        assert_eq!(ret_pc, DONE);
        assert_eq!(l.ctx.memory.read::<i32>(DATA + 16), 2);
        let bad = diff(&out(&l.ctx, DONE), &expected, crate::facts::ARITH);
        assert!(bad.is_empty(), "{bad:?}");
    }
}
