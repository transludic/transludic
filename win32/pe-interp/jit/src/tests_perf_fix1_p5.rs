//! P5: computed jumps inside a function must preserve flags when an address-taken block in the
//! function reads flags at its start, while ordinary pointer/vtable tail calls stay flag-free
//! (`front.rs` `pointer_tail_jumps`).

use crate::front;
use crate::ir::{self, EXIT_JUMP, Op, Target};
use crate::llvm;
use crate::tests_tcexec_body::at;
use crate::tests_tcexec_chunks::blocks_of;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, b, load, stubs};
use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions};
use runtime::interp_api::{Flow, step_instr};
use runtime::{CPU, Context, Flags, Memory};
use std::collections::{BTreeSet, HashSet};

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

#[test]
fn computed_jump_into_flag_reader_keeps_flags_while_vtable_tail_call_drops_them() {
    let _serial = crate::tests_exec::serial();

    // Case 1: lea edx, [chain + ecx*4]; stc; jmp edx -> into an `adc` chain inside the function.
    // Encode explicitly so we know the exact address of `chain` and `chain + 4`.
    let base = at(0);
    // Block 0:
    //   lea edx, [chain + ecx*4] (7 bytes)
    //   stc                      (1 byte)
    //   jmp edx                  (2 bytes)
    //   => total 10 bytes, so chain = base + 10.
    let chain = base + 10;
    let asm_adc = b(move |a| {
        a.lea(edx, dword_ptr(ecx * 4 + chain))?;
        a.stc()?;
        a.jmp(edx)?;
        // chain (base + 10): 4 bytes (adc eax, ebx is 2 bytes + 2 bytes nop)
        a.adc(eax, ebx)?;
        a.nop()?;
        a.nop()?;
        // chain + 4 (base + 14):
        a.adc(eax, ebx)?;
        a.ret()
    });
    let code_adc = assemble(&asm_adc, base, "p5_adc");
    // Leaders: base, chain, chain + 4
    let blocks_adc = crate::tests_tcexec_fns::blocks_of(&code_adc, base, &[chain, chain + 4]);
    assert!(blocks_adc.iter().any(|(pc, _)| *pc == chain));
    assert!(blocks_adc.iter().any(|(pc, _)| *pc == chain + 4));
    let refs_adc: Vec<_> = blocks_adc.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f_adc = front::tcfn::form(base, &refs_adc)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r_adc = front::tcfn::lower(&f_adc).0;
    ir::verify(&r_adc).unwrap();
    assert_ne!(
        jmp_exit_flags(&r_adc),
        0,
        "computed jump into intra-function adc chain must preserve flags"
    );

    // Execute case 1 against the interpreter (jumping to `chain` and `chain + 4`).
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[base as usize..][..code_adc.len()].copy_from_slice(&code_adc);
    let ll = llvm::module_tc_target(&[&r_adc], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "p5_adc_exec", &[base]) else {
        return;
    };
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    for idx in [0u32, 1] {
        ctx.cpu = CPU::default();
        ctx.cpu.regs.eax = 10;
        ctx.cpu.regs.ebx = 1;
        ctx.cpu.regs.ecx = idx;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        // First call leaves with EXIT_JUMP to chain + idx*4, then re-enter the same function!
        let w = unsafe { (m.fns[0])(stp, mem, base) };
        let (kind, pc) = runtime::exit_kind::unpack(w);
        assert_eq!((kind, pc), (EXIT_JUMP, chain + idx * 4));
        let w2 = unsafe { (m.fns[0])(stp, mem, pc) };
        let (kind2, pc2) = runtime::exit_kind::unpack(w2);
        assert_eq!((kind2, pc2), (ir::EXIT_RET, DONE));
        let got_eax = ctx.cpu.regs.eax;

        ctx.cpu = CPU::default();
        ctx.cpu.regs.eax = 10;
        ctx.cpu.regs.ebx = 1;
        ctx.cpu.regs.ecx = idx;
        ctx.cpu.regs.esp = STACK;
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        let want_ret = run_interp(&mut ctx, base);
        assert_eq!(want_ret, DONE);
        assert_eq!(
            got_eax, ctx.cpu.regs.eax,
            "idx={idx}: adc chain must receive CF=1 across jmp edx"
        );
    }

    // Case 2: indirect jump from pointer loaded from memory to an unreachable-by-direct-edge block
    // that reads CF via `jb`.
    let asm_ind = b(|a| {
        let mut below = a.create_label();
        a.cmp(ebx, 5)?;
        a.mov(edx, dword_ptr(esi))?;
        a.jmp(edx)?;
        // Address-taken block with no direct predecessor, starting with `jb`:
        a.jb(below)?;
        a.mov(eax, 20)?;
        a.ret()?;
        a.set_label(&mut below)?;
        a.mov(eax, 10)?;
        a.ret()
    });
    let code_ind = assemble(&asm_ind, CODE, "p5_ind");
    // cmp ebx, 5 (3) + mov edx, [esi] (2) + jmp edx (2) = 7 bytes
    let blocks_ind = crate::tests_tcexec_fns::blocks_of(&code_ind, CODE, &[CODE + 7]);
    let refs_ind: Vec<_> = blocks_ind.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f_ind = front::tcfn::form(CODE, &refs_ind)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r_ind = front::tcfn::lower(&f_ind).0;
    ir::verify(&r_ind).unwrap();
    assert_ne!(
        jmp_exit_flags(&r_ind),
        0,
        "computed jump in function with address-taken jb block must preserve flags"
    );

    // Case 3 (near-miss / zero overhead): ordinary vtable tail call in a function that has an
    // internal `cmp; je; jl` fall-through flag reader (not address-taken).
    let asm_vtable = b(|a| {
        let mut l1 = a.create_label();
        let mut l2 = a.create_label();
        a.cmp(eax, 0)?;
        a.je(l1)?;
        a.jl(l2)?;
        a.mov(edx, dword_ptr(ecx))?;
        a.jmp(dword_ptr(edx + 8))?;
        a.set_label(&mut l1)?;
        a.mov(eax, 1)?;
        a.ret()?;
        a.set_label(&mut l2)?;
        a.mov(eax, 2)?;
        a.ret()
    });
    let code_vt = assemble(&asm_vtable, DATA, "p5_vtable");
    let blocks_vt = blocks_of(&code_vt, DATA);
    let refs_vt: Vec<_> = blocks_vt.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f_vt = front::tcfn::form(DATA, &refs_vt)
        .unwrap()
        .with_call_reads(HashSet::new(), false);
    let r_vt = front::tcfn::lower(&f_vt).0;
    ir::verify(&r_vt).unwrap();
    assert_eq!(
        jmp_exit_flags(&r_vt),
        0,
        "ordinary vtable tail call with no address-taken flag reader should stay flag-free"
    );
}
