//! The flags around a divide whose error handler may change them (codexrev17 on codex 3a35267b9:
//! where nothing after the divide reads the arithmetic flags of before it, the way past a divide
//! without an error carries only the other bits of the word).
//!
//! The quotient, the remainder and TEST's flags are worked out here (Intel SDM vol. 2A IDIV: the
//! quotient is cut towards zero and the remainder has the dividend's sign; TEST: SF, ZF and PF
//! from the result, CF and OF cleared). The flags IDIV itself leaves are undefined in the SDM, and
//! compiled code may drop them (deusex-web CLAUDE.md, leftover values). So the cases that read the
//! flags straight after the divide run only where it has an error: the instruction is then undone,
//! the handler finds SUB's flags (SDM vol. 2B SUB), changes CF and goes on after the divide, and
//! what the reader sees is worked out here too. AF after TEST is undefined as well, and is taken
//! out of the word that the function keeps.

use iced_x86::code_asm::*;

use crate::tests_exec::Asm;
use crate::tests_tcexec::{DivMode, with_div_mode};
use crate::tests_tcexec_fns::{DATA, Hooks, Out, b, check_ir, fun};

/// What reads the flags between the divide and TEST, or what else the block has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// PF as a divide error's handler left it, read in the same block and at its end.
    Setp,
    Jp,
    /// SF, ZF, PF and CF as the handler left them.
    Lahf,
    /// Nothing reads them; the block also has an XMM register, or the x87 stack.
    Xmm,
    X87,
}

fn body(case: Case) -> Asm {
    b(move |a| {
        let mut even = a.create_label();
        match case {
            Case::Xmm => a.movd(xmm1, ebx)?,
            Case::X87 => a.fld1()?,
            _ => (),
        }
        a.sub(eax, ebx)?;
        a.cdq()?;
        a.idiv(ecx)?;
        match case {
            Case::Setp => a.setp(bl)?,
            Case::Jp => {
                a.jp(even)?;
                a.lea(edi, ptr(edi + 1))?;
                a.set_label(&mut even)?;
            }
            Case::Lahf => a.lahf()?,
            // The handler changes XMM0 and ST(0).
            Case::Xmm => a.paddd(xmm1, xmm0)?,
            Case::X87 => a.fadd_2(st0, st0)?,
        }
        a.test(edx, edx)?;
        // The word in a register as well: CF, PF, ZF, SF, DF and OF. TEST leaves AF undefined.
        a.pushfd()?;
        a.pop(ebp)?;
        a.and(ebp, 0xcc5)?;
        if case == Case::X87 {
            a.fstp(dword_ptr(esi + 0x40))?;
        }
        a.ret()
    })
}

/// A line `X = and i32 ..., -2246` (all but CF, PF, ZF, SF and OF) whose X a phi takes from a
/// block: the way past the divide without the flags of before it (tests_tcexec_fns.rs
/// tc_divide_packed_flags).
fn masked(ll: &str) -> bool {
    ll.lines().any(|line| {
        let Some((v, rest)) = line.trim().split_once(" = and i32 ") else {
            return false;
        };
        rest.ends_with(", -2246") && ll.contains(&format!(" = phi i32 [ {v}, %"))
    })
}

const MINUEND: [i32; 6] = [0, 1, i32::MAX, -12, 14, i32::MIN];
const SUBTRAHEND: [i32; 6] = [1, 1, -1, 4, 33, 0];
const DIVISOR: [i32; 4] = [0, -1, 1, 7];
const DF: u32 = 1 << 10;

/// EAX, EDX and the flags TEST leaves (CF, PF, ZF, SF, OF) for a divide without an error.
fn by_hand(k: usize) -> Option<(u32, u32, u32)> {
    let dividend = MINUEND[k / 4].wrapping_sub(SUBTRAHEND[k / 4]) as i64;
    let divisor = DIVISOR[k % 4] as i64;
    if divisor == 0 || dividend / divisor > i32::MAX as i64 {
        return None;
    }
    let (quotient, rest) = (dividend / divisor, (dividend % divisor) as u32);
    let pf = u32::from((rest as u8).count_ones() % 2 == 0) << 2;
    let zf = u32::from(rest == 0) << 6;
    let sf = (rest >> 31) << 7;
    Some((quotient as u32, rest, pf | zf | sf))
}

/// SUB's flags as LAHF orders them (SF, ZF, 0, AF, 0, PF, 1, CF): what a divide with an error,
/// which is undone, leaves for its handler.
fn sub_flags(k: usize) -> u32 {
    let (x, y) = (MINUEND[k / 4] as u32, SUBTRAHEND[k / 4] as u32);
    let r = x.wrapping_sub(y);
    let cf = u32::from(x < y);
    let pf = u32::from((r as u8).count_ones() % 2 == 0) << 2;
    // A borrow into bit 4.
    let af = (x ^ y ^ r) & 0x10;
    let zf = u32::from(r == 0) << 6;
    let sf = (r >> 31) << 7;
    sf | zf | af | pf | 2 | cf
}

