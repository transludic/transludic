//! The sign masks (MOVMSKPS, MOVMSKPD, PMOVMSKB on XMM and MMX registers; ir::Packed MaskPs,
//! MaskPd, MaskB), against this host's instructions and the interpreter, alone and after the
//! compares that usually feed them, and the machine code they become: one mask instruction, not
//! a shift and an or per bit.

#![cfg(all(test, target_arch = "x86_64"))]

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_asm::{host, tools, wasm};
use crate::tests_tcexec_fns::{Fun, Hooks, check_ir, fun};
use crate::tests_tcexec_native::whole;

/// NaNs of both signs, quiet and signalling, the zeros, infinities and numbers.
const SINGLES: [u32; 12] = [
    0x7fc0_0000,
    0xffc0_0000,
    0x7f80_0001,
    0xffbf_ffff,
    0x0000_0000,
    0x8000_0000, // -0.0
    0x7f80_0000,
    0xff80_0000,
    0x3f80_0000, // 1.0
    0xbf80_0000,
    0x0000_0001,
    0xc2f7_0000,
];

/// Singles whose sum with any single has one sign, whichever comes first.
const FINITE: [u32; 6] = [
    0x0000_0000,
    0x8000_0000,
    0x3f80_0000,
    0xbf80_0000,
    0x0000_0001,
    0xc2f7_0000,
];

const DOUBLES: [u64; 10] = [
    0x7ff8_0000_0000_0000,
    0xfff8_0000_0000_0000,
    0x7ff0_0000_0000_0001,
    0xfff7_ffff_ffff_ffff,
    0x0000_0000_0000_0000,
    0x8000_0000_0000_0000, // -0.0
    0xfff0_0000_0000_0000,
    0x3ff0_0000_0000_0000, // 1.0
    0xbff0_0000_0000_0000,
    0x0000_0000_8000_0000, // a low dword that looks negative
];

const BYTES: [u8; 6] = [0, 1, 0x7f, 0x80, 0xff, 0x81];

