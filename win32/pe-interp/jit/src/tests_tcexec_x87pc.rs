//! tc IR's x87 arithmetic and fsqrt under the control word's precision and rounding control,
//! and fldcw's notice (deusex-web issues 2463, 2552, 2568), each run whole against the
//! interpreter (tests_tcexec_fns' harness). Rust mode calls runtime x87_add .. x87_sqrt with
//! ctx.cpu.fpu.control and gives the notice at fldcw (FPU::set_control); the IR calls the same
//! helpers when the control word isn't plain (llvm.rs x87_pc) and gives the notice the fldcw
//! recorded (ir::S_FCWNOTE) on the way out (llvm.rs fcw_note).

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{CODE, Fun, SPAN, check, fun};

/// Under control word `cw` (stored and loaded first): fadd, fsub, fsubr, fmul, fdiv, fdivr
/// from m64, fmulp/fdivp/faddp between registers, fiadd and fidivr, fsqrt, and fmul/fdiv on
/// the starting stack's registers, on the harness's doubles; each result stored as a double.
fn arith(a: &mut CodeAssembler, cw: u16) -> Result<(), IcedError> {
    a.mov(word_ptr(edi + 0x60), cw as u32)?;
    a.fldcw(word_ptr(edi + 0x60))?;
    a.fld(qword_ptr(esi + 0x80))?;
    a.fadd(qword_ptr(esi + 0x88))?;
    a.fstp(qword_ptr(edi))?;
    a.fld(qword_ptr(esi + 0x90))?;
    a.fsub(qword_ptr(esi + 0x98))?;
    a.fstp(qword_ptr(edi + 0x08))?;
    a.fld(qword_ptr(esi + 0xa0))?;
    a.fsubr(qword_ptr(esi + 0x80))?;
    a.fstp(qword_ptr(edi + 0x10))?;
    a.fld(qword_ptr(esi + 0x88))?;
    a.fmul(qword_ptr(esi + 0x90))?;
    a.fstp(qword_ptr(edi + 0x18))?;
    a.fld(qword_ptr(esi + 0x98))?;
    a.fdiv(qword_ptr(esi + 0xa0))?;
    a.fstp(qword_ptr(edi + 0x20))?;
    a.fld(qword_ptr(esi + 0xa8))?;
    a.fdivr(qword_ptr(esi + 0x80))?;
    a.fstp(qword_ptr(edi + 0x28))?;
    a.fld(qword_ptr(esi + 0x88))?;
    a.fld(qword_ptr(esi + 0x90))?;
    a.fld(qword_ptr(esi + 0xb0))?;
    a.fmulp(st1, st0)?;
    a.fdivp(st1, st0)?;
    a.fld(qword_ptr(esi + 0xb8))?;
    a.faddp(st1, st0)?;
    a.fstp(qword_ptr(edi + 0x30))?;
    a.fld(qword_ptr(esi + 0x98))?;
    a.fiadd(dword_ptr(esi + 0x04))?;
    a.fidivr(dword_ptr(esi + 0x08))?;
    a.fstp(qword_ptr(edi + 0x38))?;
    a.fld(qword_ptr(esi + 0xb0))?;
    a.fabs()?;
    a.fsqrt()?;
    a.fstp(qword_ptr(edi + 0x40))?;
    a.fld(qword_ptr(esi + 0x88))?;
    a.fsqrt()?;
    a.fstp(qword_ptr(edi + 0x48))?;
    a.fmul_2(st0, st2)?;
    a.fdiv_2(st1, st0)?;
    a.fsubr_2(st0, st3)?;
    Ok(())
}

/// Every precision control (24, reserved, 53, 64 bits) with every rounding control, the plain
/// ones (nearest, 53 or 64 bits) included, and the harness's own control words (no fldcw: its
/// rounding control varies by run).
#[test]
fn tc_x87_pc_rc() {
    // PC = 24 is opt-in (runtime fpu_pc.rs): on, so the 24-bit control words take their path.
    let _pc = crate::tests_exec::pc_scope(true);
    let mut cases = Vec::new();
    for pc in [0u16, 1, 2, 3] {
        for rc in [0u16, 1, 2, 3] {
            let cw = 0x7f | pc << 8 | rc << 10;
            cases.push(case(&format!("arith under {cw:#06x}"), move |a| {
                arith(a, cw)?;
                a.ret()
            }));
        }
    }
    cases.push(case("arith under the harness's control word", |a| {
        a.fld(qword_ptr(esi + 0x80))?;
        a.fdiv(qword_ptr(esi + 0x98))?;
        a.fsqrt()?;
        a.fmul_2(st0, st1)?;
        a.fstp(qword_ptr(edi))?;
        a.fadd_2(st0, st2)?;
        a.ret()
    }));
    let v = cases
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_x87_pc_rc", v, 16);
}

/// fldcw's notice: a control word with PC 24 or 64 bits gives it (once each, 24's text and
/// 64's) though the function loads 0x027f back before it returns; 0x027f alone gives none; one
/// recorded before a call comes before the callee's own (the interpreter's fldcw there).
#[test]
fn tc_fcw_notice() {
    fn ld(a: &mut CodeAssembler, at: i32, cw: u32) -> Result<(), IcedError> {
        a.mov(word_ptr(edi + at), cw)?;
        a.fldcw(word_ptr(edi + at))
    }
    let mk = |name: &str, notice: &'static [&'static str], body: Asm, callees: Vec<Asm>| Fun {
        notice: Some(notice),
        ..fun(name, body, callees)
    };
    let back = |cw: u32| -> Asm {
        Box::new(move |a: &mut CodeAssembler| {
            ld(a, 0x60, cw)?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.fadd(qword_ptr(esi + 0x88))?;
            a.fstp(qword_ptr(edi))?;
            ld(a, 0x62, 0x027f)?;
            a.ret()
        })
    };
    let cases = vec![
        mk(
            "fldcw 0x007f, then 0x027f",
            &["24 bits"],
            back(0x007f),
            Vec::new(),
        ),
        mk(
            "fldcw 0x0c7f, then 0x027f",
            &["24 bits"],
            back(0x0c7f),
            Vec::new(),
        ),
        mk(
            "fldcw 0x037f, then 0x027f",
            &["64 bits"],
            back(0x037f),
            Vec::new(),
        ),
        mk("fldcw 0x027f only", &[], back(0x027f), Vec::new()),
        mk(
            "fldcw 0x007f, a call (its fldcw 0x037f), 0x027f",
            &["24 bits", "64 bits"],
            Box::new(|a: &mut CodeAssembler| {
                ld(a, 0x60, 0x007f)?;
                a.fld(qword_ptr(esi + 0x80))?;
                a.fstp(qword_ptr(edi))?;
                // The callee's slot: the four cases before, this one's.
                a.call(CODE as u64 + 5 * SPAN as u64)?;
                ld(a, 0x62, 0x027f)?;
                a.ret()
            }),
            vec![Box::new(|a: &mut CodeAssembler| {
                ld(a, 0x64, 0x037f)?;
                a.ret()
            })],
        ),
    ];
    check("tc_fcw_notice", cases, 4);
}
