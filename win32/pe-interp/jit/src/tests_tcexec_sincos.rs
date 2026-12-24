//! Both results match the interpreter, and lie as close to the host's own x87 as the two
//! accuracies allow (`allowed`).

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
/// Zero signs are exact (SDM vol. 2A FSIN, FCOS: the sine of -0 is -0, its cosine 1).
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
                        crate::tests_tcexec_fns::same_double(got.to_bits(), want.to_bits())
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
        |_| {},
    );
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

#[test]
fn trig_out_of_range_and_c2() {
    // E6.2: compiled fsin/fcos/fsincos/fptan match the interpreter on both in-range (clearing
    // stale C2) and out-of-range (|x| >= 2^63: setting C2, leaving ST(0) and TOP unchanged).
    let vals = [
        1.0,
        f64::from_bits(0x43df_ffff_ffff_ffff), // 2^63 - 1024 (in range)
        9_223_372_036_854_775_808.0,           // 2^63 (out of range)
        -1e20,                                 // out of range
        f64::INFINITY,                         // clears C2, NaN
    ];
    let cases = vec![
        fun(
            "fsin_c2",
            case("", |a| {
                a.fld(qword_ptr(esi))?;
                a.fxam()?;
                a.fsin()?;
                a.fnstsw(word_ptr(edi + 16))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            })
            .1,
            vec![],
        ),
        fun(
            "fcos_c2",
            case("", |a| {
                a.fld(qword_ptr(esi))?;
                a.fxam()?;
                a.fcos()?;
                a.fnstsw(word_ptr(edi + 16))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            })
            .1,
            vec![],
        ),
        fun(
            "fsincos_c2",
            case("", |a| {
                a.fld(qword_ptr(esi))?;
                a.fxam()?;
                a.fsincos()?;
                a.fnstsw(word_ptr(edi + 16))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            })
            .1,
            vec![],
        ),
        fun(
            "fptan_c2",
            case("", |a| {
                a.fld(qword_ptr(esi))?;
                a.fxam()?;
                a.fptan()?;
                a.fnstsw(word_ptr(edi + 16))?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            })
            .1,
            vec![],
        ),
    ];
    check_ir(
        "trig_out_of_range_and_c2",
        cases,
        vals.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<f64>(DATA, vals[k]);
            },
            ..Hooks::none()
        },
        |_| {},
    );
}