#[test]
fn flags_across_a_divide() {
    for case in [Case::Setp, Case::Jp, Case::Lahf, Case::Xmm, Case::X87] {
        let vector = matches!(case, Case::Xmm | Case::X87);
        // A case that reads the flags after the divide only has the runs with an error.
        let runs: Vec<usize> = (0..24)
            .filter(|&k| vector || by_hand(k).is_none())
            .collect();
        assert_eq!(runs.len(), if vector { 24 } else { 8 });
        // DF set in every other row.
        let df = |k: usize| k / 4 % 2 == 0;
        let calls = with_div_mode(DivMode::Resume, || {
            check_ir(
                "flags_across_a_divide",
                vec![fun(&format!("{case:?}"), body(case), vec![])],
                runs.len(),
                &Hooks {
                    prep: &|i, ctx| {
                        let k = runs[i];
                        let r = &mut ctx.cpu.regs;
                        (r.eax, r.ebx) = (MINUEND[k / 4] as u32, SUBTRAHEND[k / 4] as u32);
                        r.ecx = DIVISOR[k % 4] as u32;
                        if df(k) {
                            ctx.cpu.flags |= runtime::Flags::DF;
                        }
                    },
                    oracle: &|_, i, c: &Out, _| {
                        let k = runs[i];
                        let Some((quotient, rest, flags)) = by_hand(k) else {
                            // The handler (tests_tcexec.rs `div_hook`) adds 16 to EBX and changes
                            // CF; then SETP writes BL, JP passes over the step of EDI, LAHF
                            // writes AH.
                            let flags = sub_flags(k) ^ 1;
                            let pf = flags >> 2 & 1;
                            let moved = (SUBTRAHEND[k / 4] as u32).wrapping_add(16);
                            let (got, want) = match case {
                                Case::Setp => (c.regs[3], (moved & !0xff) | pf),
                                Case::Jp => (c.regs[5], DATA + 0x100 + (1 - pf)),
                                // The runtime has no AF (runtime/src/flags.rs): bit 4 is left out.
                                Case::Lahf => (c.regs[0] >> 8 & 0xef, flags & 0xef),
                                Case::Xmm | Case::X87 => return Vec::new(),
                            };
                            if got == want {
                                return Vec::new();
                            }
                            return vec![format!(
                                "run {k}: {case:?} after the handler {got:#x}, by hand {want:#x}"
                            )];
                        };
                        let got = (c.regs[0], c.regs[2], c.regs[7]);
                        let want = (quotient, rest, flags | if df(k) { DF } else { 0 });
                        if got == want {
                            return Vec::new();
                        }
                        vec![format!(
                            "run {k}: EAX, EDX and EBP's flags {got:x?}, by hand {want:x?}"
                        )]
                    },
                },
                false,
                |ll| {
                    // The way past the divide without the flags of before it.
                    if vector {
                        assert!(masked(ll), "{case:?}: {ll}");
                    }
                },
            );
        });
        assert!(calls > 0, "{case:?}");
    }
}

/// `by_hand`'s own arithmetic on the rows that matter: -16 / 7 is -2 and leaves -2 (SF, and
/// 0xfe has seven bits set), -19 / 1 leaves 0 (ZF, PF), the least integer by -1 has no quotient.
#[test]
fn the_expected_values() {
    let run = |row: usize, divisor: usize| by_hand(4 * row + divisor);
    assert_eq!(run(3, 3), Some((-2i32 as u32, -2i32 as u32, 0x80)));
    assert_eq!(run(4, 2), Some((-19i32 as u32, 0, 0x44)));
    assert_eq!(run(4, 3), Some((-2i32 as u32, -5i32 as u32, 0x80)));
    assert_eq!(run(0, 1), Some((1, 0, 0x44)));
    assert_eq!(run(2, 1), None);
    assert_eq!(run(5, 1), None);
    assert_eq!(run(1, 0), None);
    // SUB's flags: 0 - 1 borrows all the way (CF, AF, SF; 0xff has even parity), 1 - 1 is 0 (ZF,
    // PF), the greatest integer less -1 borrows at the top only, -12 - 4 is -16 (0xf0), 14 - 33 is
    // -19 (0xed, six bits set), the least integer less 0 is itself.
    let flags: Vec<u32> = (0..6).map(|row| sub_flags(4 * row)).collect();
    assert_eq!(flags, [0x97, 0x46, 0x87, 0x86, 0x87, 0x86]);
}
