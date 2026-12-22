//! A control word loaded at the end of a block, with the next op that rounds by it in a
//! successor block of the region (front.rs lower: the mode check at a dirty block's end;
//! deusex-web issue 2753). Without that check the successor starts under the region's mode and
//! a region compiled for 53 bits multiplies at 53 bits under PC = 24 bits.
//! - An inlined callee that only loads the control word and returns (Quake's
//!   Sys_LowFPPrecision: `fldcw [m]; ret`), the multiply in the caller's block after the call.
//! - `fldcw [m]; jnz L` (taken: eax is 1), the multiply at L, past a `ud2` on the other path.
#![cfg(target_arch = "x86_64")]

use iced_x86::code_asm::*;

use crate::tests_x87p::{changed_inside, mul};

#[test]
fn an_inlined_fldcw_ret_is_seen_by_the_callers_next_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    changed_inside(
        "fldcw; ret",
        |a| {
            let mut g = a.create_label();
            mul(a, 16)?;
            a.call(g)?;
            mul(a, 32)?;
            a.ret()?;
            a.set_label(&mut g)?;
            a.fldcw(word_ptr(esi + 24))?;
            a.ret()
        },
        false,
    );
}

#[test]
fn fldcw_then_a_branch_is_seen_by_the_next_blocks_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    changed_inside(
        "fldcw; jnz",
        |a| {
            let mut l = a.create_label();
            mul(a, 16)?;
            a.test(eax, eax)?;
            a.fldcw(word_ptr(esi + 24))?;
            a.jnz(l)?;
            a.ud2()?;
            a.set_label(&mut l)?;
            mul(a, 32)?;
            a.ret()
        },
        false,
    );
}