fn mix(x: &mut u64) -> u64 {
    // splitmix64
    *x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *x;
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

/// Run k's input: sixteen bytes at [esi] and at [esi + 0x10], a dword at [esi + 0x20] and a
/// finite single at [esi + 0x24], for an addition whose result's sign is looked at: the sum of
/// two NaNs has the sign of the one that the compiler put first.
/// The first 128 runs walk one set bit through the first operand; the rest are singles,
/// doubles, bytes or random bits, the second operand's lanes often equal to the first's.
fn window(k: usize) -> [u8; 0x100] {
    let mut w = [0u8; 0x100];
    let mut r = 0x6d61_736b ^ (k as u64) << 24;
    let (a, b): (u128, u128) = if k < 128 {
        (1 << k, 1 << ((k * 7 + 3) % 128))
    } else {
        let mut v = [0u128; 2];
        for x in &mut v {
            *x = match k % 4 {
                0 => (0..4).fold(0, |v, _| {
                    v << 32 | SINGLES[(mix(&mut r) % 12) as usize] as u128
                }),
                1 => (0..2).fold(0, |v, _| {
                    v << 64 | DOUBLES[(mix(&mut r) % 10) as usize] as u128
                }),
                2 => (0..16).fold(0, |v, _| v << 8 | BYTES[(mix(&mut r) % 6) as usize] as u128),
                _ => (mix(&mut r) as u128) << 64 | mix(&mut r) as u128,
            };
        }
        // Some of the second operand's lanes are the first's: equal compares.
        let lane = [0xff, 0xffff_ffff, u64::MAX as u128][k / 4 % 3];
        let step = [8, 32, 64][k / 4 % 3];
        for at in (0..128).step_by(step) {
            if mix(&mut r) % 2 == 0 {
                v[1] = v[1] & !(lane << at) | v[0] & (lane << at);
            }
        }
        (v[0], v[1])
    };
    w[..0x10].copy_from_slice(&a.to_le_bytes());
    w[0x10..0x20].copy_from_slice(&b.to_le_bytes());
    w[0x20..0x24].copy_from_slice(&(mix(&mut r) as u32).to_le_bytes());
    w[0x24..0x28].copy_from_slice(&FINITE[(mix(&mut r) % 6) as usize].to_le_bytes());
    w
}

type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;

/// Functions of the window: operands at [esi] and [esi + 0x10], results at [edi + n].
const CASES: &[(&str, Body)] = &[
    ("movmskps", |a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movmskps(eax, xmm0)?;
        a.mov(dword_ptr(edi), eax)
    }),
    ("movmskpd", |a| {
        a.movupd(xmm3, xmmword_ptr(esi))?;
        a.movmskpd(edx, xmm3)?;
        a.mov(dword_ptr(edi), edx)
    }),
    ("pmovmskb xmm", |a| {
        a.movdqu(xmm1, xmmword_ptr(esi))?;
        a.pmovmskb(ecx, xmm1)?;
        a.mov(dword_ptr(edi), ecx)
    }),
    ("pmovmskb mm", |a| {
        a.movq(mm2, qword_ptr(esi))?;
        a.pmovmskb(eax, mm2)?;
        a.mov(dword_ptr(edi), eax)?;
        a.movq(mm5, qword_ptr(esi + 8))?;
        a.pmovmskb(eax, mm5)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        a.emms()
    }),
    ("the three masks of one register", |a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movmskps(eax, xmm0)?;
        a.movmskpd(ecx, xmm0)?;
        a.pmovmskb(edx, xmm0)?;
        a.mov(dword_ptr(edi), eax)?;
        a.mov(dword_ptr(edi + 4), ecx)?;
        a.mov(dword_ptr(edi + 8), edx)
    }),
    ("the three masks of one register, joined", |a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movmskps(eax, xmm0)?;
        a.movmskpd(ecx, xmm0)?;
        a.pmovmskb(edx, xmm0)?;
        a.mov(dword_ptr(edi + 4), edx)?;
        a.shl(ecx, 4)?;
        a.or(eax, ecx)?;
        a.shl(edx, 8)?;
        a.or(eax, edx)?;
        a.mov(dword_ptr(edi), eax)
    }),
    ("cmpps, each predicate, then movmskps", |a| {
        a.movups(xmm1, xmmword_ptr(esi + 0x10))?;
        for p in 0..8 {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.cmpps(xmm0, xmm1, p)?;
            a.movmskps(eax, xmm0)?;
            a.mov(dword_ptr(edi + 4 * p), eax)?;
        }
        Ok(())
    }),
    ("cmpps with memory, then movmskps", |a| {
        a.movups(xmm2, xmmword_ptr(esi))?;
        a.cmpps(xmm2, xmmword_ptr(esi + 0x10), 1)?;
        a.movmskps(ecx, xmm2)?;
        a.mov(dword_ptr(edi), ecx)
    }),
    ("cmppd, each predicate, then movmskpd", |a| {
        a.movupd(xmm1, xmmword_ptr(esi + 0x10))?;
        for p in 0..8 {
            a.movupd(xmm0, xmmword_ptr(esi))?;
            a.cmppd(xmm0, xmm1, p)?;
            a.movmskpd(eax, xmm0)?;
            a.mov(dword_ptr(edi + 4 * p), eax)?;
        }
        Ok(())
    }),
    ("the integer compares, then their masks", |a| {
        a.movdqu(xmm1, xmmword_ptr(esi + 0x10))?;
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.pcmpeqb(xmm0, xmm1)?;
        a.pmovmskb(eax, xmm0)?;
        a.mov(dword_ptr(edi), eax)?;
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.pcmpgtb(xmm0, xmm1)?;
        a.pmovmskb(eax, xmm0)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.pcmpeqw(xmm0, xmm1)?;
        a.pmovmskb(eax, xmm0)?;
        a.mov(dword_ptr(edi + 8), eax)?;
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.pcmpeqd(xmm0, xmm1)?;
        a.movmskps(eax, xmm0)?;
        a.mov(dword_ptr(edi + 12), eax)?;
        a.movmskpd(eax, xmm0)?;
        a.mov(dword_ptr(edi + 16), eax)
    }),
    ("the mm compares, then pmovmskb", |a| {
        a.movq(mm1, qword_ptr(esi + 0x10))?;
        a.movq(mm0, qword_ptr(esi))?;
        a.pcmpeqb(mm0, mm1)?;
        a.pmovmskb(eax, mm0)?;
        a.mov(dword_ptr(edi), eax)?;
        a.movq(mm0, qword_ptr(esi))?;
        a.pcmpgtb(mm0, mm1)?;
        a.pmovmskb(ecx, mm0)?;
        a.mov(dword_ptr(edi + 4), ecx)?;
        a.emms()
    }),
    // Near misses of a whole register: lanes that were written one at a time.
    ("a register with lanes written alone", |a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.addss(xmm0, dword_ptr(esi + 0x24))?;
        a.movmskps(eax, xmm0)?;
        a.mov(dword_ptr(edi), eax)?;
        a.mov(edx, dword_ptr(esi + 0x20))?;
        a.pinsrw(xmm0, edx, 3)?;
        a.pmovmskb(ecx, xmm0)?;
        a.mov(dword_ptr(edi + 4), ecx)?;
        a.movsd_2(xmm0, qword_ptr(esi + 0x18))?;
        a.movmskpd(eax, xmm0)?;
        a.mov(dword_ptr(edi + 8), eax)?;
        a.movd(xmm0, edx)?;
        a.movmskps(eax, xmm0)?;
        a.mov(dword_ptr(edi + 12), eax)?;
        a.pmovmskb(eax, xmm0)?;
        a.mov(dword_ptr(edi + 16), eax)
    }),
    // The compare in one block, the mask in another, the register changed on one path.
    ("the mask after a branch", |a| {
        let mut skip = a.create_label();
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movups(xmm1, xmmword_ptr(esi + 0x10))?;
        a.cmpps(xmm0, xmm1, 2)?;
        a.mov(eax, dword_ptr(esi + 0x20))?;
        a.test(eax, 1)?;
        a.jz(skip)?;
        a.xorps(xmm0, xmm1)?;
        a.set_label(&mut skip)?;
        a.movmskps(eax, xmm0)?;
        a.mov(dword_ptr(edi), eax)?;
        a.pmovmskb(ecx, xmm0)?;
        a.mov(dword_ptr(edi + 4), ecx)
    }),
    // As code that sorts boxes by their sides does: all, none or some.
    ("branches on the mask", |a| {
        let mut all = a.create_label();
        let mut none = a.create_label();
        let mut done = a.create_label();
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.cmpps(xmm0, xmmword_ptr(esi + 0x10), 1)?;
        a.movmskps(eax, xmm0)?;
        a.cmp(eax, 15)?;
        a.je(all)?;
        a.test(eax, eax)?;
        a.jz(none)?;
        a.mov(dword_ptr(edi), 2)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        a.jmp(done)?;
        a.set_label(&mut all)?;
        a.mov(dword_ptr(edi), 1)?;
        a.jmp(done)?;
        a.set_label(&mut none)?;
        a.mov(dword_ptr(edi), 0)?;
        a.set_label(&mut done)?;
        a.mov(dword_ptr(edi + 8), eax)
    }),
    ("the mask in a loop, beside a packed add", |a| {
        let mut top = a.create_label();
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.movdqu(xmm1, xmmword_ptr(esi + 0x10))?;
        a.mov(ecx, dword_ptr(esi + 0x20))?;
        a.and(ecx, 7)?;
        a.add(ecx, 1)?;
        a.xor(edx, edx)?;
        a.set_label(&mut top)?;
        a.movmskps(eax, xmm0)?;
        a.rol(edx, 4)?;
        a.add(edx, eax)?;
        a.pmovmskb(eax, xmm0)?;
        a.xor(edx, eax)?;
        a.paddd(xmm0, xmm1)?;
        a.sub(ecx, 1)?;
        a.jnz(top)?;
        a.mov(dword_ptr(edi), edx)
    }),
    ("the mask alone in a loop", |a| {
        let mut top = a.create_label();
        a.movdqu(xmm0, xmmword_ptr(esi))?;
        a.mov(ecx, dword_ptr(esi + 0x20))?;
        a.and(ecx, 7)?;
        a.add(ecx, 1)?;
        a.xor(edx, edx)?;
        a.set_label(&mut top)?;
        a.movmskpd(eax, xmm0)?;
        a.rol(edx, 2)?;
        a.add(edx, eax)?;
        a.sub(ecx, 1)?;
        a.jnz(top)?;
        a.mov(dword_ptr(edi), edx)
    }),
];

