//! The sine and the cosine of one value, each stored: LLVM may merge the two calls into one
//! sincos. Both results have the interpreter's bits.

use crate::tests_exec::case;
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

fn check(name: &str, body: crate::tests_exec::Asm, one_window: bool) {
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
            ..Hooks::none()
        },
        false,
        |ll| {
            for f in ["sin", "cos"] {
                assert!(ll.contains(&format!("call double @llvm.{f}.f64(")), "{ll}");
            }
            if one_window {
                assert_eq!(ll.matches("call void @x87_slow_").count(), 1, "{ll}");
            }
        },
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
    check("fsincos_stores_both_results", body, false);
}

#[test]
fn fsin_and_fcos_of_one_value() {
    let (_, body) = case("", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsin()?;
        a.fstp(qword_ptr(edi))?;
        a.fld(qword_ptr(esi))?;
        a.fcos()?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    check("fsin_and_fcos_of_one_value", body, true);
}
