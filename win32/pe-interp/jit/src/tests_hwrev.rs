//! The integer, MMX and SSE truncation lowerings against the host CPU (Intel SDM defined
//! results only), not the interpreter: shifts by cl, rcr, packssdw, cvttss2si, cvttps2pi.

use iced_x86::code_asm::*;
use runtime::Flags;
use std::sync::atomic::Ordering::Relaxed;

use crate::Ent;
use crate::Jit;
use crate::tests_exec::{Asm, CODE, DATA, DONE, SPAN, STACK, VALS, case, put, test_ctx};

const SHIFT_CASES: usize = 7;

fn cases() -> Vec<(String, Asm)> {
    vec![
        case("shl eax, cl", |a| {
            a.shl(eax, cl)?;
            a.ret()
        }),
        case("shr eax, cl", |a| {
            a.shr(eax, cl)?;
            a.ret()
        }),
        case("sar eax, cl", |a| {
            a.sar(eax, cl)?;
            a.ret()
        }),
        case("rcr eax, 1", |a| {
            a.rcr(eax, 1)?;
            a.ret()
        }),
        case("rcr eax, 5", |a| {
            a.rcr(eax, 5)?;
            a.ret()
        }),
        case("rcr ax, 3", |a| {
            a.rcr(ax, 3)?;
            a.ret()
        }),
        case("rcr al, 7", |a| {
            a.rcr(al, 7)?;
            a.ret()
        }),
        // 7: packssdw
        case("packssdw", |a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.movq(mm1, qword_ptr(esi + 8))?;
            a.packssdw(mm0, mm1)?;
            a.movq(qword_ptr(edi), mm0)?;
            a.ret()
        }),
        // 8: cvttss2si
        case("cvttss2si", |a| {
            a.cvttss2si(eax, dword_ptr(esi))?;
            a.ret()
        }),
        // 9: cvttps2pi
        case("cvttps2pi", |a| {
            a.cvttps2pi(mm0, qword_ptr(esi))?;
            a.movq(qword_ptr(edi), mm0)?;
            a.ret()
        }),
    ]
}

#[cfg(target_arch = "x86_64")]
fn hw_int(k: usize, a: u32, c: u32, fl: u32) -> (u32, u32) {
    use std::arch::asm;
    let (mut a, mut f) = (a, fl as u64);
    unsafe {
        macro_rules! run {
            ($op:literal) => {
                asm!("push {f}", "popfq", $op, "pushfq", "pop {f}",
                    f = inout(reg) f, inout("eax") a, in("ecx") c)
            };
        }
        match k {
            0 => run!("shl eax, cl"),
            1 => run!("shr eax, cl"),
            2 => run!("sar eax, cl"),
            3 => run!("rcr eax, 1"),
            4 => run!("rcr eax, 5"),
            5 => run!("rcr ax, 3"),
            _ => run!("rcr al, 7"),
        }
    }
    (a, f as u32)
}

#[cfg(target_arch = "x86_64")]
fn cvtt_hw(x: u32) -> u32 {
    use std::arch::x86_64::*;
    unsafe { _mm_cvttss_si32(_mm_castsi128_ps(_mm_cvtsi32_si128(x as i32))) as u32 }
}

#[cfg(target_arch = "x86_64")]
fn packs_hw(d: [u32; 2], s: [u32; 2]) -> u64 {
    use std::arch::x86_64::*;
    unsafe {
        // MMX packssdw mm: words sat(d0) sat(d1) sat(s0) sat(s1) (SDM PACKSSDW); the SSE2 form
        // on z = [d0, d1, s0, s1] gives the same four words in its low qword.
        let z = _mm_set_epi32(s[1] as i32, s[0] as i32, d[1] as i32, d[0] as i32);
        let r = _mm_packs_epi32(z, z);
        _mm_cvtsi128_si64(r) as u64
    }
}

const FV: [u32; 24] = [
    0x3f80_0000,
    0xbfc0_0000,
    0x0000_0000,
    0x8000_0000,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0xffc1_2345,
    0x7f80_0001,
    0x0000_0001,
    0x807f_ffff,
    0x7f7f_ffff,
    0x4049_0fdb,
    0x4f00_0000,
    0x4eff_ffff,
    0xcf00_0000,
    0xceff_ffff,
    0xcf00_0001,
    0xbf7f_ffff,
    0x3fff_ffff,
    0x4f80_0000,
    0xc6fa_0000,
    0x4700_0000,
    0xbf00_0000,
];

