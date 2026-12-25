//! THE x87 HAND-OVER (F3, F4, F5): verify that alternating interpreted and compiled code
//! normalizes extended interpreter x87 state (`ring`, `occupied`, `mmx_mode`, `mmx_dirty`)
//! via `FPU::to_plain()` at every real hand-over (`interp::run`, `Jit::exec_chain`,
//! `tcir_fpu_image`) without adding overhead to compiled `emms` or `fninit`.

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::interp_api::{BlockExit, Flow, add_code_range, resume};
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

fn run_interp(ctx: &mut Context, pc: u32) {
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let r = resume(
        ctx,
        BlockExit {
            at: pc,
            next: pc,
            flow: Flow::Next,
            instrs: 0,
        },
    );
    assert_eq!(r, DONE, "interp resume({pc:#x}) returned {r:#x}");
}

fn build_fns(
    ctx: &mut Context,
    defs: &[(u32, &str, fn(&mut CodeAssembler) -> Result<(), IcedError>)],
) -> Option<crate::tests_tcexec_fns::Loaded> {
    let mut regions = Vec::new();
    let mut pcs = Vec::new();
    for &(pc, name, f) in defs {
        let body = case(name, f).1;
        let bytes = assemble(&body, pc, name);
        for (o, &b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(pc + o as u32, b);
        }
        let blocks = blocks_of(&bytes, pc, &[]);
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(pc, &refs).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}");
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        regions.push(r);
        pcs.push(pc);
    }
    let refs: Vec<&ir::Region> = regions.iter().collect();
    let ll = llvm::module_tc(&refs, &|_| None);
    load(&ll, &stubs(&BTreeSet::new()), "x87_handover", &pcs)
}

fn call_compiled(ctx: &mut Context, m: &crate::tests_tcexec_fns::Loaded, idx: usize, pc: u32) {
    // Deliberately does NOT call to_plain(): the interpreter's own exit (interp::run) must have
    // left plain x87 state behind.
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut *ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let x = unsafe { (m.fns[idx])(stp, mem, pc) };
    assert_eq!(((x >> 32) as u32, x as u32), (ir::EXIT_RET, DONE));
}