fn cases() -> Vec<(String, Asm)> {
    CASES
        .iter()
        .map(|&(name, body)| {
            case(name, move |a| {
                body(a)?;
                a.ret()
            })
        })
        .collect()
}

#[test]
fn tc_sign_masks_native() {
    if !tools("tests_tcexec_movmsk") {
        return;
    }
    whole("tc_sign_masks", cases(), &window, 224, false);
}

/// Each mask is its one instruction, and a compare in front of it the compare's: no shift,
/// shuffle or lane extraction is left of a lane-by-lane form.
#[test]
fn tc_sign_mask_is_one_instruction() {
    if !tools("tests_tcexec_movmsk") {
        return;
    }
    let pick = |name: &str| {
        let body = cases().into_iter().find(|c| c.0 == name);
        fun(name, body.expect(name).1, Vec::new())
    };
    // The case, its mask instructions and its compares.
    let want: &[(&str, &[(&str, usize)])] = &[
        ("movmskps", &[("movmskps", 1)]),
        ("movmskpd", &[("movmskpd", 1)]),
        ("pmovmskb xmm", &[("pmovmskb", 1)]),
        ("pmovmskb mm", &[("pmovmskb", 2)]),
        // Without the joined case's own `shl` and `or` (whose shifts and ZF bit pack as `shll`),
        // so the strict no-shift check below still catches any lane-by-lane mask lowering.
        (
            "the three masks of one register",
            &[("movmskps", 1), ("movmskpd", 1), ("pmovmskb", 1)],
        ),
        (
            "cmpps with memory, then movmskps",
            &[("movmskps", 1), ("cmpltps", 1)],
        ),
        (
            "the integer compares, then their masks",
            &[("pmovmskb", 3), ("movmskps", 1), ("movmskpd", 1)],
        ),
        ("the mm compares, then pmovmskb", &[("pmovmskb", 2)]),
        (
            "the mask after a branch",
            &[("movmskps", 1), ("pmovmskb", 1)],
        ),
    ];
    for (k, (name, counts)) in want.iter().enumerate() {
        check_ir(
            &format!("tc_sign_mask_asm_{k}"),
            vec![pick(name)],
            8,
            &Hooks::none(),
            |ll| {
                let code = host(name, ll);
                for (what, n) in *counts {
                    let got = code.iter().filter(|m| m == what).count();
                    assert_eq!(got, *n, "{name}: {what}\n{code:?}\n{ll}");
                }
                let by_lane = |m: &&String| {
                    [
                        "shr", "shl", "sar", "psrl", "psll", "pshuf", "shufp", "pextr",
                    ]
                    .iter()
                    .any(|p| m.starts_with(p))
                };
                let left: Vec<_> = code.iter().filter(by_lane).collect();
                assert!(left.is_empty(), "{name}: {left:?}\n{code:?}\n{ll}");
                // wasm has the operation too, for each width. The eight bytes of an MMX
                // register may be widened to eight words first (i16x8.extend_low_i8x16_s): a
                // word's sign is then its byte's, and the mask's eight bits are the same.
                let code = wasm(name, ll);
                let mmx = name.starts_with("pmovmskb mm") || name.starts_with("the mm compares");
                for (what, n) in *counts {
                    let what = match *what {
                        "movmskps" => "i32x4.bitmask",
                        "movmskpd" => "i64x2.bitmask",
                        "pmovmskb" => "i8x16.bitmask",
                        _ => continue,
                    };
                    let words = |m: &str| mmx && what == "i8x16.bitmask" && m == "i16x8.bitmask";
                    let got = code.iter().filter(|m| *m == what || words(m)).count();
                    assert_eq!(got, *n, "{name}: {what}\n{code:?}\n{ll}");
                }
            },
        );
    }
}

