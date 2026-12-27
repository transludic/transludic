//! The long-mode pipeline's x87 instructions against the host processor (tests_long_hw.rs).
//! Compiled code computes in f64 what the processor computes in 80 bits, so the processor is
//! set to 53 bits of precision, results go through memory, and the transcendental functions'
//! are compared as singles. Programs read the condition codes from the status word; its other
//! bits (the stack's top, the exceptions) read as zero in compiled code and are masked here.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::tests_long_hw::{Case, Lay, case, check};
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type A = CodeAssembler;
type R = Result<(), IcedError>;

/// Where a case's operands, control word and results are.
const IN: u64 = 0x100;
const CW: u64 = 0xf0;
const OUT: u64 = 0x200;

/// Round to nearest, 53 bits.
const NEAREST: u16 = 0x27f;

/// `body` with `vals` as doubles at `IN` and the control word `cw` loaded.
fn with(
    name: impl Into<String>,
    cw: u16,
    vals: &[f64],
    body: impl Fn(&mut A, &Lay) -> R + 'static,
) -> Case {
    let vals = vals.to_vec();
    case(name, move |a, l| {
        for (k, v) in vals.iter().enumerate() {
            a.mov(rax, v.to_bits())?;
            a.mov(rcx, l.data + IN + 8 * k as u64)?;
            a.mov(qword_ptr(rcx), rax)?;
        }
        a.mov(word_ptr(l.data + CW), cw as u32)?;
        a.fldcw(word_ptr(l.data + CW))?;
        a.mov(rsi, l.data + IN)?;
        a.mov(rdi, l.data + OUT)?;
        body(a, l)?;
        a.ret()
    })
}

/// The condition codes C0, C2 and C3 of the status word, in ax.
fn codes(a: &mut A) -> R {
    a.fnstsw(ax)?;
    a.and(ax, 0x4500)
}

const PAIRS: [(f64, f64); 6] = [
    (1.5, 2.25),
    (-7.0, 3.0),
    (0.1, -0.3),
    (1e300, 1e-10),
    (-0.0, 5.0),
    (123456.789, 0.001),
];

fn arithmetic() -> Vec<Case> {
    let mut out = Vec::new();
    for (x, y) in PAIRS {
        let v = [x, y];
        out.push(with(
            format!("memory operands {x} {y}"),
            NEAREST,
            &v,
            |a, _| {
                a.fld(qword_ptr(rsi))?;
                a.fadd(qword_ptr(rsi + 8))?;
                a.fst(qword_ptr(rdi))?;
                a.fsub(qword_ptr(rsi + 8))?;
                a.fst(qword_ptr(rdi + 8))?;
                a.fsubr(qword_ptr(rsi + 8))?;
                a.fst(qword_ptr(rdi + 16))?;
                a.fmul(qword_ptr(rsi + 8))?;
                a.fst(qword_ptr(rdi + 24))?;
                a.fdiv(qword_ptr(rsi + 8))?;
                a.fst(qword_ptr(rdi + 32))?;
                a.fld(qword_ptr(rsi))?;
                a.fdivr(qword_ptr(rsi + 8))?;
                a.fstp(qword_ptr(rdi + 40))?;
                a.fstp(qword_ptr(rdi + 48))
            },
        ));
        // Each into st(0) and into st(1), whose sources and destinations fsub and fsubr
        // (and fdiv and fdivr) exchange.
        out.push(with(
            format!("register operands {x} {y}"),
            NEAREST,
            &v,
            |a, _| {
                for k in 0..12u64 {
                    a.fld(qword_ptr(rsi))?;
                    a.fld(qword_ptr(rsi + 8))?;
                    match k {
                        0 => a.fadd_2(st0, st1)?,
                        1 => a.fsub_2(st0, st1)?,
                        2 => a.fsubr_2(st0, st1)?,
                        3 => a.fmul_2(st0, st1)?,
                        4 => a.fdiv_2(st0, st1)?,
                        5 => a.fdivr_2(st0, st1)?,
                        6 => a.fadd_2(st1, st0)?,
                        7 => a.fsub_2(st1, st0)?,
                        8 => a.fsubr_2(st1, st0)?,
                        9 => a.fmul_2(st1, st0)?,
                        10 => a.fdiv_2(st1, st0)?,
                        _ => a.fdivr_2(st1, st0)?,
                    }
                    a.fstp(qword_ptr(rdi + 16 * k))?;
                    a.fstp(qword_ptr(rdi + 16 * k + 8))?;
                }
                Ok(())
            },
        ));
        out.push(with(
            format!("popping operations {x} {y}"),
            NEAREST,
            &v,
            |a, _| {
                for k in 0..6u64 {
                    a.fld(qword_ptr(rsi))?;
                    a.fld(qword_ptr(rsi + 8))?;
                    match k {
                        0 => a.faddp(st1, st0)?,
                        1 => a.fsubp(st1, st0)?,
                        2 => a.fsubrp(st1, st0)?,
                        3 => a.fmulp(st1, st0)?,
                        4 => a.fdivp(st1, st0)?,
                        _ => a.fdivrp(st1, st0)?,
                    }
                    a.fstp(qword_ptr(rdi + 8 * k))?;
                }
                Ok(())
            },
        ));
    }
    for x in [0.0, -0.0, 2.0, 0.7, 1e-300, 6.25e10] {
        out.push(with(
            format!("sign and square root {x}"),
            NEAREST,
            &[x],
            |a, _| {
                a.fld(qword_ptr(rsi))?;
                a.fsqrt()?;
                a.fst(qword_ptr(rdi))?;
                a.fchs()?;
                a.fst(qword_ptr(rdi + 8))?;
                a.fabs()?;
                a.fstp(qword_ptr(rdi + 16))
            },
        ));
    }
    out
}

