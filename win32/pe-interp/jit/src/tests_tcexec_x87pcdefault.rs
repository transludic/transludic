//! tc IR mode's precision control default (deusex-web issue 2463, user 2026-12-21: PC = 24 is
//! opt-in, THESEUS_X87_PC=1). Rust mode's x87_add .. x87_sqrt test `x87_cw_plain`, which ORs
//! the runtime's force (fpu_pc.rs PC_FORCE: 0x200 by default, 0 with PC = 24 on) into the
//! control word before reading PC; the IR's inline test (llvm.rs x87_pc) reads the same force at
//! run time (`@tcir_x87_pc_force`, the runtime's export of it). So by default a PC = 24 control
//! word with RC nearest stays on the inline f64 path, with no call to the helper (`tcir_x87`),
//! and with PC = 24 on it takes the helper's 24-bit result. One compiled function, run under
//! both forces: the force is read at run time, not baked in when the function is compiled.
//! The x87 windows (llvm_x87.rs, 2719) guard a run of x87 ops on the control word too, and a
//! leaf loop's guard is hoisted to the function's entry (`fixed_loop`): each guard ORs the force
//! in as well, so the default takes the windows' fast copies; both lowerings are run (windows
//! and the exact per-op one), and every control word test in the module text is checked to
//! read the force. Expected values from the host x87 (x87oracle fdiv, as
//! runtime/tests/x87_pc_default.rs).

use std::collections::BTreeSet;

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, EXTERNS, STACK, assemble, blocks_of, load, stubs};
use crate::{front, ir, llvm};

/// 1/3 under PC = 24, RC nearest (x87oracle fdiv 07f 3ff0000000000000 4008000000000000:
/// m64=3fd5555560000000).
const THIRD_PC24: u64 = 0x3fd5_5555_6000_0000;
/// 1/3 at 53 bits, RC nearest (x87oracle fdiv 27f: m64=3fd5555555555555).
const THIRD_53: u64 = 0x3fd5_5555_5555_5555;

/// Every precision-control test in `ll` (`and i32 x, 3840`: llvm.rs x87_pc; `and i32 x, 3584`:
/// the windows' and the fixed loop's guards; `and i32 x, 2816`: the fixed entry's PC = 24
/// directed test) is of the control word ORed with the force, and how many there are of the
/// first two. `check_target` runs it on every module the tcexec tests compile.
pub(crate) fn pc_tests(ll: &str) -> (usize, usize) {
    let defs: std::collections::HashMap<&str, &str> = ll
        .lines()
        .filter_map(|l| l.trim().split_once(" = "))
        .filter(|(n, _)| n.starts_with('%'))
        .collect();
    let mut n = (0, 0);
    for l in ll.lines() {
        let Some((_, rhs)) = l.trim().split_once(" = ") else {
            continue;
        };
        let Some(rest) = rhs.strip_prefix("and i32 ") else {
            continue;
        };
        let Some((x, mask)) = rest.split_once(", ") else {
            continue;
        };
        match mask {
            "3840" => n.0 += 1,
            "3584" => n.1 += 1,
            "2816" => {}
            _ => continue,
        }
        let or = defs.get(x).copied().unwrap_or("");
        let forced = or
            .strip_prefix("or i32 ")
            .and_then(|o| o.split_once(", "))
            .is_some_and(|(_, f)| {
                let z = defs.get(f).copied().unwrap_or("");
                z.strip_prefix("zext i16 ")
                    .and_then(|z| z.split_once(' '))
                    .is_some_and(|(v, _)| {
                        defs.get(v)
                            .is_some_and(|d| d.contains("ptr @tcir_x87_pc_force"))
                    })
            });
        assert!(
            forced,
            "a control word test without the PC force: {l}\n(of {x} = {or})"
        );
    }
    n
}

#[test]
fn tc_x87_pc_default() {
    // The helper's PC = 24 result needs the runtime's own force off (process-wide; the jit tests
    // only ever turn PC = 24 on). The compiled code's force is the stubs' copy, set per run.
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    // (case, the control word at entry, how many divides; whether it's a leaf loop whose
    // window guard is hoisted to the entry.)
    let cases = [
        (
            case("fldcw 0x007f; fld1; fdiv m64 3.0; fstp m64", |a| {
                a.mov(word_ptr(edi + 0x60), 0x007fu32)?;
                a.fldcw(word_ptr(edi + 0x60))?;
                a.fld1()?;
                a.fdiv(qword_ptr(esi))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            0x037fu16,
            1u32,
            false,
        ),
        (
            case("3x (fld1; fdiv m64 3.0; fstp m64) under cw 0x007f", |a| {
                let mut top = a.create_label();
                a.mov(ecx, 3)?;
                a.set_label(&mut top)?;
                a.fld1()?;
                a.fdiv(qword_ptr(esi))?;
                a.fstp(qword_ptr(edi))?;
                a.dec(ecx)?;
                a.jnz(top)?;
                a.ret()
            }),
            0x007f,
            3,
            true,
        ),
    ];
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    for ((name, body), cw, divides, looped) in cases {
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
            let what = format!("{name}, exact {exact}");
            let ll = llvm::module_tc_x87(&[&r], &|_| None, exact);
            let (per_op, windows) = pc_tests(&ll);
            assert!(per_op > 0, "{what}: no per-op test\n{ll}");
            assert_eq!(windows > 0, !exact, "{what}: window guards\n{ll}");
            assert_eq!(
                ll.contains("%fixed = and i1"),
                looped && !exact,
                "{what}: the loop's hoisted guard\n{ll}"
            );
            let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "tc_x87_pc_default", &[CODE]) else {
                return;
            };
            let x87 = EXTERNS
                .iter()
                .position(|(n, ..)| *n == "tcir_x87")
                .expect("tcir_x87 stub");
            for (force, want, want_calls) in [
                // The default: PC = 24 ignored, the inline f64 divide, no helper call.
                (0x200u16, THIRD_53, 0u32),
                // THESEUS_X87_PC=1: the helper (runtime x87_div), 24 bits.
                (0, THIRD_PC24, divides),
                // The default again, after it: the same compiled code.
                (0x200, THIRD_53, 0),
            ] {
                ctx.cpu = CPU::default();
                ctx.cpu.fpu.control = cw;
                let r = &mut ctx.cpu.regs;
                (r.esi, r.edi, r.esp) = (DATA, DATA + 0x100, STACK);
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<u64>(DATA, 3.0f64.to_bits());
                ctx.memory.write::<u64>(DATA + 0x100, 0);
                let counter = m.calls[x87];
                unsafe {
                    *m.pc_force = force;
                    *counter = 0;
                }
                let mem = ctx.memory.base_ptr();
                let stp = unsafe {
                    (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
                };
                let x = unsafe { (m.fns[0])(stp, mem, CODE) };
                assert_eq!(
                    ((x >> 32) as u32, x as u32),
                    (ir::EXIT_RET, DONE),
                    "{what}, force {force:#x}: the exit"
                );
                let got = ctx.memory.read::<u64>(DATA + 0x100);
                assert_eq!(
                    got, want,
                    "{what}, force {force:#x}: 1/3 under PC = 24: {got:#018x}, want {want:#018x}"
                );
                assert_eq!(
                    unsafe { *counter },
                    want_calls,
                    "{what}, force {force:#x}: tcir_x87 calls"
                );
            }
        }
    }
}
