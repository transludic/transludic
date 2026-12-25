//! T3: `has_internal_ind_flag_read` (`front.rs`):
//! - Part 1: count label displacements regardless of base register (`lea eax, [eax + chain]`)
//!   and mark blocks from an indexed label onward as taken.
//! - Part 2: do not mark every block taken on any code reference; pushing a non-flag-reading
//!   label before a virtual tail call must not preserve dead flags.

use crate::front;
use crate::ir::{self, Op, P_FLAGS, Target};
use crate::llvm;
use crate::tests_tcexec_chunks::blocks_of;
use crate::tests_tcexec_fns::{CODE, DONE, STACK, assemble, b, interp_until, load, stubs};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Flags, Memory};
use std::collections::{BTreeSet, HashSet};

#[test]
fn t3_part1_indexed_lea_label_displacement_preserves_flags_across_jmp_reg() {
    let _serial = crate::tests_exec::serial();

    // `shl eax, 2` (3 B) + `lea eax, [eax + chain]` (6 B) + `stc` (1 B) + `jmp eax` (2 B) = 12 B.
    let chain_pc = CODE + 12;
    let asm = b(move |a| {
        let mut chain = a.create_label();
        a.shl(eax, 2)?;
        a.lea(eax, ptr(eax + chain_pc as i32))?;
        a.stc()?;
        a.jmp(eax)?;
        a.set_label(&mut chain)?;
        // 4-byte step 0: `adc edx, 0` (83 d2 00) + `nop` (90)
        a.adc(edx, 0)?;
        a.nop()?;
        // 4-byte step 1: `adc edx, 1` (83 d2 01) + `nop` (90)
        a.adc(edx, 1)?;
        a.nop()?;
        a.dec(ecx)?;
        a.jnz(chain)?;
        a.mov(eax, edx)?;
        a.ret()
    });
    let code = assemble(&asm, CODE, "t3_indexed_lea_chain");
    // Split `chain_pc` and `chain_pc + 4` as block entries (as discovery does for an unrolled
    // computed-jump chain).
    let blocks = crate::tests_tcexec_fns::blocks_of(&code, CODE, &[chain_pc, chain_pc + 4]);
    assert!(blocks.len() >= 3, "expected at least 3 blocks");
    assert_eq!(blocks[1].0, chain_pc, "chain label offset mismatch");
    assert_eq!(
        blocks[2].0,
        chain_pc + 4,
        "second chain step offset mismatch"
    );
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();

    // The `jmp eax` exit in block 0 must NOT zero out P_FLAGS (CF must be preserved).
    let jmp_out = r.blocks[0].ops.iter().find_map(|op| match op {
        Op::Br(Target::Out(x)) if x.kind == ir::EXIT_JUMP => Some(x),
        _ => None,
    });
    let x = jmp_out.expect("expected EXIT_JUMP from jmp eax");
    assert!(
        !matches!(
            r.blocks[0].ops[x.state[P_FLAGS as usize] as usize],
            Op::Const(0)
        ),
        "jmp eax after `lea eax, [eax + chain]; stc` must preserve CF in P_FLAGS"
    );

    // Execute compiled code vs interpreter for both `start_idx = 0` (`chain_pc`) and `1`
    // (`chain_pc + 4`), bouncing the indirect jump back into the same region.
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "t3_indexed_lea_chain",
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
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);

    for start_idx in [0u32, 1u32] {
        ctx.cpu = CPU::default();
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = start_idx;
        ctx.cpu.regs.ecx = 1;
        ctx.cpu.regs.edx = 10;
        ctx.cpu.flags = Flags::empty();
        ctx.memory.write::<u32>(STACK, DONE);
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let mut pc = CODE;
        for _ in 0..8 {
            let w = unsafe { (m.fns[0])(stp, mem, pc) };
            let (kind, next) = runtime::exit_kind::unpack(w);
            if kind == ir::EXIT_RET {
                pc = next;
                break;
            }
            assert_eq!(kind, ir::EXIT_JUMP);
            pc = next;
        }
        assert_eq!(pc, DONE);
        let got = ctx.cpu.regs.eax;

        ctx.cpu = CPU::default();
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.regs.eax = start_idx;
        ctx.cpu.regs.ecx = 1;
        ctx.cpu.regs.edx = 10;
        ctx.cpu.flags = Flags::empty();
        ctx.memory.write::<u32>(STACK, DONE);
        assert_eq!(
            interp_until(&mut ctx, CODE, 1000, Some(DONE)).unwrap(),
            DONE
        );
        assert_eq!(got, ctx.cpu.regs.eax, "start_idx={start_idx}");
    }
}

#[test]
fn t3_part2_pushed_label_before_virtual_tail_call_does_not_preserve_dead_flags() {
    // Function pushes block label `ret_pc` (which reads no flags), restores ESP, and ends in a
    // virtual tail call `jmp dword ptr [eax]` at entry ESP. Another block `flag_user` reads ZF,
    // but is ONLY reached via normal direct branch (never address-taken). Part 2 must NOT mark
    // `flag_user` as taken, so `jmp dword ptr [eax]` stays a tail jump with dead flags
    // (`P_FLAGS = Const(0)`).
    let make = |ret_pc: u32| {
        b(move |a| {
            let mut flag_user = a.create_label();
            let mut done = a.create_label();
            a.test(ebx, ebx)?;
            a.jz(flag_user)?;
            a.push(ret_pc)?;
            a.pop(ecx)?;
            a.add(edx, 1)?;
            a.jmp(dword_ptr(eax))?;
            a.set_label(&mut flag_user)?;
            // Reads ZF (inherited from `test ebx, ebx`), never address-taken.
            a.je(done)?;
            a.mov(eax, 2)?;
            a.ret()?;
            a.set_label(&mut done)?;
            a.mov(eax, 3)?;
            a.ret()?;
            // Address-taken by `push ret_pc`, reads NO flags.
            a.mov(eax, 1)?;
            a.ret()
        })
    };
    let probe = assemble(&make(CODE), CODE, "t3_probe");
    let ret_pc = blocks_of(&probe, CODE).last().unwrap().0;
    let code = assemble(&make(ret_pc), CODE, "t3_virtual_tail_call");
    let blocks = blocks_of(&code, CODE);
    assert_eq!(blocks.last().unwrap().0, ret_pc);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();

    // Find the `EXIT_JUMP` from `jmp dword ptr [eax]`: `add edx, 1`'s pending flags must NOT
    // be materialized (P_FLAGS stays `Param(P_FLAGS)` instead of computing `add`'s flags).
    let mut found_jmp = false;
    for blk in &r.blocks {
        for op in &blk.ops {
            if let Op::Br(Target::Out(x)) = op
                && x.kind == ir::EXIT_JUMP
            {
                found_jmp = true;
                assert!(
                    matches!(
                        blk.ops[x.state[P_FLAGS as usize] as usize],
                        Op::Param(P_FLAGS) | Op::Const(0)
                    ),
                    "virtual tail call after pushing non-flag-reading label must not materialize dead flags: {:?}",
                    blk.ops[x.state[P_FLAGS as usize] as usize]
                );
            }
        }
    }
    assert!(found_jmp, "expected EXIT_JUMP for virtual tail call");
}