/// Loads and stores of every format, and the stack itself.
fn moves() -> Vec<Case> {
    let mut out = Vec::new();
    for x in [
        0.0,
        -0.0,
        1.0 / 3.0,
        -1e38,
        1e39,
        2.5e-42,
        5e-324,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        out.push(with(
            format!("store as every float {x}"),
            NEAREST,
            &[x],
            |a, _| {
                a.fld(qword_ptr(rsi))?;
                a.fst(dword_ptr(rdi))?;
                a.fst(qword_ptr(rdi + 8))?;
                a.fstp(tbyte_ptr(rdi + 16))?;
                a.fld(dword_ptr(rdi))?;
                a.fstp(qword_ptr(rdi + 32))?;
                a.fld(tbyte_ptr(rdi + 16))?;
                a.fstp(qword_ptr(rdi + 40))
            },
        ));
    }
    // The integers are the inputs' own data.
    out.push(with("load every integer", 0x37f, &[], |a, _| {
        a.fild(word_ptr(rsi))?;
        a.fstp(qword_ptr(rdi))?;
        a.fild(dword_ptr(rsi + 8))?;
        a.fstp(qword_ptr(rdi + 8))?;
        a.fild(qword_ptr(rsi + 16))?;
        a.fstp(qword_ptr(rdi + 16))
    }));
    out.push(with("constants", NEAREST, &[], |a, _| {
        a.fld1()?;
        a.fldz()?;
        a.fldpi()?;
        a.fldl2e()?;
        a.fldl2t()?;
        a.fldlg2()?;
        a.fldln2()?;
        for k in 0..7u64 {
            a.fstp(qword_ptr(rdi + 8 * k))?;
        }
        Ok(())
    }));
    out.push(with(
        "fxch and copies",
        NEAREST,
        &[1.0, 2.0, 3.0],
        |a, _| {
            a.fld(qword_ptr(rsi))?;
            a.fld(qword_ptr(rsi + 8))?;
            a.fld(qword_ptr(rsi + 16))?;
            a.fxch(st0, st1)?;
            a.fxch(st0, st2)?;
            a.fld(st2)?;
            a.fst(st2)?;
            a.fstp(st1)?;
            for k in 0..3u64 {
                a.fstp(qword_ptr(rdi + 8 * k))?;
            }
            Ok(())
        },
    ));
    // What long double code does with its arguments: the first goes out of a full stack.
    out.push(with("a full stack", NEAREST, &[0.5], |a, _| {
        for _ in 0..8 {
            a.fld(qword_ptr(rsi))?;
            a.fadd(qword_ptr(rsi))?;
        }
        for _ in 0..7 {
            a.faddp(st1, st0)?;
        }
        a.fstp(qword_ptr(rdi))
    }));
    out.push(with("fninit", 0xf7f, &[2.5], |a, _| {
        a.fld(qword_ptr(rsi))?;
        a.fninit()?;
        a.fnstcw(word_ptr(rdi))?;
        a.fnstsw(ax)?;
        a.fld(qword_ptr(rsi))?;
        a.frndint()?;
        a.wait()?;
        a.fstp(qword_ptr(rdi + 8))
    }));
    out
}