/// A loop whose only whole-register operation is a mask has the entry it had as shifts and
/// ors: no specialized primary entry (llvm.rs `primary_entry` gives one to a short loop of
/// packed operations, as the second function here).
#[test]
fn tc_sign_mask_loop_entry() {
    let looped = |packed: bool| -> Asm {
        Box::new(move |a| {
            let mut top = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut top)?;
            a.movmskps(eax, xmm0)?;
            a.add(edx, eax)?;
            a.rol(edx, 3)?;
            if packed {
                a.paddd(xmm0, xmm1)?;
            }
            a.dec(ecx)?;
            a.jnz(top)?;
            a.mov(dword_ptr(edi), edx)?;
            a.ret()
        })
    };
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let w = window(k + 100);
        let x = |at: usize| u128::from_le_bytes(w[at..at + 16].try_into().unwrap());
        ctx.cpu64.xmm[..2].copy_from_slice(&[x(0), x(16)]);
    };
    for (packed, primary) in [(false, 0), (true, 3)] {
        let cases = (0..3)
            .map(|enter| Fun {
                enter,
                ..fun(
                    &format!("mask loop, packed {packed}, entered at block {enter}"),
                    looped(packed),
                    vec![],
                )
            })
            .collect();
        check_ir(
            &format!("tc_sign_mask_loop_entry_{packed}"),
            cases,
            48,
            &Hooks {
                prep: &prep,
                ..Hooks::none()
            },
            |ll| {
                assert_eq!(
                    ll.matches("%primary = icmp eq i32 %pc_in").count(),
                    primary,
                    "packed {packed}\n{ll}"
                );
            },
        );
    }
}
