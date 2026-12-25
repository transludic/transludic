//! F7: compiled `ldmxcsr` writes `ctx.cpu.mxcsr` and compiled `stmxcsr` reads `ctx.cpu.mxcsr`,
//! so MXCSR state stays coherent across alternating interpreted and compiled code (while
//! compiled conversions/arithmetic keep round-to-nearest).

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
    assert_eq!(r, DONE);
}

#[test]
fn compiled_ldmxcsr_and_stmxcsr_share_cpu_mxcsr_with_interpreter() {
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
        (CODE + 0x000, "ld_from_esi", |a| {
            a.ldmxcsr(dword_ptr(esi))?;
            a.ret()
        }),
        (CODE + 0x040, "st_to_edi", |a| {
            a.stmxcsr(dword_ptr(edi))?;
            a.ret()
        }),
        (CODE + 0x080, "cvt_ss_to_eax", |a| {
            a.cvtss2si(eax, dword_ptr(esi + 4))?;
            a.ret()
        }),
    ];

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
    let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "f7_mxcsr", &pcs) else {
        return;
    };

    let call_compiled = |ctx: &mut Context, idx: usize, pc: u32| {
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let mem = ctx.memory.base_ptr();
        let stp = unsafe {
            (&mut *ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        };
        let x = unsafe { (m.fns[idx])(stp, mem, pc) };
        assert_eq!(((x >> 32) as u32, x as u32), (ir::EXIT_RET, DONE));
    };

    ctx.cpu = CPU::default();
    ctx.cpu.regs.esi = DATA;
    ctx.cpu.regs.edi = DATA + 16;
    ctx.memory.write::<f32>(DATA + 4, 1.9f32);

    // 1. Interpreted ldmxcsr sets round-toward-zero (0x7f80); compiled stmxcsr reads 0x7f80.
    ctx.memory.write::<u32>(DATA, 0x7f80);
    run_interp(&mut ctx, defs[0].0);
    call_compiled(&mut ctx, 1, defs[1].0);
    assert_eq!(ctx.memory.read::<u32>(DATA + 16), 0x7f80);

    // Interpreted cvtss2si(1.9) truncates to 1 under 0x7f80 (Intel SDM Vol. 1 Table 4-8).
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.cpu.regs.eax, 1);

    // 2. Compiled ldmxcsr restores 0x1f80 (round-to-nearest); compiled stmxcsr reads 0x1f80
    // and subsequent interpreted cvtss2si(1.9) rounds to 2 again.
    ctx.memory.write::<u32>(DATA, 0x1f80);
    call_compiled(&mut ctx, 0, defs[0].0);
    call_compiled(&mut ctx, 1, defs[1].0);
    assert_eq!(ctx.memory.read::<u32>(DATA + 16), 0x1f80);
    run_interp(&mut ctx, defs[2].0);
    assert_eq!(ctx.cpu.regs.eax, 2);

    // 3. Compiled ldmxcsr sets round-up (0x5f80); interpreted stmxcsr reads 0x5f80.
    ctx.memory.write::<u32>(DATA, 0x5f80);
    call_compiled(&mut ctx, 0, defs[0].0);
    run_interp(&mut ctx, defs[1].0);
    assert_eq!(ctx.memory.read::<u32>(DATA + 16), 0x5f80);
}