/// To an integer, in each rounding mode; out of range, the lowest integer.
fn rounding() -> Vec<Case> {
    let mut out = Vec::new();
    for rc in 0..4u16 {
        for x in [
            0.5,
            1.5,
            2.5,
            -0.5,
            -2.5,
            32767.4,
            32767.6,
            -32768.4,
            -32769.0,
            40000.0,
            2147483647.5,
            -2147483648.5,
            1e10,
            -1e18,
            1e19,
            f64::NAN,
            f64::INFINITY,
        ] {
            let cw = NEAREST | rc << 10;
            out.push(with(format!("round {x}, mode {rc}"), cw, &[x], |a, _| {
                a.fnstcw(word_ptr(rdi + 0x40))?;
                a.fld(qword_ptr(rsi))?;
                a.fist(word_ptr(rdi))?;
                a.fist(dword_ptr(rdi + 8))?;
                a.fld(st0)?;
                a.fistp(qword_ptr(rdi + 16))?;
                a.fld(st0)?;
                a.fistp(word_ptr(rdi + 4))?;
                a.fld(st0)?;
                a.fistp(dword_ptr(rdi + 12))?;
                a.fld(st0)?;
                a.fisttp(word_ptr(rdi + 24))?;
                a.fld(st0)?;
                a.fisttp(dword_ptr(rdi + 28))?;
                a.fld(st0)?;
                a.fisttp(qword_ptr(rdi + 32))?;
                a.frndint()?;
                a.fstp(qword_ptr(rdi + 40))
            }));
        }
    }
    out
}

const ORDER: [(f64, f64); 6] = [
    (1.0, 2.0),
    (2.0, 1.0),
    (2.0, 2.0),
    (0.0, -0.0),
    (f64::NAN, 1.0),
    (f64::NEG_INFINITY, f64::INFINITY),
];

fn compares() -> Vec<Case> {
    let mut out = Vec::new();
    for (x, y) in ORDER {
        // Every form, its condition codes to memory.
        out.push(with(
            format!("compare {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                a.fld(qword_ptr(rsi + 8))?;
                a.fstp(dword_ptr(rsi + 16))?;
                a.fld(qword_ptr(rsi + 8))?;
                for k in 0..11u64 {
                    a.fld(qword_ptr(rsi))?;
                    match k {
                        0 => a.fcom(qword_ptr(rsi + 8))?,
                        1 => a.fcom(dword_ptr(rsi + 16))?,
                        2 => a.fcom_2(st0, st1)?,
                        3 => a.fucom(st0, st1)?,
                        4 => a.fcomp(qword_ptr(rsi + 8))?,
                        5 => a.fcomp(dword_ptr(rsi + 16))?,
                        6 => a.fcomp_2(st0, st1)?,
                        7 => a.fucomp(st0, st1)?,
                        8 => a.fcompp()?,
                        9 => a.fucompp()?,
                        _ => a.fxam()?,
                    }
                    match k {
                        0..=3 | 10 => a.fstp(st0)?,
                        8 | 9 => a.fld(qword_ptr(rsi + 8))?,
                        _ => {}
                    }
                    codes(a)?;
                    a.mov(word_ptr(rdi + 2 * k), ax)?;
                }
                a.fstp(st0)
            },
        ));
        // As compilers branch on it: the codes as the flags of an integer comparison. (The
        // status word's other bits come and go with them, so the flags are cleared.)
        out.push(with(
            format!("fnstsw and sahf {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                a.fld(qword_ptr(rsi + 8))?;
                a.fld(qword_ptr(rsi))?;
                a.fcompp()?;
                a.fnstsw(ax)?;
                a.sahf()?;
                a.seta(cl)?;
                a.sete(dl)?;
                a.setp(bl)?;
                a.setb(r8b)?;
                a.xor(eax, eax)
            },
        ));
        // Into memory, and a branch with a value on the stack either way.
        out.push(with(
            format!("the larger of {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                let mut keep = a.create_label();
                a.fld(qword_ptr(rsi))?;
                a.fcom(qword_ptr(rsi + 8))?;
                a.fnstsw(word_ptr(rdi + 8))?;
                a.and(word_ptr(rdi + 8), 0x4500)?;
                a.test(byte_ptr(rdi + 9), 1)?;
                a.je(keep)?;
                a.fstp(st0)?;
                a.fld(qword_ptr(rsi + 8))?;
                a.set_label(&mut keep)?;
                a.fstp(qword_ptr(rdi))
            },
        ));
    }
    for x in [
        1.0,
        -1.0,
        0.0,
        -0.0,
        1e-310,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        -f64::NAN,
    ] {
        out.push(with(format!("fxam {x:?}"), NEAREST, &[x], |a, _| {
            a.fld(qword_ptr(rsi))?;
            a.fxam()?;
            a.fnstsw(ax)?;
            a.fstp(st0)?;
            // With the sign in C1.
            a.and(ax, 0x4700)
        }));
    }
    out
}

