//! tc IR mode's x87 windows against the host CPU's x87 (deusex-web issue 2830): every arithmetic
//! vector in runtime src/interp/tests_x87pc_vectors.rs (deusex-web tools/x87pc/gen_vectors.py,
//! tools/x87pc/x87oracle.c; the hardware's values, never ours) through compiled functions, not
//! only the interpreter.
//!
//! Each function is a directed window (llvm_x87.rs `directed_candidate`: three operations on
//! single, register or integer inputs, the window ending at fnstsw, as tests_tcexec_x87win's
//! tc_x87_window_chop): the vector's instruction on the stack it is entered with (st0 = a,
//! st1 = b) or on its m32 operand, then two exact fmul by 1.0, fcom, fnstsw and fstp m64 of
//! the result. fsqrt isn't a directed candidate; its function is the plain window. fadd m64 and
//! fsub m64 run as the register forms: their m64 operand is the same double. So under PC = 24
//! with RC up or chop the 24-bit fast path (`directed_window`) runs when the inputs are narrow,
//! and the PC = 53 copy accepts wide inputs for the same two rounding modes.
//! Every function is also built exact (per-operation lowering, no windows).
//!
//! - PC = 24 on (force 0): each result is the vector's, except where the operation's result is
//!   beyond a double's range and the vector holds the double fst m64 stored (issue 2551): there
//!   the f64 stack holds that double, which the window's next fmul by 1.0 rounds to 24 bits,
//!   where the hardware's extended st0 needs no rounding (the f64 stack's approximation, not
//!   the window's: the exact lowering gives the same). Under PC = 24 such a vector is the one
//!   whose finite result isn't a 24-bit value; they are counted, and few.
//! - The default (force 0x200, PC = 24 off, issue 2463): a PC = 24 vector's result is its PC = 53
//!   twin's (the same operation and operands, PC = 53), and every PC = 53 vector holds.

use std::collections::{BTreeSet, HashMap};

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, EXTERNS, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

mod vectors {
    include!("../../../../runtime/src/interp/tests_x87pc_vectors.rs");
}
use vectors::VECTORS;

/// The runtime's x87 helper as it runs by default (PC force 0x200), as in tests_tcexec_x87pcwin.
extern "C" fn x87_default(op: u32, cw: u32, a: f64, b: f64) -> f64 {
    runtime::tcir::tcir_x87(op, cw | 0x200, a, b)
}

/// The function for a vector's operation, by name: its instruction, then the window's tail.
/// esi: [1.0f32, 0.0f32, b as a single]; edi: the m64 result.
fn shape(op: &'static str) -> Option<(String, crate::tests_exec::Asm)> {
    let op = match op {
        "fadd_m64" => "fadd",
        "fsub_m64" => "fsub",
        "fadd" | "fsub" | "fsubr" | "fmul" | "fdiv" | "fdivr" | "fmul_m32" | "fdivr_m32"
        | "fsqrt" => op,
        _ => return None,
    };
    Some(case(format!("x87pcvec {op}"), move |a| {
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
pub(crate) fn tc_x87_windows_match_the_hardware() {
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    let twin: HashMap<(&str, u16, u64, u64), u64> = VECTORS
        .iter()
        .map(|&(op, cw, a, b, want)| ((op, cw, a, b), want))
        .collect();
    let x87 = EXTERNS
        .iter()
        .position(|(n, ..)| *n == "tcir_x87")
        .expect("tcir_x87 stub");
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let ops: BTreeSet<&'static str> = VECTORS.iter().map(|v| v.0).collect();
    let (mut bad, mut ran, mut fast, mut stored) = (Vec::new(), 0usize, 0usize, 0usize);
    let mut wide = 0;
    const LOW: u64 = (1 << (53 - 24)) - 1;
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
        for exact in [false, true] {
            let ll = llvm::module_tc_x87(&[&r], &|_| None, exact);
            let directed = ll.contains("%directed = or i1 %ceil, %chop");
            assert_eq!(
                directed,
                !exact && op != "fsqrt",
                "{name}, exact {exact}: the directed window\n{ll}"
            );
            crate::tests_tcexec_x87pcdefault::pc_tests(&ll);
            let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_pcvec", &[CODE]) else {
                return;
            };
            let slot = m.ptrs[x87];
            let helper = unsafe { *slot };
            for force in [0u16, 0x200] {
                unsafe {
                    *m.pc_force = force;
                    *slot = if force == 0 {
                        helper
                    } else {
                        x87_default as *const () as usize
                    };
                }
                for &(vop, cw, a, b, want) in VECTORS {
                    if vop != op || cw & 0x300 == 0x300 {
                        continue;
                    }
                    let want = match (force, cw & 0x300) {
                        (0, _) | (_, 0x200) => want,
                        _ => match twin.get(&(vop, cw | 0x200, a, b)) {
                            Some(&w) => w,
                            None => continue,
                        },
                    };
                    if force == 0
                        && cw & 0x300 == 0
                        && f64::from_bits(want).is_finite()
                        && want & LOW != 0
                    {
                        stored += 1;
                        continue;
                    }
                    let what = format!(
                        "{op} exact {exact} force {force:#x} cw={cw:#05x} {a:016x} {b:016x}"
                    );
                    ctx.cpu = CPU::default();
                    ctx.cpu.fpu.st_top = 8;
                    ctx.cpu.fpu.control = cw;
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
                    let calls = unsafe { *m.calls[x87] };
                    let mem = ctx.memory.base_ptr();
                    let stp = unsafe {
                        (&mut ctx as *mut Context as *mut u8)
                            .add(std::mem::offset_of!(Context, cpu))
                    };
                    let x = unsafe { (m.fns[0])(stp, mem, CODE) };
                    assert_eq!(
                        ((x >> 32) as u32, x as u32),
                        (ir::EXIT_RET, DONE),
                        "{what}: the exit"
                    );
                    ran += 1;
                    if directed
                        && matches!(cw & 0xc00, 0x800 | 0xc00)
                        && unsafe { *m.calls[x87] } == calls
                    {
                        if (cw | force) & 0x300 == 0 {
                            fast += 1;
                        } else if force != 0 && cw & 0x300 == 0 {
                            wide += 1;
                        }
                    }
                    let got = ctx.memory.read::<u64>(DATA + 0x100);
                    if got != want {
                        bad.push(format!("{what}: {got:016x} want {want:016x}"));
                    }
                }
            }
            unsafe { *slot = helper };
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {ran} differ:\n{}",
        bad.len(),
        bad[..bad.len().min(40)].join("\n")
    );
    // Both lowerings, both forces, every arithmetic vector at PC 24 and 53 (or its twin).
    assert!(ran >= 10_000, "{ran} runs");
    // 18 vectors (DBL_MAX + DBL_MAX and the like), in both lowerings.
    assert_eq!(stored, 36, "runs skipped as stores beyond a double's range");
    // The 24-bit fast path ran (no helper call) for the narrow inputs, not only the exact copy.
    assert!(fast >= 100, "{fast} runs on the directed PC=24 path");
    assert!(wide >= 100, "{wide} runs on the forced PC=53 path");
}
