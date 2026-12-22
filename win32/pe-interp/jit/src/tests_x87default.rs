//! The JIT with precision control ignored (the default: THESEUS_X87_PC unset, runtime
//! x87_pc_force; deusex-web issue 2792). Hitman: Blood Money loads control word 0x007f (PC = 24
//! bits, RC nearest): read as PC = 53, its regions are compiled Plain and run as the interpreter
//! and tc do, at 53 bits, with no exit for the mode:
//! - ir::X87Mode::of and fits read 0x007f as Plain (ir.rs);
//! - a region entered under 0x007f runs from its entry (wasm.rs load_fcw_pc in mode_entry) and
//!   stays one region, never compiled for any control word (Generic);
//! - a fldcw 0x007f in the region leaves no mode exit (front.rs mode_bad);
//! - its results are the x87's at 53 bits.
//!
//! The flag is global and the other x87 tests set it (runtime::set_x87_pc(true)), so the test
//! runs in a process of its own: it runs this test binary again for itself alone, with CHILD
//! set, and that run is where the checks are.
#![cfg(target_arch = "x86_64")]

use crate::ir::X87Mode;
use crate::tests_exec::{DONE, serial};
use crate::tests_x87mode::{A, C, PC24, ThreadJit, enter, interp, setup, until_ran};
use runtime::interp_api::Flow;

/// Set in the process that runs the checks.
const CHILD: &str = "THESEUS_JIT_TEST_X87_DEFAULT_CHILD";
const NAME: &str = "tests_x87default::pc24_is_read_as_53_bits_by_default";

/// 1 / 3: the x87 under 0x027f (53 bits) stores 0x3fd5555555555555, under 0x007f (24 bits)
/// 0x3fd5555560000000 (SP/x87pc/x87oracle fdiv on the host's x87).
const THIRD: (u64, u64) = (0x3ff0_0000_0000_0000, 0x4008_0000_0000_0000);
const THIRD_53: u64 = 0x3fd5_5555_5555_5555;
/// (1 + 2^-26)^2: 0x3ff0000008000001 under 0x027f, 0x3ff0000000000000 under 0x007f (x87oracle
/// fmul).
const SQ: (u64, u64) = (0x3ff0_0000_0400_0000, 0x3ff0_0000_0400_0000);
const SQ_53: u64 = 0x3ff0_0000_0800_0001;

#[test]
fn pc24_is_read_as_53_bits_by_default() {
    if std::env::var_os(CHILD).is_some() {
        return checks();
    }
    let exe = std::env::current_exe().expect("the test binary");
    let out = std::process::Command::new(exe)
        .args([NAME, "--exact", "--test-threads=1", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .expect("the test binary ran");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "the default-mode run failed:\n{text}");
    assert!(
        text.contains("1 passed"),
        "the default-mode run ran nothing:\n{text}"
    );
}

fn checks() {
    assert!(
        !runtime::x87_pc_on(),
        "precision control on in the default-mode process"
    );
    let _serial = serial();
    let mut ctx = setup();
    let jit = ThreadJit::new(&ctx);
    // The notice for 0x007f given before F's fldcw is compiled (front::EXIT_NOTE).
    runtime::note_control(PC24);
    let mut bad = Vec::new();

    // A: fadd, fmul, fdiv under 0x007f, entered from the interpreter (`hook`).
    until_ran(&mut ctx, A, PC24, &mut bad);
    let i = jit.done(A).expect("A compiled");
    for _ in 0..4 {
        let (x, got) = enter(&mut ctx, A, PC24, THIRD, PC24);
        let x = x.expect("A's region ran");
        assert!(x.instrs > 0, "A left at its entry");
        assert!(
            matches!(x.flow, Flow::Ret(DONE)),
            "A's region didn't run to its end"
        );
        assert_eq!(got.0[2], THIRD_53, "1 / 3 under 0x007f: {:#018x}", got.0[2]);
        assert_eq!(
            got,
            interp(&mut ctx, A, PC24, THIRD, PC24),
            "A against the interpreter"
        );
    }
    assert_eq!(jit.done(A), Some(i), "A: another region");
    assert_eq!(jit.flips(A), 0, "A: mode exits");

    // C: call F (fldcw 0x007f; fmul) inline under 0x007f.
    until_ran(&mut ctx, C, PC24, &mut bad);
    let i = jit.done(C).expect("C compiled");
    for _ in 0..4 {
        let (x, got) = enter(&mut ctx, C, PC24, SQ, PC24);
        let x = x.expect("C's region ran");
        assert!(
            matches!(x.flow, Flow::Ret(DONE)),
            "C's region didn't run to its end"
        );
        assert_eq!(
            got.0[1], SQ_53,
            "(1 + 2^-26)^2 under 0x007f: {:#018x}",
            got.0[1]
        );
        assert_eq!(got.0[3], 1, "C's store after the call");
        assert_eq!(
            got,
            interp(&mut ctx, C, PC24, SQ, PC24),
            "C against the interpreter"
        );
    }
    assert_eq!(jit.done(C), Some(i), "C: another region");
    assert_eq!(jit.flips(C), 0, "C: mode exits");
    // Then the modes themselves (fits has no caller outside the tests).
    let m = X87Mode::of(PC24, true);
    assert_eq!(m, X87Mode::Plain, "0x007f's mode");
    assert!(m.fits(PC24), "0x007f isn't of its own mode");
    runtime::x87_notice_reset();
    assert!(bad.is_empty(), "{}", bad.join("; "));
}
