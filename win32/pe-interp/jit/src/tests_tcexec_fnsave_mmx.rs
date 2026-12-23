//! fnsave/frstor in a tc IR function that also holds mm registers in its locals (issue 2881).
//! The MMX registers alias the x87 data registers' low 64 bits (Intel SDM vol. 1 9.2.1), so the
//! fnsave image's register for an empty slot is the mm register there, and frstor rewrites all
//! eight mm registers from the image. The runtime's fnsave and frstor (fpu.rs image_reg,
//! load_stack) do that; the IR must hand them its mm locals and take them back, and forget
//! the lanes it remembers after frstor. Compared against the interpreter, which runs the same
//! runtime image code on the runtime CPU's own MMX registers.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{check, fun};

#[test]
fn tc_fnsave_frstor_carry_the_mmx_registers() {
    let cases = vec![
        // fninit empties the stack, so the image's register 0 is mm0: [esi+0x10] (SDM). Without
        // the copy, the image holds mm0's entry value.
        case("movq mm0, then fnsave", |a| {
            a.fninit()?;
            a.movq(mm0, qword_ptr(esi + 0x10))?;
            a.fnsave(ptr(edi))?;
            a.emms()?;
            a.ret()
        }),
        // frstor puts back the saved mm1 (its entry value): the qword stored after it and mm1 at
        // exit are that, not [esi+0x18].
        case("fnsave, movq mm1, emms, frstor", |a| {
            a.fnsave(ptr(edi))?;
            a.movq(mm1, qword_ptr(esi + 0x18))?;
            a.movq(qword_ptr(edi + 0x80), mm1)?;
            a.emms()?;
            a.frstor(ptr(edi))?;
            a.movq(qword_ptr(edi + 0x88), mm1)?;
            a.emms()?;
            a.ret()
        }),
    ];
    let v = cases
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_fnsave_frstor_mmx", v, 16);
}
