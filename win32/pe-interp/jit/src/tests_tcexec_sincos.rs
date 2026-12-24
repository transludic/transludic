//! The sine and the cosine of one value, each stored: LLVM merges the two calls into one sincos,
//! unless the value is loaded again between them.
//! Both results have the interpreter's bits, and lie as close to the host's own x87 as the two
//! accuracies allow (`allowed`).

use std::cell::Cell;
use std::path::Path;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{DATA, Hooks, check_ir, fun};
use iced_x86::code_asm::*;

const VALUES: [f64; 10] = [
    0.9,
    1.2,
    1.5,
    std::f64::consts::FRAC_PI_2,
    2.4,
    3.25,
    100.0,
    1e6,
    -0.0,
    f64::from_bits(0x7ff0_0000_0000_0001),
];

thread_local! {
    /// Of this thread's modules that take a sine: how many, and how many call sincos.
    static MERGED: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// After llc made `object` from the module `ll`.
pub(crate) fn check_object(ll: &str, object: &Path) {
    if !ll.contains("call double @llvm.sin.f64(") {
        return;
    }
    let bytes = std::fs::read(object).unwrap();
    let merged = bytes.windows(8).any(|w| w == b"\0sincos\0");
    let (n, m) = MERGED.get();
    MERGED.set((n + 1, m + usize::from(merged)));
}

/// This processor's sine and cosine of `x` (loaded and stored as doubles, 64-bit precision, to
/// nearest: the ABI's control word), by fsin and fcos, then by fsincos. The SDM doesn't say that
/// the two pairs have the same bits.
#[cfg(target_arch = "x86_64")]
fn hardware(x: f64) -> [[f64; 2]; 2] {
    use std::arch::asm;
    let (mut sin, mut cos, mut both, mut cw) = (0f64, 0f64, [0f64; 2], 0u16);
    unsafe {
        asm!(
            "fnstcw word ptr [{cw}]",
            "fld qword ptr [{x}]",
            "fsin",
            "fstp qword ptr [{sin}]",
            "fld qword ptr [{x}]",
            "fcos",
            "fstp qword ptr [{cos}]",
            "fld qword ptr [{x}]",
            "fsincos",
            "fstp qword ptr [{both} + 8]",
            "fstp qword ptr [{both}]",
            x = in(reg) &x, sin = in(reg) &mut sin, cos = in(reg) &mut cos,
            both = in(reg) &mut both, cw = in(reg) &mut cw,
            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _,
            out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _,
        );
    }
    assert_eq!(cw & 0x0f00, 0x0300, "the host's control word {cw:#x}");
    [[sin, cos], both]
}

/// How far a result may lie from the x87's, `want`, for the operand `x`:
/// - 1 ulp of a double for the C library's sin, cos and sincos (the glibc manual, Known Maximum
///   Errors in Math Functions, x86_64);
/// - 1 ulp of the x87's 64-bit significand (Intel SDM vol. 1, 8.3.10), and half an ulp of a double
///   to store it as one;
/// - the x87's reduction with a 66-bit pi (SDM vol. 1, 8.3.8: 0.C90FDAA22168C234C * 4), too small by
///   1.2875e-21 of itself: it takes the sine of an angle that much larger, so x times that.
///
/// Zeros and NaNs are exact (SDM vol. 2A FSIN, FCOS: the sine of -0 is -0, its cosine 1).
fn allowed(x: f64, want: f64) -> f64 {
    if x == 0.0 || x.is_nan() {
        return 0.0;
    }
    let ulp = f64::from_bits(want.abs().to_bits() + 1) - want.abs();
    (1.5 + 1.0 / 2048.0) * ulp + x.abs() * 1.2875e-21
}

/// How a body takes the two results.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// fsincos: the cosine is stored at EDI, the sine at EDI + 8. The others store the sine first.
    Fsincos,
    /// fsin and fcos in one window, of one load.
    Window,
    /// fsin and fcos, each of its own load: the store between them may change the value, so
    /// nothing merges the calls.
    Reload,
}

fn check(name: &str, body: Asm, form: Form) {
    let cos_first = form == Form::Fsincos;
    MERGED.set((0, 0));
    check_ir(
        name,
        vec![fun(name, body, vec![])],
        VALUES.len() * 2,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.control = 0x027f;
                // Both pushes have room: fsincos on a full x87 stack is wrong (2883).
                ctx.cpu.fpu.st_top = [8, 3][k % 2];
                ctx.memory.write::<f64>(DATA, VALUES[k / 2]);
            },
            #[cfg(target_arch = "x86_64")]
            oracle: &|_, k, c, _| {
                let x = VALUES[k / 2];
                let [sin, cos] = hardware(x)[usize::from(form == Form::Fsincos)];
                let mut bad = Vec::new();
                for (what, want, at) in [
                    ("sine", sin, usize::from(cos_first)),
                    ("cosine", cos, usize::from(!cos_first)),
                ] {
                    let bytes = &c.mem[0x100 + 8 * at..][..8];
                    let got = f64::from_bits(u64::from_le_bytes(bytes.try_into().unwrap()));
                    let ok = if want == 0.0 || want.is_nan() {
                        got.to_bits() == want.to_bits()
                    } else {
                        // Doubles this close differ by an exact amount.
                        (got - want).abs() <= allowed(x, want)
                    };
                    if !ok {
                        bad.push(format!("{what} of {x:e}: {got:e}, the x87's {want:e}"));
                    }
                }
                bad
            },
            #[cfg(not(target_arch = "x86_64"))]
            oracle: &|_, _, _, _| Vec::new(),
        },
        false,
        |ll| {
            for f in ["sin", "cos"] {
                assert!(ll.contains(&format!("call double @llvm.{f}.f64(")), "{ll}");
            }
            if form == Form::Window {
                assert_eq!(ll.matches("call void @x87_slow_").count(), 1, "{ll}");
            }
        },
    );
    let (n, merged) = MERGED.get();
    if crate::tests_ir::tool("llc").is_some() {
        assert!(n > 0, "{name}: no module takes a sine");
    }
    // llc makes the call for a target whose C library has it (glibc).
    if form != Form::Reload && cfg!(all(target_os = "linux", target_env = "gnu")) {
        assert_eq!(n, merged, "{name}: modules, and those that call sincos");
    }
}

#[test]
fn fsincos_stores_both_results() {
    let (_, body) = case("", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsincos()?;
        a.fstp(qword_ptr(edi))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    check("fsincos_stores_both_results", body, Form::Fsincos);
}

#[test]
fn fsin_and_fcos_of_one_value() {
    let (_, body) = case("", |a| {
        a.fld(qword_ptr(esi))?;
        // One load: a second, after the store, could read another value.
        a.fld(st0)?;
        a.fsin()?;
        a.fstp(qword_ptr(edi))?;
        a.fcos()?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    check("fsin_and_fcos_of_one_value", body, Form::Window);
}

#[test]
fn fsin_and_fcos_of_a_value_loaded_twice() {
    let (_, body) = case("", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsin()?;
        a.fstp(qword_ptr(edi))?;
        a.fld(qword_ptr(esi))?;
        a.fcos()?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    check("fsin_and_fcos_of_a_value_loaded_twice", body, Form::Reload);
}
