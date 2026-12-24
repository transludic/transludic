use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{check, fun};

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
/// ones (nearest, 53 or 64 bits) included, and the assumed nearest mode on entry.
#[test]
fn tc_x87_pc_rc() {
    let _pc = crate::tests_exec::pc_scope(false);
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