#[test]
fn alternating_interp_and_compiled_x87_handover_both_directions() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    add_code_range(CODE, CODE + 0x1000, true);

    let defs: &[(u32, &str, fn(&mut CodeAssembler) -> Result<(), IcedError>)] = &[
        (CODE + 0x000, "pxor_mm0", |a| {
            a.pxor(mm0, mm0)?;
            a.ret()
        }),
        (CODE + 0x040, "emms", |a| {
            a.emms()?;
            a.ret()
        }),
        (CODE + 0x080, "fld1_fstp", |a| {
            a.fld1()?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        (CODE + 0x0c0, "fld1_ffree", |a| {
            a.fld1()?;
            a.ffree(st0)?;
            a.ret()
        }),
        (CODE + 0x100, "fld_mem", |a| {
            a.fld(qword_ptr(esi))?;
            a.ret()
        }),
        (CODE + 0x140, "fstp_mem", |a| {
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        (CODE + 0x180, "fninit", |a| {
            a.fninit()?;
            a.ret()
        }),
        (CODE + 0x1c0, "fdecstp", |a| {
            a.fdecstp()?;
            a.ret()
        }),
        (CODE + 0x240, "mmx_fnstenv", |a| {
            a.pxor(mm0, mm0)?;
            a.fnstenv(ptr(edi))?;
            a.ret()
        }),
    ];
    let Some(m) = build_fns(&mut ctx, defs) else {
        return;
    };
    // Standalone `fincstp; ret` (d9 f7 c3) for interpreted execution.
    let fincstp_pc = CODE + 0x200;
    for (o, &b) in [0xd9u8, 0xf7, 0xc3].iter().enumerate() {
        ctx.memory.write::<u8>(fincstp_pc + o as u32, b);
    }

    let reset = |ctx: &mut Context| {
        ctx.cpu = CPU::default();
        ctx.cpu.regs.esi = DATA;
        ctx.cpu.regs.edi = DATA + 8;
        ctx.memory.write::<f64>(DATA, 2.5);
        ctx.memory.write::<f64>(DATA + 8, 0.0);
    };

    // Sequence 1a (F3): interpreted `pxor mm0,mm0` -> compiled `emms` -> interpreted `fld1; fstp`.
    reset(&mut ctx);
    run_interp(&mut ctx, defs[0].0);
    call_compiled(&mut ctx, &m, 1, defs[1].0);
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 1b (swapped): compiled `pxor mm0,mm0` -> interpreted `emms` -> compiled `fld1; fstp`.
    reset(&mut ctx);
    call_compiled(&mut ctx, &m, 0, defs[0].0);
    run_interp(&mut ctx, defs[1].0);
    call_compiled(&mut ctx, &m, 2, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 1c (F3 via tcir_fpu_image): compiled `pxor mm0,mm0; fnstenv` -> compiled `emms` ->
    // interpreted `fld1; fstp`. `tcir_fpu_image` must leave plain form behind.
    reset(&mut ctx);
    call_compiled(&mut ctx, &m, 8, defs[8].0);
    call_compiled(&mut ctx, &m, 1, defs[1].0);
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 2a (F4): interpreted `fld1; ffree st(0)` -> compiled `fld 2.5` -> interpreted `fstp`.
    reset(&mut ctx);
    run_interp(&mut ctx, defs[3].0);
    call_compiled(&mut ctx, &m, 4, defs[4].0);
    run_interp(&mut ctx, defs[5].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 2.5);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 2b (swapped): compiled `fld1; ffree st(0)` -> interpreted `fld 2.5` -> compiled `fstp`.
    reset(&mut ctx);
    call_compiled(&mut ctx, &m, 3, defs[3].0);
    run_interp(&mut ctx, defs[4].0);
    call_compiled(&mut ctx, &m, 5, defs[5].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 2.5);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 3a (F5, fincstp): interpreted `fincstp` -> compiled `fninit` -> interpreted `fld1; fstp`.
    reset(&mut ctx);
    run_interp(&mut ctx, fincstp_pc);
    call_compiled(&mut ctx, &m, 6, defs[6].0);
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 3b (F5, MMX): interpreted `pxor mm0,mm0` -> compiled `fninit` -> interpreted `fld1; fstp`.
    reset(&mut ctx);
    run_interp(&mut ctx, defs[0].0);
    call_compiled(&mut ctx, &m, 6, defs[6].0);
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 3c (swapped): compiled `fdecstp` -> interpreted `fninit` -> compiled `fld1; fstp`.
    reset(&mut ctx);
    call_compiled(&mut ctx, &m, 7, defs[7].0);
    run_interp(&mut ctx, defs[6].0);
    call_compiled(&mut ctx, &m, 2, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 3d (swapped MMX): compiled `pxor mm0,mm0` -> interpreted `fninit` -> compiled `fld1; fstp`.
    reset(&mut ctx);
    call_compiled(&mut ctx, &m, 0, defs[0].0);
    run_interp(&mut ctx, defs[6].0);
    call_compiled(&mut ctx, &m, 2, defs[2].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 1.0);
    assert_eq!(ctx.cpu.fpu.st_top, 8);

    // Sequence 1d (F3/F6): live x87 values (fld1 x3) then interpreted `pxor mm0,mm0` ->
    // compiled `emms` -> 8 subsequent x87 pushes must not overflow from stale st_top.
    reset(&mut ctx);
    ctx.cpu.fpu.push(1.0);
    ctx.cpu.fpu.push(2.0);
    ctx.cpu.fpu.push(3.0);
    run_interp(&mut ctx, defs[0].0); // pxor mm0, mm0 -> to_plain() clears stale x87 stack
    call_compiled(&mut ctx, &m, 1, defs[1].0); // compiled emms
    assert_eq!(
        ctx.cpu.fpu.st_top, 8,
        "MMX hand-over leaves plain empty x87 stack"
    );
    for k in 0..8 {
        ctx.cpu.fpu.push(k as f64 + 10.0);
    }
    assert_eq!(ctx.cpu.fpu.st_top, 0);
    assert_eq!(*ctx.cpu.fpu.st0(), 17.0);

    // Verify `Jit::exec` entry normalizes ring/mmx_mode left directly in `ctx.cpu.fpu` (F4).
    reset(&mut ctx);
    ctx.cpu.fpu.push(1.0);
    ctx.cpu.fpu.free(0); // leaves ring=true, TOP=7, occupied=0
    let mut jit = crate::Jit::new(&ctx).expect("jit");
    jit.sync = true;
    jit.pending = vec![defs[4].0];
    jit.compile_batch(&ctx);
    jit.collect(true);
    let Some(&crate::Ent::Done(region)) = jit.map.get(&defs[4].0) else {
        panic!("fld_mem not compiled");
    };
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let (exit, _) = jit.exec(&mut ctx, region);
    assert!(matches!(exit.flow, Flow::Ret(t) if t == DONE));
    assert_eq!(ctx.cpu.fpu.st_top, 7);
    run_interp(&mut ctx, defs[5].0);
    assert_eq!(ctx.memory.read::<f64>(DATA + 8), 2.5);
    assert_eq!(ctx.cpu.fpu.st_top, 8);
}
