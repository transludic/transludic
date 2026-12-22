//! aam 0 (Intel SDM vol. 2A AAM: #DE when the immediate is 0) at the head of a block whose flags
//! its predecessor computed (issue 2882). A fault leaves the flags as they were before the
//! instruction, so the #DE context, which the handler resumes with, has cmp's ZF. liveness()
//! must count aam 0 as a place the flags leave, as it does div/idiv; otherwise the edge passes
//! the block's stale entry flags. Compared against the interpreter, whose aam 0 faults before
//! touching the flags.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec::{DivMode, with_div_mode};
use crate::tests_tcexec_fns::{check, fun};

#[test]
fn tc_aam_zero_after_a_jump_sees_the_live_flags() {
    const N: usize = 4;
    let body = case("", |a| {
        let mut l = a.create_label();
        a.cmp(eax, eax)?;
        a.jmp(l)?;
        a.set_label(&mut l)?;
        a.db(&[0xd4, 0x00])?; // aam 0
        a.setz(cl)?;
        a.mov(dword_ptr(edi + 4), ecx)?;
        // Every tracked flag defined before the exit, so L's live-in is only what aam 0's rule
        // adds (else the ret's live-out would make the edge carry cmp's flags anyway).
        a.test(ebx, ebx)?;
        a.ret()
    })
    .1;
    let calls = with_div_mode(DivMode::Resume, || {
        check(
            "tc_aam_zero_after_a_jump",
            vec![fun("aam 0 after a jmp", body, Vec::new())],
            N,
        )
    });
    assert_eq!(calls as usize, 2 * N, "the handler's calls");
}
