use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

mod vectors {
    include!("../../../../runtime/src/interp/tests_x87pc_vectors.rs");
}
use vectors::VECTORS;

fn shape(op: &'static str) -> Option<(String, crate::tests_exec::Asm)> {
    let op = match op {
        "fadd_m64" => "fadd",
        "fsub_m64" => "fsub",
        "fadd" | "fsub" | "fsubr" | "fmul" | "fdiv" | "fdivr" | "fmul_m32" | "fdivr_m32"
        | "fsqrt" => op,
        _ => return None,
    };
    Some(case(format!("x87pcvec {op}"), move |a| {
        a.fldcw(word_ptr(esi + 12))?;
        match op {
            "fadd" => a.fadd_2(st0, st1)?,
            "fsub" => a.fsub_2(st0, st1)?,
            "fsubr" => a.fsubr_2(st0, st1)?,
            "fmul" => a.fmul_2(st0, st1)?,
            "fdiv" => a.fdiv_2(st0, st1)?,
            "fdivr" => a.fdivr_2(st0, st1)?,
            "fmul_m32" => a.fmul(dword_ptr(esi + 8))?,
            "fdivr_m32" => a.fdivr(dword_ptr(esi + 8))?,
            _ => a.fsqrt()?,
        }
        a.fmul(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi))?;
        a.fcom(dword_ptr(esi + 4))?;
        a.fnstsw(ax)?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    }))
}

#[test]
pub(crate) fn tc_x87_fp64_matches_the_hardware() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let ops: BTreeSet<&'static str> = VECTORS.iter().map(|v| v.0).collect();
    let (mut bad, mut ran) = (vec![], 0);
    for op in ops {
        let Some((name, body)) = shape(op) else {
            continue;
        };
        let b = assemble(&body, CODE, &name);
        for (o, x) in b.iter().enumerate() {
            ctx.memory.write::<u8>(CODE + o as u32, *x);
        }
        let blocks = blocks_of(&b, CODE, &[]);
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed =
            front::tcfn::form(CODE, &refs).unwrap_or_else(|e| panic!("{name}: not formed: {e:?}"));
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}: falls back");
        ir::verify(&r).unwrap_or_else(|e| panic!("{name}: {e}"));
        {
            let ll = llvm::module_tc(&[&r], &|_| None);
            let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_pcvec", &[CODE]) else {
                return;
            };
            for &(vop, cw, a, b, want) in VECTORS {
                if vop != op || cw & 0x300 != 0x200 {
                    continue;
                }
                let what = format!("{op} cw={cw:#05x} {a:016x} {b:016x}");
                ctx.cpu = CPU::default();
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<u16>(DATA + 12, cw);
                if !op.ends_with("_m32") && op != "fsqrt" {
                    ctx.cpu.fpu.push(f64::from_bits(b));
                }
                ctx.cpu.fpu.push(f64::from_bits(a));
                let r = &mut ctx.cpu.regs;
                (r.esi, r.edi, r.esp) = (DATA, DATA + 0x100, STACK);
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<f32>(DATA, 1.0);
                ctx.memory.write::<f32>(DATA + 4, 0.0);
                ctx.memory.write::<u32>(DATA + 8, b as u32);
                ctx.memory.write::<u64>(DATA + 0x100, 0);
                let mem = ctx.memory.base_ptr();
                let stp = unsafe {
                    (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
                };
                let x = unsafe { (m.fns[0])(stp, mem, CODE) };
                assert_eq!(
                    ((x >> 32) as u32, x as u32),
                    (ir::EXIT_RET, DONE),
                    "{what}: the exit"
                );
                ran += 1;
                let got = ctx.memory.read::<u64>(DATA + 0x100);
                if !crate::tests_tcexec_fns::same_double(got, want) {
                    bad.push(format!("{what}: {got:016x} want {want:016x}"));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {ran} differ:\n{}",
        bad.len(),
        bad[..bad.len().min(40)].join("\n")
    );
    assert!(ran > 1000);
}
