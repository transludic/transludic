//! FSCALE in a loop that keeps its stack slots in locals (llvm_x87.rs fast_scale), against literal
//! results: the interpreter uses the helper the slow path calls, so it can't judge either.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{Hooks, check_ir, fun};

/// ST(0), ST(1), and the double that fstp stores after fscale. All but the last from a CPU, at
/// PC=53 and round to nearest; the last from the SDM (the factor's exponent truncates to 0).
const ROWS: [(f64, f64, u64); 10] = [
    (1.5, 1023.5, 0x7fe8_0000_0000_0000),
    (1.5, -1022.75, 0x0018_0000_0000_0000),
    (1.5, -1023.0, 0x000c_0000_0000_0000),
    (f64::MAX, -0.75, 0x7fef_ffff_ffff_ffff),
    (1.5, 1024.0, 0x7ff0_0000_0000_0000),
    (1.5, 1025.0, 0x7ff0_0000_0000_0000),
    (1.5, f64::NEG_INFINITY, 0),
    (f64::INFINITY, f64::NEG_INFINITY, 0xfff8_0000_0000_0000),
    (-0.0, f64::INFINITY, 0xfff8_0000_0000_0000),
    (1.5, -0.75, 0x3ff8_0000_0000_0000),
];

#[test]
fn fscale_in_a_loop_stores_the_cpu_result() {
    let (name, body) = case("fscale once, stored", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        a.fscale()?;
        // As in tc_balanced_x87_scale: with fchs the loop takes the path with local slots.
        a.fchs()?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.fchs()?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    });
    check_ir(
        "fscale_in_a_loop_stores_the_cpu_result",
        vec![fun(&name, body, vec![])],
        ROWS.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.regs.ecx = 1;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.fpu.st_top = 6;
                (ctx.cpu.fpu.st[6], ctx.cpu.fpu.st[7]) = (ROWS[k].0, ROWS[k].1);
            },
            oracle: &|_, k, compiled, interpreted| {
                let (x, y, want) = ROWS[k];
                let mut bad = Vec::new();
                for (who, end) in [("compiled", compiled), ("interpreter", interpreted)] {
                    // edi is DATA + 0x100, and `mem` starts at DATA.
                    let got = u64::from_le_bytes(end.mem[0x100..0x108].try_into().unwrap());
                    if got != want {
                        bad.push(format!(
                            "{who}: {x} scaled by {y}: {got:#x}, want {want:#x}"
                        ));
                    }
                }
                bad
            },
        },
        false,
        |ll| {
            assert!(ll.contains("fastbits = shl i64"));
            assert!(ll.contains("fasthelper = call double @tcir_fscale"));
        },
    );
}