#[cfg(target_arch = "x86_64")]
#[test]
fn review_hw_cross_check() {
    let _serial = crate::tests_exec::serial();
    let cases = cases();
    let mut ctx = test_ctx(cases.len() as u32);
    let mut heads = Vec::new();
    for (k, (name, f)) in cases.iter().enumerate() {
        let at = CODE + k as u32 * SPAN;
        put(&mut ctx, at, name, f);
        heads.push(at);
    }
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.pending = heads.clone();
    while !j.pending.is_empty() {
        j.compile_batch(&ctx);
        j.collect(true);
    }
    let fb0 = crate::FALLBACK_CALLS.load(Relaxed);
    let mut bad = Vec::new();
    let mut n = 0u64;
    for (k, ((name, _), &h)) in cases.iter().zip(&heads).enumerate() {
        let Some(&Ent::Done(i)) = j.map.get(&h) else {
            panic!("{name}: not compiled");
        };
        let reset = |ctx: &mut runtime::Context| {
            let r = &mut ctx.cpu.regs;
            (r.esi, r.edi, r.esp) = (DATA, DATA + 0x40, STACK);
            ctx.memory.write::<u32>(STACK, DONE);
        };
        if k < SHIFT_CASES {
            for &x in &VALS {
                for c in [
                    0u32,
                    1,
                    2,
                    7,
                    16,
                    31,
                    32,
                    33,
                    63,
                    0xff,
                    0x1234_5601,
                    0xffff_ff1f,
                ] {
                    for fl in [0x2u32, 0x8d7, 0x803, 0x0c6] {
                        reset(&mut ctx);
                        ctx.cpu.regs.eax = x;
                        ctx.cpu.regs.ecx = c;
                        ctx.cpu.flags = Flags::from_bits_retain(fl);
                        let _ = j.exec(&mut ctx, i);
                        n += 1;
                        let (wa, wf) = hw_int(k, x, c, fl);
                        // Defined flags only (SDM SAL/SAR/SHL/SHR, RCL/RCR).
                        let cnt = match k {
                            0..=2 => c & 31,
                            3 => 1,
                            4 => 5,
                            5 => 3,
                            _ => 7,
                        };
                        let mask = if cnt == 0 {
                            0x8d5
                        } else if k < 3 {
                            0xc5 | if cnt == 1 { 0x800 } else { 0 }
                        } else {
                            0xd5 | if cnt == 1 { 0x800 } else { 0 }
                        };
                        let (ga, gf) = (ctx.cpu.regs.eax, ctx.cpu.flags.bits());
                        if ga != wa || (gf ^ wf) & mask != 0 {
                            bad.push(format!(
                                "{name}: eax {x:#x} ecx {c:#x} fl {fl:#x} -> {ga:#x} {gf:#x}, hw {wa:#x} {wf:#x} (mask {mask:#x})"
                            ));
                        }
                    }
                }
            }
        } else if k == 7 {
            for &d0 in &VALS {
                for &d1 in &VALS {
                    for (s0, s1) in [(d1, d0), (0x7fff, 0xffff_8000), (0x8000, 0xffff_7fff)] {
                        reset(&mut ctx);
                        ctx.memory.write::<u32>(DATA, d0);
                        ctx.memory.write::<u32>(DATA + 4, d1);
                        ctx.memory.write::<u32>(DATA + 8, s0);
                        ctx.memory.write::<u32>(DATA + 12, s1);
                        let _ = j.exec(&mut ctx, i);
                        n += 1;
                        let got = ctx.memory.read::<u64>(DATA + 0x40);
                        let want = packs_hw([d0, d1], [s0, s1]);
                        if got != want {
                            bad.push(format!(
                                "{name}: {d0:#x} {d1:#x} {s0:#x} {s1:#x} -> {got:#x}, hw {want:#x}"
                            ));
                        }
                    }
                }
            }
        } else {
            for &x in &FV {
                for &y in &FV {
                    reset(&mut ctx);
                    ctx.memory.write::<u32>(DATA, x);
                    ctx.memory.write::<u32>(DATA + 4, y);
                    let _ = j.exec(&mut ctx, i);
                    n += 1;
                    if k == 8 {
                        let (g, w) = (ctx.cpu.regs.eax, cvtt_hw(x));
                        if g != w {
                            bad.push(format!("{name}: {x:#x} -> {g:#x}, hw {w:#x}"));
                        }
                    } else {
                        let g = ctx.memory.read::<u64>(DATA + 0x40);
                        let w = cvtt_hw(x) as u64 | (cvtt_hw(y) as u64) << 32;
                        if g != w {
                            bad.push(format!("{name}: {x:#x} {y:#x} -> {g:#x}, hw {w:#x}"));
                        }
                    }
                }
            }
        }
    }
    let fb = crate::FALLBACK_CALLS.load(Relaxed) - fb0;
    eprintln!("review_hw_cross_check: {n} runs, {fb} fallback calls");
    assert_eq!(fb, 0, "a case ran a fallback (not lowered)");
    assert!(
        bad.is_empty(),
        "{} wrong: {}",
        bad.len(),
        bad[..bad.len().min(10)].join("; ")
    );
}
