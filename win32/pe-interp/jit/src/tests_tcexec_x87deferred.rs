//! What reads a sum whose NaN hasn't been quieted yet (deusex-web issue 2444, codexrev11). FLD m64
//! of a signaling NaN gives the quiet one; an x87 window leaves that to the first use of the
//! value, through a FADDP too. Expected values are the Intel SDM's (vol. 1): a sum with one NaN is
//! that NaN, quiet (4.8.3.5, table 4-7), FCHS and FABS change only its sign (8.3.5), and FST m32
//! keeps the top 23 bits of its fraction (4.8.3.5).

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

/// [esi], then the sum with 1.0 and with -0.0.
const SUMS: [(u64, [u64; 2]); 4] = [
    (0x7ff0_0000_0000_0123, [0x7ff8_0000_0000_0123; 2]),
    (0xfff0_1111_2222_3333, [0xfff8_1111_2222_3333; 2]),
    (0x7ff8_5555_6666_7777, [0x7ff8_5555_6666_7777; 2]),
    // -0.75
    (
        0xbfe8_0000_0000_0000,
        [0x3fd0_0000_0000_0000, 0xbfe8_0000_0000_0000],
    ),
];

/// The single FST m32 stores for each double above: the NaNs' by the rule, 0.25 and -0.75 exact.
fn single(sum: u64) -> u32 {
    match sum & (i64::MAX as u64) {
        0x7ff8_0000_0000_0123 => 0x7fc0_0000 | (sum >> 32) as u32 & 0x8000_0000,
        0x7ff8_1111_2222_3333 => 0x7fc0_8889 | (sum >> 32) as u32 & 0x8000_0000,
        0x7ff8_5555_6666_7777 => 0x7fc2_aaab | (sum >> 32) as u32 & 0x8000_0000,
        0x3fd0_0000_0000_0000 => 0x3e80_0000 | (sum >> 32) as u32 & 0x8000_0000,
        0x3fe8_0000_0000_0000 => 0x3f40_0000 | (sum >> 32) as u32 & 0x8000_0000,
        _ => unreachable!("{sum:x}"),
    }
}

/// `sign`, then both stores, the single first if `narrow`. The other operand is 1.0, or -0.0,
/// which LLVM can drop from the sum: then nothing but the window's own quieting is left.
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
    let tops = [8, 2];
    check_ir(
        "tc_x87_deferred_readers",
        vec![fun(&name, body, vec![])],
        SUMS.len() * tops.len(),
        &Hooks {
            prep: &|k, ctx| {
                // Empty, and just room for both loads.
                ctx.cpu.fpu.st_top = tops[k % 2];
                ctx.cpu.fpu.control = 0x027f;
                let p = ctx.cpu.regs.esi;
                ctx.memory.write::<u64>(p, SUMS[k / 2].0);
            },
            oracle: &|_, k, c, _| {
                let sum = SUMS[k / 2].1[usize::from(zero)];
                let want = match sign {
                    Sign::Keep => sum,
                    Sign::Chs => sum ^ 1 << 63,
                    Sign::Abs => sum & !(1 << 63),
                };
                let (top, st, ..) = c.fpu;
                let word = |at: usize| u32::from_le_bytes(c.mem[at..at + 4].try_into().unwrap());
                let got = (
                    top,
                    st[top],
                    u64::from(word(0x104)) << 32 | u64::from(word(0x100)),
                    word(0x108),
                );
                let want = (tops[k % 2] - 1, want, want, single(want));
                if got == want {
                    vec![]
                } else {
                    vec![format!("top, st0, [edi], [edi+8] {got:x?}, want {want:x?}")]
                }
            },
        },
        false,
        |ll| {
            // The FLD is quieted after the sum, not before it.
            let hot = ll.split("define internal").next().unwrap();
            let (before, after) = hot.rsplit_once("fadd double").unwrap();
            assert!(!before.contains("call double @llvm.canonicalize.f64"));
            assert!(after.contains("call double @llvm.canonicalize.f64"));
        },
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
