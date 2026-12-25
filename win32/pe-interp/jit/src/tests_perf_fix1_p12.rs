//! P12: flags must not be dropped after a table jump whose recovered target list is empty
//! (`front.rs` `Formed::need`).

use crate::front;
use crate::ir::{self, EXIT_JUMP, Op, Target};
use crate::llvm;
use crate::tests_tcexec_body::at;
use crate::tests_tcexec_chunks::blocks_of;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, b, install_leaf, load, stubs};
use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions};
use runtime::interp_api::{Flow, step_instr};
use runtime::{CPU, Context, Flags, Memory};
use std::collections::{BTreeSet, HashSet};

fn run_interp(ctx: &mut Context, mut pc: u32) -> u32 {
    for _ in 0..1000 {
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let ins = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
        match step_instr(ctx, &ins) {
            Flow::Next => pc = ins.next_ip32(),
            Flow::Jump(t) => pc = t,
            Flow::Ret(t) => return t,
            _ => panic!("unexpected flow at {pc:#x}"),
        }
    }
    panic!("interpreter did not finish");
}

fn jmp_exit_flags(r: &ir::Region) -> u32 {
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .find_map(|op| match op {
            Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_JUMP => {
                Some(x.flags)
            }
            _ => None,
        })
        .expect("EXIT_JUMP present")
}

/// An empty recovered jump-table target list must keep live flags on the EXIT_JUMP exit, while a
/// non-empty intra-function table still drops them on its default arm.
#[test]
fn empty_jump_table_keeps_flags_and_matches_interpreter() {
    let _serial = crate::tests_exec::serial();
    const TABLE: u32 = DATA + 0x40;

    // Function 0 at at(0): cmp eax, 5; jmp dword ptr [eax*4 + TABLE]
    let caller_asm = b(|a| {
        a.cmp(eax, 5)?;
        a.jmp(dword_ptr(eax * 4 + TABLE))
    });
    let caller_code = assemble(&caller_asm, at(0), "p12_caller");
    let caller_blocks = blocks_of(&caller_code, at(0));
    let jmp_ip = caller_blocks[0].1.last().unwrap().ip32();
    let caller_refs: Vec<_> = caller_blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();

    // Empty recovered target list: must keep flags!
    let f_empty = front::tcfn::form(at(0), &caller_refs)
        .unwrap()
        .with_jumps([(jmp_ip, Vec::new())].into_iter().collect())
        .with_call_reads(HashSet::new(), false);
    let r_empty = front::tcfn::lower(&f_empty).0;
    ir::verify(&r_empty).unwrap();
    assert_ne!(
        jmp_exit_flags(&r_empty),
        0,
        "empty recovered jump table must preserve flags"
    );

    // Non-empty recovered target list inside the function: default arm still drops flags.
    let self_asm = b(|a| {
        let mut arm = a.create_label();
        a.cmp(eax, 1)?;
        a.ja(arm)?;
        a.jmp(dword_ptr(eax * 4 + TABLE))?;
        a.set_label(&mut arm)?;
        a.xor(eax, eax)?;
        a.ret()
    });
    let self_code = assemble(&self_asm, CODE, "p12_nonempty");
    let self_blocks = blocks_of(&self_code, CODE);
    let self_jmp_ip = self_blocks[1].1.last().unwrap().ip32();
    let arm_pc = self_blocks[2].0;
    let self_refs: Vec<_> = self_blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f_nonempty = front::tcfn::form(CODE, &self_refs)
        .unwrap()
        .with_jumps([(self_jmp_ip, vec![arm_pc])].into_iter().collect())
        .with_call_reads(HashSet::new(), false);
    let r_nonempty = front::tcfn::lower(&f_nonempty).0;
    assert_eq!(
        jmp_exit_flags(&r_nonempty),
        0,
        "non-empty intra-function jump table should still drop flags on default exit"
    );

    // Target function at at(1): starts with `jb` (reads CF from caller's `cmp eax, 5`).
    let target_asm = b(|a| {
        let mut below = a.create_label();
        a.jb(below)?;
        a.mov(eax, 20)?;
        a.ret()?;
        a.set_label(&mut below)?;
        a.mov(eax, 10)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[at(0) as usize..][..caller_code.len()].copy_from_slice(&caller_code);
    install_leaf(&mut ctx, at(1), target_asm);
    let ll = llvm::module_tc_target(&[&r_empty], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "p12_empty_table", &[at(0)]) else {
        return;
    };
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    for idx in [0u32, 3, 5, 7] {
        ctx.cpu = CPU::default();
        ctx.cpu.regs.eax = idx;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u32>(TABLE + idx * 4, at(1));
        let w = unsafe { (m.fns[0])(stp, mem, at(0)) };
        let (kind, pc) = runtime::exit_kind::unpack(w);
        assert_eq!((kind, pc), (EXIT_JUMP, at(1)));
        let ret = run_interp(&mut ctx, pc);
        assert_eq!(ret, DONE);
        let got_eax = ctx.cpu.regs.eax;

        // Compare against interpreter from start.
        ctx.cpu = CPU::default();
        ctx.cpu.regs.eax = idx;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u32>(TABLE + idx * 4, at(1));
        let want_ret = run_interp(&mut ctx, at(0));
        assert_eq!(want_ret, DONE);
        assert_eq!(
            got_eax, ctx.cpu.regs.eax,
            "idx={idx}: empty jump table must hand CF to target"
        );
    }
}
