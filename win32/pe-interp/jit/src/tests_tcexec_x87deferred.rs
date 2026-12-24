//! Arithmetic, sign operations and both store widths with finite and NaN inputs.

use iced_x86::code_asm::*;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{Hooks, check_ir, fun};

/// The instruction between the sum and the stores.
#[derive(Clone, Copy, Debug)]
enum Sign {
    Keep,
    Chs,
    Abs,
}

const INPUT: [u64; 4] = [
    0x7ff0_0000_0000_0123,
    0xfff0_1111_2222_3333,
    0x7ff8_5555_6666_7777,
    (-0.75f64).to_bits(),
];

fn check(sign: Sign, narrow: bool, zero: bool) {
    let (name, body) = case(
        format!("a sum, then {sign:?}, single first {narrow}, -0.0 {zero}"),
        move |a| {
            if zero {
                a.fldz()?;
                a.fchs()?;
            } else {
                a.fld1()?;
            }
            a.fld(qword_ptr(esi))?;
            a.faddp(st1, st0)?;
            match sign {
                Sign::Keep => {}
                Sign::Chs => a.fchs()?,
                Sign::Abs => a.fabs()?,
            }
            if narrow {
                a.fst(dword_ptr(edi + 8))?;
                a.fst(qword_ptr(edi))?;
            } else {
                a.fst(qword_ptr(edi))?;
                a.fst(dword_ptr(edi + 8))?;
            }
            a.ret()
        },
    );
    check_ir(
        "tc_x87_sum_readers",
        vec![fun(&name, body, vec![])],
        INPUT.len(),
        &Hooks {
            prep: &|k, ctx| ctx.memory.write::<u64>(ctx.cpu.regs.esi, INPUT[k]),
            ..Hooks::none()
        },
        false,
        |_| {},
    );
}

#[test]
fn deferred_sum_readers() {
    for sign in [Sign::Keep, Sign::Chs, Sign::Abs] {
        for (narrow, zero) in [(false, false), (true, false), (false, true), (true, true)] {
            check(sign, narrow, zero);
        }
    }
}
