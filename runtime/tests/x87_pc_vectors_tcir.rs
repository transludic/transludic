//! tc IR mode's x87 helper (tcir.rs `tcir_x87`, with codex/tcir-native's PC = 24 short cut for
//! directed rounding, 426092654 / e528c07ee) against the host CPU's x87 (deusex-web issue 2830):
//! every arithmetic vector in src/interp/tests_x87pc_vectors.rs (deusex-web
//! tools/x87pc/gen_vectors.py, tools/x87pc/x87oracle.c; the hardware's values, never ours).
//!
//! - PC = 24 on (THESEUS_X87_PC=1, `set_x87_pc(true)`): each result is the vector's.
//! - The default (PC = 24 off, issue 2463): a PC = 24 control word runs as PC = 53, so each
//!   PC = 24 vector's result is the hardware's for the same operation and operands under the
//!   same control word with PC = 53 (the vectors' twin), and every PC = 53 vector still holds.
//!
//! An integration test, so its own process: the setting is global, and the default runs first.
//! tcir exists only where tc IR runs (lib.rs: not with guest-fold or null_page_check).
#![cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]

use std::collections::HashMap;

use runtime::tcir::tcir_x87;

mod vectors {
    include!("../src/interp/tests_x87pc_vectors.rs");
}
use vectors::VECTORS;

/// The helper's result for one vector (tcir.rs `tcir_x87`: 0 add, 1 sub, 2 mul, 3 div, 4 sqrt;
/// the operand order tests_x87pc.rs's `helpers` gives the runtime's), None for the vectors
/// that aren't arithmetic. Register forms: st0 = a, st1 = b; m32 forms: b is the single's bits.
fn helper(op: &str, cw: u16, a: u64, b: u64) -> Option<u64> {
    let (x, y) = (f64::from_bits(a), f64::from_bits(b));
    let y32 = f32::from_bits(b as u32) as f64;
    let cw = cw as u32;
    Some(
        match op {
            "fadd" | "fadd_m64" => tcir_x87(0, cw, x, y),
            "fsub" | "fsub_m64" => tcir_x87(1, cw, x, y),
            "fsubr" => tcir_x87(1, cw, y, x),
            "fmul" => tcir_x87(2, cw, x, y),
            "fmul_m32" => tcir_x87(2, cw, x, y32),
            "fdiv" => tcir_x87(3, cw, x, y),
            "fdivr" => tcir_x87(3, cw, y, x),
            "fdivr_m32" => tcir_x87(3, cw, y32, x),
            "fsqrt" => tcir_x87(4, cw, x, 0.0),
            _ => return None,
        }
        .to_bits(),
    )
}

fn report(bad: &[String], of: usize, what: &str) {
    assert!(
        bad.is_empty(),
        "{what}: {} of {of} differ:\n{}",
        bad.len(),
        bad[..bad.len().min(40)].join("\n")
    );
}

#[test]
fn helper_matches_the_hardware_by_default_and_with_pc_on() {
    assert!(!runtime::x87_pc_on(), "PC = 24 starts off");
    let twin: HashMap<(&str, u16, u64, u64), u64> = VECTORS
        .iter()
        .map(|&(op, cw, a, b, want)| ((op, cw, a, b), want))
        .collect();

    // The default: PC = 24 control words run at 53 bits.
    let (mut bad, mut ran, mut pc24) = (Vec::new(), 0, 0);
    for &(op, cw, a, b, want) in VECTORS {
        let want = match cw & 0x300 {
            0x200 => want,
            0 => match twin.get(&(op, cw | 0x200, a, b)) {
                Some(&w) => {
                    pc24 += 1;
                    w
                }
                None => continue,
            },
            _ => continue,
        };
        let Some(got) = helper(op, cw, a, b) else {
            continue;
        };
        ran += 1;
        if got != want {
            bad.push(format!(
                "default {op} cw={cw:#05x} {a:016x} {b:016x}: {got:016x} want {want:016x}"
            ));
        }
    }
    report(&bad, ran, "default");
    // Every arithmetic vector at PC = 24 has its PC = 53 twin (gen_vectors.py runs each case
    // under both): the default's PC = 24 runs aren't a handful.
    assert!(pc24 >= 1500, "{pc24} PC = 24 vectors with a PC = 53 twin");

    // PC = 24 on: the vectors themselves.
    let _pc = runtime::x87_pc_scope(true);
    let (mut bad, mut ran) = (Vec::new(), 0);
    for &(op, cw, a, b, want) in VECTORS {
        if cw & 0x300 == 0x300 {
            continue;
        }
        let Some(got) = helper(op, cw, a, b) else {
            continue;
        };
        ran += 1;
        if got != want {
            bad.push(format!(
                "pc on {op} cw={cw:#05x} {a:016x} {b:016x}: {got:016x} want {want:016x}"
            ));
        }
    }
    report(&bad, ran, "PC = 24 on");
    assert!(ran >= 3000, "{ran} arithmetic vectors");
}