fn functions() -> Vec<Case> {
    let mut out = Vec::new();
    for x in [0.0, 0.5, -0.25, 0.99, -1.0] {
        out.push(with(format!("functions of {x}"), NEAREST, &[x], |a, _| {
            a.fld(qword_ptr(rsi))?;
            a.f2xm1()?;
            a.fstp(dword_ptr(rdi))?;
            a.fld(qword_ptr(rsi))?;
            a.fsin()?;
            a.fstp(dword_ptr(rdi + 4))?;
            a.fld(qword_ptr(rsi))?;
            a.fcos()?;
            a.fstp(dword_ptr(rdi + 8))?;
            codes(a)
        }));
    }
    for (x, y) in [
        (2.0, 3.0),
        (0.1, -1.5),
        (1000.0, 0.5),
        (1.0, 7.0),
        (0.125, 2.0),
    ] {
        out.push(with(
            format!("logarithm and arctangent of {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                a.fld(qword_ptr(rsi + 8))?;
                a.fld(qword_ptr(rsi))?;
                a.fyl2x()?;
                a.fstp(dword_ptr(rdi))?;
                a.fld(qword_ptr(rsi + 8))?;
                a.fld(qword_ptr(rsi))?;
                a.fpatan()?;
                a.fstp(dword_ptr(rdi + 4))
            },
        ));
    }
    for (x, y) in [(0.25, 3.0), (-0.2, 2.0), (1e-9, 1.0)] {
        out.push(with(
            format!("fyl2xp1 {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                a.fld(qword_ptr(rsi + 8))?;
                a.fld(qword_ptr(rsi))?;
                a.fyl2xp1()?;
                a.fstp(dword_ptr(rdi))
            },
        ));
    }
    for (x, y) in [
        (7.5, 2.0),
        (-7.5, 2.0),
        (17.0, 5.0),
        (-1.25, 100.0),
        (1e15, 3.0),
        (11.0, -4.0),
        (6.0, 4.0),
    ] {
        // The quotient's low bits are in C0, C3 and C1.
        out.push(with(
            format!("remainders of {x} {y}"),
            NEAREST,
            &[x, y],
            |a, _| {
                a.fld(qword_ptr(rsi + 8))?;
                a.fld(qword_ptr(rsi))?;
                a.fprem()?;
                a.fnstsw(ax)?;
                a.mov(cx, ax)?;
                a.fstp(qword_ptr(rdi))?;
                a.fld(qword_ptr(rsi))?;
                a.fprem1()?;
                a.fnstsw(ax)?;
                a.fstp(qword_ptr(rdi + 8))?;
                a.fstp(st0)?;
                a.and(cx, 0x4700)?;
                a.and(ax, 0x4700)
            },
        ));
    }
    for (x, y) in [
        (1.5, 3.0),
        (3.0, -2.9),
        (-1.0, 10.99),
        (0.0, 5.0),
        (1.0, -1022.0),
    ] {
        out.push(with(format!("fscale {x} {y}"), NEAREST, &[x, y], |a, _| {
            a.fld(qword_ptr(rsi + 8))?;
            a.fld(qword_ptr(rsi))?;
            a.fscale()?;
            a.fstp(st1)?;
            a.fstp(qword_ptr(rdi))
        }));
    }
    out
}

/// Values on the stack across blocks, as in a loop.
fn programs() -> Vec<Case> {
    vec![
        with("a sum in a loop", NEAREST, &[0.0, 1.0], |a, _| {
            let mut again = a.create_label();
            a.fld(qword_ptr(rsi))?;
            a.fld(qword_ptr(rsi + 8))?;
            a.mov(ecx, 20)?;
            a.set_label(&mut again)?;
            a.fadd_2(st1, st0)?;
            a.fld1()?;
            a.fadd_2(st0, st0)?;
            a.fdivp(st1, st0)?;
            a.dec(ecx)?;
            a.jne(again)?;
            a.fstp(st0)?;
            a.fstp(qword_ptr(rdi))
        }),
        // exp, as the C libraries' long double one goes: 2^x is 2^(x - n) * 2^n.
        with("a power of two", NEAREST, &[3.75], |a, _| {
            a.fld(qword_ptr(rsi))?;
            a.fld(st0)?;
            a.frndint()?;
            a.fsub_2(st1, st0)?;
            a.fxch(st0, st1)?;
            a.f2xm1()?;
            a.fld1()?;
            a.faddp(st1, st0)?;
            a.fscale()?;
            a.fstp(st1)?;
            a.fstp(dword_ptr(rdi))
        }),
    ]
}

pub(crate) fn all() -> Vec<Case> {
    [
        arithmetic(),
        moves(),
        rounding(),
        compares(),
        functions(),
        programs(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn x87_arithmetic_cases() {
    check(arithmetic(), "x87-arithmetic");
}

#[test]
fn x87_move_cases() {
    check(moves(), "x87-moves");
}

#[test]
fn x87_rounding_cases() {
    check(rounding(), "x87-rounding");
}

#[test]
fn x87_compare_cases() {
    check(compares(), "x87-compares");
}

#[test]
fn x87_function_cases() {
    check(functions(), "x87-functions");
}

#[test]
fn x87_program_cases() {
    check(programs(), "x87-programs");
}
