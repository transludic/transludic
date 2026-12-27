//! U1, the rest (`front.rs` `has_address_taken_flag_reader`): a computed jump into an `adc`
//! chain, counted backwards from the label at its end, hands the carry over
//! - when the jump goes through memory (`jmp [t]`, `jmp [base + d]`), not only `jmp reg`;
//! - when it lands in the middle of a block, whose start reads no flag (`clc` before the chain).

use crate::front;
use crate::ir;
use crate::llvm;
use crate::tests_tcexec_fns::{
    CODE, DONE, STACK, assemble, b, blocks_of, interp_until, load, stubs,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};
use std::collections::{BTreeSet, HashSet};

/// Where the jump's address is kept: a global, outside the code and the stack.
const T: u32 = 0x8_0000;

/// The computed jump, its address in edx.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Jump {
    /// `jmp edx`
    Reg,
    /// `mov [T], edx` and `jmp [T]`
    Global,
    /// `mov [edi + 4], edx` and `jmp [edi + 4]`
    Based,
}

/// `neg eax; lea edx, [L_end + eax * 8]; stc | clc; jmp` into the 8-byte steps
/// `adc ebx, 10; adc ebx, 20; L_end:`, which a direct branch reaches too. `mid_block`: the
/// direct branch goes to a `clc` before the first step, and nothing tells the front end that
/// the steps can be entered: `clc; adc; adc; L_end: ...` is one block.
fn check(jump: Jump, mid_block: bool, carry: bool) {
    let _serial = crate::tests_exec::serial();
    let tag = format!(
        "u1_{jump:?}_{}_{}",
        if mid_block { "mid" } else { "start" },
        if carry { "stc" } else { "clc" }
    )
    .to_lowercase();
    let make = |l_end: u32| {
        b(move |a| {
            let mut full = a.create_label();
            a.test(ecx, ecx)?;
            a.jz(full)?;
            a.neg(eax)?;
            a.lea(edx, ptr(eax * 8 + l_end as i32))?;
            match jump {
                Jump::Reg => {}
                Jump::Global => a.mov(dword_ptr(T), edx)?,
                Jump::Based => a.mov(dword_ptr(edi + 4), edx)?,
            }
            if carry {
                a.stc()?;
            } else {
                a.clc()?;
            }
            match jump {
                Jump::Reg => a.jmp(edx)?,
                Jump::Global => a.jmp(dword_ptr(T))?,
                Jump::Based => a.jmp(dword_ptr(edi + 4))?,
            }
            a.set_label(&mut full)?;
            if mid_block {
                a.clc()?;
            }
            for n in [10, 20] {
                // 3 bytes, and 5 of padding.
                a.adc(ebx, n)?;
                for _ in 0..5 {
                    a.nop()?;
                }
            }
            // L_end reads no flag.
            a.mov(eax, ebx)?;
            a.ret()
        })
    };
    let full = blocks_of(&assemble(&make(CODE), CODE, &tag), CODE, &[])[2].0;
    let step0 = full + u32::from(mid_block);
    let l_end = step0 + 16;
    let code = assemble(&make(l_end), CODE, &tag);
    let entries: &[u32] = if mid_block {
        &[]
    } else {
        &[step0, step0 + 8, l_end]
    };
    let blocks = blocks_of(&code, CODE, entries);
    let starts: Vec<u32> = blocks.iter().map(|(pc, _)| *pc).collect();
    if mid_block {
        assert_eq!(starts.len(), 3, "{tag}: the full path is one block");
        assert_eq!(starts[2], full, "{tag}");
        assert_eq!(blocks[2].1.len(), 1 + 6 + 6 + 2, "{tag}");
    } else {
        assert_eq!(starts[2..], [step0, step0 + 8, l_end], "{tag}");
    }

    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), &tag, &[CODE]) else {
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
    for steps in [0u32, 1, 2] {
        let reset = |ctx: &mut Context| {
            ctx.cpu = CPU::default();
            ctx.cpu.regs.esp = STACK;
            ctx.cpu.regs.eax = steps;
            ctx.cpu.regs.ebx = 100;
            ctx.cpu.regs.ecx = 1; // the computed jump
            ctx.cpu.regs.edi = T;
            // The other carry than the jump's, to tell a lost one.
            ctx.cpu.flags = if carry { Flags::empty() } else { Flags::CF };
            ctx.memory.write::<u32>(STACK, DONE);
        };
        reset(&mut ctx);
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let w = unsafe { (m.fns[0])(stp, mem, CODE) };
        let (kind, to) = runtime::exit_kind::unpack(w);
        assert_eq!((kind, to), (ir::EXIT_JUMP, l_end - 8 * steps), "{tag}");
        // On from there: compiled where a block starts, else interpreted, as in the runtime.
        if starts.contains(&to) {
            let w = unsafe { (m.fns[0])(stp, mem, to) };
            assert_eq!(runtime::exit_kind::unpack(w), (ir::EXIT_RET, DONE), "{tag}");
        } else {
            let at = interp_until(&mut ctx, to, 100, Some(DONE)).unwrap();
            assert_eq!(at, DONE, "{tag}");
        }
        let got = ctx.cpu.regs.eax;

        reset(&mut ctx);
        let at = interp_until(&mut ctx, CODE, 100, Some(DONE)).unwrap();
        assert_eq!(at, DONE, "{tag}");
        assert_eq!(got, ctx.cpu.regs.eax, "{tag}: {steps} steps");
        let sum = [0, 20, 30][steps as usize] + u32::from(carry && steps > 0);
        assert_eq!(got, 100 + sum, "{tag}: {steps} steps");
    }
}

#[test]
fn u1_jump_through_a_global_hands_over_a_clear_carry() {
    check(Jump::Global, false, false);
}

#[test]
fn u1_jump_through_a_global_hands_over_a_set_carry() {
    check(Jump::Global, false, true);
}

#[test]
fn u1_jump_through_base_and_displacement_hands_over_a_clear_carry() {
    check(Jump::Based, false, false);
}

#[test]
fn u1_jump_through_base_and_displacement_hands_over_a_set_carry() {
    check(Jump::Based, false, true);
}

#[test]
fn u1_jump_into_the_middle_of_a_block_hands_over_a_clear_carry() {
    check(Jump::Reg, true, false);
}

#[test]
fn u1_jump_into_the_middle_of_a_block_hands_over_a_set_carry() {
    check(Jump::Reg, true, true);
}

#[test]
fn u1_jump_through_memory_into_the_middle_of_a_block_hands_over_the_carry() {
    for jump in [Jump::Global, Jump::Based] {
        for carry in [false, true] {
            check(jump, true, carry);
        }
    }
}
