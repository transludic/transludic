//! irsimd: tc IR's lowerings of the SSE, MMX and x87 classes tc_supported (tc/src/codegen/tcir.rs)
//! didn't admit: each run whole against the interpreter (tests_tcexec_fns' harness), over the
//! harness's sixteen starting states (singles: signs, zeros, infinity, a QNaN, a denormal, 1.0
//! ..; the x87 stack 0-3 deep with DVALS, so fxam sees an empty stack and a double subnormal,
//! fprem underflowing operands). The interpreter's semantics are the hardware's: runtime
//! tests_fpu_native.rs (fprem, fprem1, fxam against this host's x87) and tests_simd_native below
//! (sqrt and division against this host's SSE).

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{CODE, Fun, Hooks, SPAN, check, check_hooked, check_target, fun};

/// Singles the harness's data lacks: SNaNs (positive, negative), a negative QNaN, -1, -0, the
/// smallest denormal, +inf, -inf.
const SPECIAL32: [u32; 8] = [
    0x7f80_0005,
    0xff90_0000,
    0xffc0_0002,
    0xbf80_0000,
    0x8000_0000,
    0x0000_0001,
    0x7f80_0000,
    0xff80_0000,
];

/// Doubles for fxam and fprem the harness's DVALS lack: NaNs (an SNaN: fld m64 quiets it),
/// negative zero's partner -inf, the smallest subnormal, the largest finite, an exact multiple.
const SPECIAL64: [u64; 8] = [
    0x7ff8_0000_0000_0001,
    0xfff4_0000_dead_beef,
    0x0000_0000_0000_0001,
    0x7fef_ffff_ffff_ffff,
    0x8000_0000_0000_0000,
    0x4022_0000_0000_0000,
    0x4008_0000_0000_0000,
    0xc01c_0000_0000_0000,
];

/// Store SPECIAL64 at edi + 0x80.. (mov dword pairs).
fn put64(a: &mut CodeAssembler) -> Result<(), IcedError> {
    for (k, v) in SPECIAL64.iter().enumerate() {
        let at = 0x80 + 8 * k as u32;
        a.mov(dword_ptr(edi + at), *v as u32)?;
        a.mov(dword_ptr(edi + at + 4), (*v >> 32) as u32)?;
    }
    Ok(())
}

fn run(name: &str, cases: Vec<(String, Asm)>, runs: usize) {
    let v = cases
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check(name, v, runs);
}

/// sqrtss, sqrtps, divss, divps: register and memory sources, a destination that is also the
/// source, results to memory and left in the registers.
fn sqrt_div_cases() -> Vec<(String, Asm)> {
    vec![
        case("sqrtss xmm, xmm", |a| {
            a.sqrtss(xmm0, xmm1)?;
            a.sqrtss(xmm2, xmm2)?;
            a.sqrtss(xmm3, xmm4)?;
            a.ret()
        }),
        case("sqrtss xmm, m32", |a| {
            a.sqrtss(xmm0, dword_ptr(esi))?;
            a.sqrtss(xmm1, dword_ptr(esi + 4))?;
            a.sqrtss(xmm2, dword_ptr(esi + 12))?;
            a.sqrtss(xmm3, dword_ptr(esi + 28))?;
            a.movss(dword_ptr(edi), xmm0)?;
            a.ret()
        }),
        case("sqrtps xmm, xmm", |a| {
            a.sqrtps(xmm0, xmm1)?;
            a.sqrtps(xmm2, xmm2)?;
            a.sqrtps(xmm5, xmm7)?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.ret()
        }),
        case("sqrtps xmm, m128", |a| {
            a.sqrtps(xmm0, xmmword_ptr(esi))?;
            a.sqrtps(xmm1, xmmword_ptr(esi + 16))?;
            a.sqrtps(xmm2, xmmword_ptr(esi + 0x30))?;
            a.ret()
        }),
        case("divss xmm, xmm", |a| {
            a.divss(xmm0, xmm1)?;
            a.divss(xmm2, xmm2)?;
            a.divss(xmm3, xmm6)?;
            a.ret()
        }),
        case("divss xmm, m32", |a| {
            a.divss(xmm0, dword_ptr(esi))?;
            a.divss(xmm1, dword_ptr(esi + 8))?;
            a.divss(xmm4, dword_ptr(esi + 20))?;
            a.ret()
        }),
        case("divps xmm, xmm", |a| {
            a.divps(xmm0, xmm1)?;
            a.divps(xmm2, xmm2)?;
            a.divps(xmm7, xmm3)?;
            a.movups(xmmword_ptr(edi + 16), xmm7)?;
            a.ret()
        }),
        case("divps xmm, m128", |a| {
            a.divps(xmm0, xmmword_ptr(esi))?;
            a.divps(xmm3, xmmword_ptr(esi + 0x20))?;
            a.ret()
        }),
        // SNaNs and QNaNs of both signs, -1, -0, a denormal, infinities (the harness's data
        // has no SNaN): quieting, the default NaN, -0's sqrt.
        case("sqrt and div of specials", |a| {
            for (k, v) in SPECIAL32.iter().enumerate() {
                a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *v)?;
            }
            a.sqrtps(xmm0, xmmword_ptr(edi + 0x40))?;
            a.sqrtps(xmm1, xmmword_ptr(edi + 0x50))?;
            a.movups(xmm2, xmmword_ptr(edi + 0x50))?;
            a.divps(xmm2, xmmword_ptr(edi + 0x40))?;
            a.movups(xmm3, xmmword_ptr(edi + 0x40))?;
            a.divps(xmm3, xmm3)?;
            for k in 0..8u32 {
                a.sqrtss(xmm4, dword_ptr(edi + 0x40 + 4 * k))?;
                a.movss(dword_ptr(edi + 4 * k), xmm4)?;
                a.movss(xmm5, dword_ptr(edi + 0x40 + 4 * k))?;
                a.divss(xmm5, dword_ptr(edi + 0x40 + 4 * ((k + 3) % 8)))?;
                a.movss(dword_ptr(edi + 0x20 + 4 * k), xmm5)?;
            }
            a.ret()
        }),
        // Lanes the front end holds (xget) across the op: a sum over the results.
        case("sqrtps then addps, divss then movss", |a| {
            a.movups(xmm0, xmmword_ptr(esi + 0x40))?;
            a.sqrtps(xmm1, xmm0)?;
            a.addps(xmm1, xmm0)?;
            a.divss(xmm1, xmm0)?;
            a.movss(dword_ptr(edi + 4), xmm1)?;
            a.movups(xmmword_ptr(edi + 0x20), xmm1)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_sqrt_div() {
    run("tc_simd_sqrt_div", sqrt_div_cases(), 16);
}

/// fxam on the stack as the run starts (empty, or DVALS: zeros, infinities, 1e-310, NaN-free),
/// after pushes of special doubles from memory, and after a pop back to empty; fnstsw shows
/// the codes with the top.
fn xam_cases() -> Vec<(String, Asm)> {
    vec![
        case("fxam st(0) as entered", |a| {
            a.fxam()?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        case("fxam of loaded doubles", |a| {
            for k in 0..8u32 {
                a.fld(qword_ptr(esi + 0x80 + 8 * k))?;
                a.fxam()?;
                a.fnstsw(word_ptr(edi + 2 * k))?;
                a.fstp(st0)?;
            }
            a.ret()
        }),
        case("fxam of singles and integers", |a| {
            for k in 0..6u32 {
                a.fld(dword_ptr(esi + 4 * k))?;
                a.fxam()?;
                a.fnstsw(word_ptr(edi + 2 * k))?;
                a.fchs()?;
                a.fxam()?;
                a.fnstsw(word_ptr(edi + 0x20 + 2 * k))?;
                a.fstp(st0)?;
            }
            a.ret()
        }),
        case("fxam of NaNs, subnormal, max, -0", |a| {
            put64(a)?;
            for k in 0..8u32 {
                a.fld(qword_ptr(edi + 0x80 + 8 * k))?;
                a.fxam()?;
                a.fnstsw(word_ptr(edi + 2 * k))?;
                a.fstp(st0)?;
            }
            a.ret()
        }),
        case("fxam after pops", |a| {
            a.fld1()?;
            a.fldz()?;
            a.fchs()?;
            a.fstp(st0)?;
            a.fstp(st0)?;
            a.fxam()?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        // fxam's codes feed a branch (fnstsw; sahf; jcc), as CRT classification code does.
        case("fxam then sahf branch", |a| {
            let mut nan = a.create_label();
            let mut done = a.create_label();
            a.fxam()?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.jp(nan)?;
            a.mov(ecx, 1)?;
            a.jmp(done)?;
            a.set_label(&mut nan)?;
            a.mov(ecx, 2)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_fxam() {
    run("tc_simd_fxam", xam_cases(), 16);
}

/// fprem and fprem1 on the stack as entered (0-3 deep: underflowing operands read st[7]), on
/// pairs of DVALS from memory (zeros, infinities, 1e-310 against 1e300: partial remainders),
/// and the CRT's fmod loop (fprem until C2 clears).
fn prem_cases() -> Vec<(String, Asm)> {
    let mut v = vec![
        case("fprem as entered", |a| {
            a.fprem()?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        case("fprem1 as entered", |a| {
            a.fprem1()?;
            a.fnstsw(ax)?;
            a.ret()
        }),
    ];
    for (n, one) in [("fprem", false), ("fprem1", true)] {
        v.push(case(&format!("{n} of memory pairs"), move |a| {
            for k in 0..7u32 {
                a.fld(qword_ptr(esi + 0x80 + 8 * k + 8))?;
                a.fld(qword_ptr(esi + 0x80 + 8 * k))?;
                if one {
                    a.fprem1()?;
                } else {
                    a.fprem()?;
                }
                a.fnstsw(word_ptr(edi + 2 * k))?;
                a.fstp(qword_ptr(edi + 0x20 + 8 * k))?;
                a.fstp(st0)?;
            }
            a.ret()
        }));
        v.push(case(&format!("{n} loop to completion"), move |a| {
            let mut again = a.create_label();
            a.fld(qword_ptr(esi + 0x88))?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.set_label(&mut again)?;
            if one {
                a.fprem1()?;
            } else {
                a.fprem()?;
            }
            a.fnstsw(ax)?;
            a.sahf()?;
            a.jp(again)?;
            a.fstp(qword_ptr(edi))?;
            a.fstp(st0)?;
            a.ret()
        }));
    }
    for (n, one) in [("fprem", false), ("fprem1", true)] {
        v.push(case(&format!("{n} of NaNs and specials"), move |a| {
            put64(a)?;
            for k in 0..8u32 {
                a.fld(qword_ptr(edi + 0x80 + 8 * ((k + 5) % 8)))?;
                a.fld(qword_ptr(edi + 0x80 + 8 * k))?;
                if one {
                    a.fprem1()?;
                } else {
                    a.fprem()?;
                }
                a.fnstsw(word_ptr(edi + 2 * k))?;
                a.fstp(qword_ptr(edi + 0x20 + 8 * k))?;
                a.fstp(st0)?;
            }
            a.ret()
        }));
    }
    // 1e300 by 3 (partial: C2 set) and on to the end, then 2^64 by 3 (quotient bits past 2^53).
    v.push(case("fprem partial then complete", |a| {
        let mut again = a.create_label();
        a.mov(dword_ptr(edi + 0x40), 0x4008_0000)?;
        a.mov(dword_ptr(edi + 0x3c), 0)?;
        a.fld(qword_ptr(edi + 0x3c))?;
        a.mov(dword_ptr(edi + 0x40), 0x7e37_e43c)?;
        a.mov(dword_ptr(edi + 0x3c), 0x8800_759cu32)?;
        a.fld(qword_ptr(edi + 0x3c))?;
        a.set_label(&mut again)?;
        a.inc(ecx)?;
        a.fprem()?;
        a.fnstsw(ax)?;
        a.mov(word_ptr(edi + 0x48), ax)?;
        a.sahf()?;
        a.jp(again)?;
        a.fstp(qword_ptr(edi))?;
        a.mov(dword_ptr(edi + 0x40), 0x43f0_0000)?;
        a.mov(dword_ptr(edi + 0x3c), 0)?;
        a.fld(qword_ptr(edi + 0x3c))?;
        a.fprem()?;
        a.fnstsw(word_ptr(edi + 8))?;
        a.fstp(qword_ptr(edi + 0x10))?;
        a.fstp(st0)?;
        a.ret()
    }));
    v
}

#[test]
fn tc_simd_fprem() {
    run("tc_simd_fprem", prem_cases(), 16);
}

/// The interpreter's sqrtps, divps, sqrtss and divss (xmm0, xmm1) against this host's SSE (the
/// hardware oracle; the default MXCSR: nearest, no FTZ/DAZ): specials (signed zeros, infinities,
/// QNaNs and SNaNs of both signs, denormals, the largest finite) in every lane pairing, then
/// random singles. (fprem, fprem1, fxam: runtime tests_fpu_native.rs.)
#[cfg(target_arch = "x86_64")]
#[test]
fn simd_native() {
    use std::arch::asm;
    let special: [u32; 16] = [
        0x0000_0000,
        0x8000_0000,
        0x3f80_0000,
        0xbf80_0000,
        0x7f80_0000,
        0xff80_0000,
        0x7fc0_0001,
        0xffc0_0002,
        0x7f80_0005,
        0xff90_0000,
        0x0000_0001,
        0x807f_ffff,
        0x7f7f_ffff,
        0x4049_0fdb,
        0x4080_0000,
        0xc0a0_0000,
    ];
    let mut s = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s as u32
    };
    let pack = |l: [u32; 4]| l.iter().rev().fold(0u128, |v, &x| v << 32 | x as u128);
    let mut pairs = Vec::new();
    for (i, &x) in special.iter().enumerate() {
        for k in 0..16 {
            let y = |j: usize| special[(k + 5 * j) % 16];
            let xs = [
                x,
                special[(i + 1) % 16],
                special[(i + 7) % 16],
                x ^ 0x8000_0000,
            ];
            pairs.push((pack(xs), pack([y(0), y(1), y(2), y(3)])));
        }
    }
    for _ in 0..3000 {
        pairs.push((
            pack([rnd(), rnd(), rnd(), rnd()]),
            pack([rnd(), rnd(), rnd(), rnd()]),
        ));
    }
    // sqrtps xmm0, xmm1; divps; sqrtss; divss.
    let codes: [(&str, &[u8]); 4] = [
        ("sqrtps", &[0x0f, 0x51, 0xc1]),
        ("divps", &[0x0f, 0x5e, 0xc1]),
        ("sqrtss", &[0xf3, 0x0f, 0x51, 0xc1]),
        ("divss", &[0xf3, 0x0f, 0x5e, 0xc1]),
    ];
    let mut bad = Vec::new();
    for &(x, y) in &pairs {
        let mut host = [x; 4];
        // SAFETY: SSE is baseline on x86_64; the pointers are live locals, unaligned moves.
        unsafe {
            asm!(
                "movdqu xmm1, [{q}]",
                "movdqu xmm0, [{p}]",
                "sqrtps xmm0, xmm1",
                "movdqu [{p}], xmm0",
                "movdqu xmm0, [{p} + 16]",
                "divps xmm0, xmm1",
                "movdqu [{p} + 16], xmm0",
                "movdqu xmm0, [{p} + 32]",
                "sqrtss xmm0, xmm1",
                "movdqu [{p} + 32], xmm0",
                "movdqu xmm0, [{p} + 48]",
                "divss xmm0, xmm1",
                "movdqu [{p} + 48], xmm0",
                p = in(reg) host.as_mut_ptr(),
                q = in(reg) &y,
                out("xmm0") _,
                out("xmm1") _,
            );
        }
        for (&(op, code), &want) in codes.iter().zip(&host) {
            let got = interp_one(code, x, y);
            if got != want && bad.len() < 16 {
                bad.push(format!(
                    "{op} x {x:032x} y {y:032x}: interp {got:032x} host {want:032x}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The interpreter's xmm0 after one instruction (`code`) with xmm0 = x, xmm1 = y.
#[cfg(target_arch = "x86_64")]
fn interp_one(code: &[u8], x: u128, y: u128) -> u128 {
    use iced_x86::{Decoder, DecoderOptions};
    use runtime::interp_api::step_instr;
    use runtime::{CPU, Context, Memory};
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 16),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.cpu64.xmm[0] = x;
    ctx.cpu64.xmm[1] = y;
    let ins = Decoder::with_ip(32, code, 0x1000, DecoderOptions::NONE).decode();
    step_instr(&mut ctx, &ins);
    ctx.cpu64.xmm[0]
}

// ---- Group 2: the rest of x87.

/// fcomi, fucomi, fcomip, fucomip on the stack as entered (0-3 deep: st[7] past the end) and on
/// loaded specials (NaN: unordered), the flags read by setcc and a branch.
fn comi_cases() -> Vec<(String, Asm)> {
    let mut v = Vec::new();
    for (n, k) in [("fcomi", 0u8), ("fucomi", 1), ("fcomip", 2), ("fucomip", 3)] {
        v.push(case(&format!("{n} as entered"), move |a| {
            match k {
                0 => a.fcomi(st0, st1)?,
                1 => a.fucomi(st0, st2)?,
                2 => a.fcomip(st0, st1)?,
                _ => a.fucomip(st0, st3)?,
            }
            a.setb(al)?;
            a.sete(ah)?;
            a.setp(cl)?;
            a.ret()
        }));
        v.push(case(&format!("{n} of specials"), move |a| {
            put64(a)?;
            for j in 0..8u32 {
                a.fld(qword_ptr(edi + 0x80 + 8 * ((j + 3) % 8)))?;
                a.fld(qword_ptr(edi + 0x80 + 8 * j))?;
                match k {
                    0 => a.fcomi(st0, st1)?,
                    1 => a.fucomi(st0, st1)?,
                    2 => a.fcomip(st0, st1)?,
                    _ => a.fucomip(st0, st1)?,
                }
                a.pushfd()?;
                a.pop(eax)?;
                a.mov(dword_ptr(edi + 4 * j), eax)?;
                a.fstp(st0)?;
                if k < 2 {
                    a.fstp(st0)?;
                }
            }
            a.ret()
        }));
    }
    v.push(case("fcomip then ja/jp", |a| {
        let mut above = a.create_label();
        let mut done = a.create_label();
        a.fld(qword_ptr(esi + 0x88))?;
        a.fld(qword_ptr(esi + 0x80))?;
        a.fcomip(st0, st1)?;
        a.jp(done)?;
        a.ja(above)?;
        a.mov(ecx, 3)?;
        a.jmp(done)?;
        a.set_label(&mut above)?;
        a.mov(ecx, 4)?;
        a.set_label(&mut done)?;
        a.fstp(st0)?;
        a.ret()
    }));
    v
}

#[test]
fn tc_simd_fcomi() {
    let v = comi_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check_hooked(
        "tc_simd_fcomi",
        v,
        16,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.flags = runtime::Flags::from_bits_retain(runtime::Flags::FIXED_1);
            },
            ..Hooks::none()
        },
    );
}

/// Every fcmovcc under flags from sahf (the data's bytes: CF, PF, ZF, SF in combination) and
/// from fucomi, st(i) within the stack and past its end.
fn cmov_cases() -> Vec<(String, Asm)> {
    let mut v = Vec::new();
    for k in 0..8u8 {
        v.push(case(&format!("fcmov {k} after sahf"), move |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            for j in 0..4u32 {
                a.mov(ah, byte_ptr(esi + 4 * j + 1))?;
                a.sahf()?;
                match k {
                    0 => a.fcmovb(st0, st1)?,
                    1 => a.fcmovnb(st0, st1)?,
                    2 => a.fcmove(st0, st1)?,
                    3 => a.fcmovne(st0, st1)?,
                    4 => a.fcmovbe(st0, st2)?,
                    5 => a.fcmovnbe(st0, st2)?,
                    6 => a.fcmovu(st0, st3)?,
                    _ => a.fcmovnu(st0, st7)?,
                }
                a.fst(qword_ptr(edi + 8 * j))?;
                a.fxch(st0, st1)?;
            }
            a.ret()
        }));
    }
    v.push(case("fucomi then fcmovnbe (max) and fcmovu", |a| {
        a.fld(qword_ptr(esi + 0x80))?;
        a.fld(qword_ptr(esi + 0x90))?;
        a.fucomi(st0, st1)?;
        a.fcmovnbe(st0, st1)?;
        a.fcmovu(st0, st1)?;
        a.fstp(qword_ptr(edi))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    }));
    v
}

#[test]
fn tc_simd_fcmov() {
    run("tc_simd_fcmov", cmov_cases(), 16);
}

/// fninit (the stack as entered, then pushes after it), ffree st(0) with and without the
/// fincstp that completes the idiom, ffree st(i) (nothing), fisttp to m16/m32/m64 under every
/// RC (the harness varies it) of DVALS (halves, int16/int32 edges, infinities, 1e300).
fn misc_cases() -> Vec<(String, Asm)> {
    vec![
        case("fninit as entered", |a| {
            a.fninit()?;
            a.fnstsw(ax)?;
            a.fnstcw(word_ptr(edi))?;
            a.ret()
        }),
        case("fninit then pushes", |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fninit()?;
            a.fld1()?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.fadd_2(st0, st1)?;
            a.fistp(dword_ptr(edi))?;
            a.fnstsw(word_ptr(edi + 4))?;
            a.ret()
        }),
        case("ffree st(0); fincstp", |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.ffree(st0)?;
            a.fincstp()?;
            a.fstp(qword_ptr(edi))?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        case("ffree st(2)", |a| {
            a.ffree(st2)?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        case("fisttp m16, m32, m64", |a| {
            for j in 0..8u32 {
                a.fld(qword_ptr(esi + 0x80 + 8 * j))?;
                a.fld(st0)?;
                a.fld(st0)?;
                a.fisttp(word_ptr(edi + 2 * j))?;
                a.fisttp(dword_ptr(edi + 0x10 + 4 * j))?;
                a.fisttp(qword_ptr(edi + 0x30 + 8 * j))?;
            }
            a.fnstcw(word_ptr(edi + 0x70))?;
            a.ret()
        }),
        case("fisttp of halves and edges", |a| {
            for (j, v) in [
                0x4004_0000_0000_0000u64,
                0xc004_0000_0000_0000,
                0x40df_ffe0_0000_0000,
                0x40e0_0000_0000_0000,
                0x41df_ffff_ffe0_0000,
                0xc1e0_0000_0010_0000,
                0x43e0_0000_0000_0000,
                0xfff8_0000_0000_0000,
            ]
            .iter()
            .enumerate()
            {
                let at = 0x80 + 8 * j as u32;
                a.mov(dword_ptr(edi + at), *v as u32)?;
                a.mov(dword_ptr(edi + at + 4), (*v >> 32) as u32)?;
                a.fld(qword_ptr(edi + at))?;
                a.fld(st0)?;
                a.fld(st0)?;
                a.fisttp(word_ptr(edi + 2 * j as u32))?;
                a.fisttp(dword_ptr(edi + 0x10 + 4 * j as u32))?;
                a.fisttp(qword_ptr(edi + 0x30 + 8 * j as u32))?;
            }
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_x87_misc() {
    run("tc_simd_x87_misc", misc_cases(), 16);

    // Lone `ffree st(0)` deliberately differs between engines: compiled code pops st(0) (F2,
    // needed by Build's slopevlin), whereas the interpreter marks slot 0 empty without popping
    // (Intel SDM Vol. 2A FFREE). Verify both contracts explicitly across all 16 starting states.
    use crate::tests_tcexec_fns::{assemble, blocks_of, init, interp_until, load, stubs};
    use runtime::{CPU, Context, Memory};
    use std::collections::BTreeSet;
    let body = case("ffree st(0), ffree st(2)", |a| {
        a.ffree(st2)?;
        a.ffree(st0)?;
        a.fnstsw(ax)?;
        a.ret()
    })
    .1;
    let bytes = assemble(&body, CODE, "tc_simd_x87_misc_ffree0");
    let blocks = blocks_of(&bytes, CODE, &[]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let formed = crate::front::tcfn::form(CODE, &refs).unwrap();
    let (region, st) = crate::front::tcfn::lower(&formed);
    assert_eq!(st.fallbacks, 0);
    let ll = crate::llvm::module_tc(&[&region], &|_| None);
    let Some(m) = load(
        &ll,
        &stubs(&BTreeSet::new()),
        "tc_simd_x87_misc_ffree0",
        &[CODE],
    ) else {
        return;
    };
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[CODE as usize..CODE as usize + bytes.len()].copy_from_slice(&bytes);
    for k in 0..16 {
        // Compiled path (F2): `ffree st(0)` pops once.
        init(&mut ctx, k);
        let init_top = ctx.cpu.fpu.st_top;
        let init_cc = ctx.cpu.fpu.cc;
        runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0]);
        let want_compiled_top = (init_top + 1).min(8);
        assert_eq!(ctx.cpu.fpu.st_top, want_compiled_top, "compiled run {k}");
        assert_eq!(
            ctx.cpu.regs.eax as u16,
            init_cc | (((want_compiled_top & 7) as u16) << 11),
            "compiled fnstsw run {k}"
        );

        // Interpreter path (Intel SDM): `ffree st(0)` keeps TOP and marks slot 0 empty.
        init(&mut ctx, k);
        interp_until(&mut ctx, CODE, 100, None).unwrap();
        let want_interp_top = (init_top & 7) as u16;
        assert_eq!(
            ctx.cpu.regs.eax as u16,
            init_cc | (want_interp_top << 11),
            "interp fnstsw run {k}"
        );
        assert_eq!(
            (ctx.cpu.fpu.tag_word() >> (2 * want_interp_top)) & 3,
            3,
            "interp slot 0 empty run {k}"
        );
    }
}

/// fxsave of the state as entered (the x87 stack, xmm0-7, MMX), then changes and fxrstor back,
/// with xmm values the front end held across both.
fn fx_cases() -> Vec<(String, Asm)> {
    vec![
        case("fxsave", |a| {
            a.addps(xmm1, xmm2)?;
            a.fld1()?;
            a.fxsave(ptr(esi))?;
            a.ret()
        }),
        case("fxsave, change, fxrstor", |a| {
            a.movups(xmm3, xmm0)?;
            a.fxsave(ptr(esi))?;
            a.addps(xmm0, xmm1)?;
            a.movaps(xmm2, xmm0)?;
            a.fld1()?;
            a.fldz()?;
            a.fxrstor(ptr(esi))?;
            a.addps(xmm3, xmm0)?;
            a.movups(xmmword_ptr(esi + 0x1f0), xmm2)?;
            a.fnstsw(ax)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_fxsave() {
    run("tc_simd_fxsave", fx_cases(), 16);
}

/// Functions with both x87 and XMM code keep the XMM registers in locals of their own (llvm.rs
/// `tc_base`): values live across a call whose callee reads and writes the registers, across
/// a loop's back edge, in x87 windows whose outlined copies use them (the sixteen states'
/// control words and stack depths take both copies), and NaN payloads and signed zeros through
/// all of them.
fn mixed_cases() -> Vec<Fun> {
    let callee = CODE as u64 + SPAN as u64;
    let specials = |a: &mut CodeAssembler| -> Result<(), IcedError> {
        for (k, v) in SPECIAL32.iter().enumerate() {
            a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *v)?;
        }
        Ok(())
    };
    vec![
        fun(
            "xmm live across a call that changes them",
            Box::new(move |a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.addps(xmm0, xmmword_ptr(esi + 16))?;
                a.movaps(xmm4, xmm0)?;
                a.fld(dword_ptr(esi))?;
                a.call(callee)?;
                a.fstp(dword_ptr(edi + 0x20))?;
                a.addps(xmm1, xmm0)?;
                a.mulps(xmm4, xmm6)?;
                a.movups(xmmword_ptr(edi), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm4)?;
                a.ret()
            }),
            vec![Box::new(|a| {
                a.mulps(xmm0, xmm0)?;
                a.shufps(xmm1, xmm0, 0x1b)?;
                a.xorps(xmm6, xmm6)?;
                a.subps(xmm6, xmm1)?;
                a.fadd_2(st0, st0)?;
                a.ret()
            })],
        ),
        fun(
            "a loop of scalar and packed sums with x87 and a call",
            Box::new(move |a| {
                let mut top = a.create_label();
                a.mov(ecx, 5)?;
                a.fldz()?;
                a.set_label(&mut top)?;
                a.movss(xmm2, dword_ptr(esi + ecx * 4))?;
                a.mulss(xmm2, xmm0)?;
                a.addss(xmm1, xmm2)?;
                a.addps(xmm3, xmm2)?;
                a.fadd(dword_ptr(esi + ecx * 4 + 4))?;
                a.call(callee + 2 * SPAN as u64)?;
                a.unpcklps(xmm5, xmm1)?;
                a.dec(ecx)?;
                a.jnz(top)?;
                a.fstp(qword_ptr(edi + 0x30))?;
                a.movups(xmmword_ptr(edi), xmm5)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm3)?;
                a.ret()
            }),
            vec![Box::new(|a| {
                a.movaps(xmm7, xmm1)?;
                a.addss(xmm5, xmm7)?;
                a.ret()
            })],
        ),
        fun(
            "x87 windows that use xmm registers, then a call",
            Box::new(move |a| {
                a.fld(dword_ptr(esi + 4))?;
                a.movss(xmm0, dword_ptr(esi + 8))?;
                a.fmul(dword_ptr(esi + 12))?;
                a.addss(xmm0, xmm1)?;
                a.cvtss2sd(xmm2, xmm0)?;
                a.fadd(qword_ptr(esi + 0x80))?;
                a.addsd(xmm2, xmm3)?;
                a.fstp(qword_ptr(edi))?;
                a.movsd_2(qword_ptr(edi + 8), xmm2)?;
                a.call(callee + 4 * SPAN as u64)?;
                a.fld(qword_ptr(edi))?;
                a.mulsd(xmm2, xmm4)?;
                a.fsqrt()?;
                a.sqrtss(xmm0, xmm0)?;
                a.fstp(dword_ptr(edi + 0x10))?;
                a.movups(xmmword_ptr(edi + 0x20), xmm0)?;
                a.movups(xmmword_ptr(edi + 0x30), xmm2)?;
                a.ret()
            }),
            vec![Box::new(|a| {
                a.addps(xmm4, xmm0)?;
                a.movaps(xmm0, xmm2)?;
                a.ret()
            })],
        ),
        fun(
            "NaN payloads and signed zeros across x87 code and a call",
            Box::new(move |a| {
                specials(a)?;
                a.movups(xmm0, xmmword_ptr(edi + 0x40))?;
                a.movups(xmm1, xmmword_ptr(edi + 0x50))?;
                a.fld(dword_ptr(esi + 4))?;
                a.addps(xmm0, xmm1)?;
                a.movaps(xmm2, xmm1)?;
                a.mulps(xmm2, xmm0)?;
                a.fadd(dword_ptr(esi + 8))?;
                a.call(callee + 6 * SPAN as u64)?;
                a.subps(xmm1, xmm0)?;
                a.minps(xmm3, xmm2)?;
                a.maxss(xmm2, xmm1)?;
                a.fstp(dword_ptr(edi + 0x30))?;
                a.movups(xmmword_ptr(edi), xmm0)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x20), xmm2)?;
                a.ret()
            }),
            vec![Box::new(|a| {
                a.xorps(xmm3, xmm3)?;
                a.subps(xmm3, xmm0)?;
                a.addps(xmm0, xmm2)?;
                a.ret()
            })],
        ),
    ]
}

#[test]
fn tc_mixed_xmm_locals() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        check_target(
            "tc_mixed_xmm_locals",
            mixed_cases(),
            16,
            &Hooks::none(),
            native,
            |ll| {
                // The registers' own allocation, never passed to a call; an outlined window
                // that uses them gets the CPU's.
                assert!(ll.contains("%vx = alloca [128 x i8]"));
                assert!(
                    !ll.lines()
                        .any(|s| s.contains("call ") && s.contains("ptr %vx"))
                );
            },
        );
    }
}

#[test]
fn tc_xmm_paths() {
    for (join, enter, looped) in [
        (false, 0, false),
        (false, 1, false),
        (false, 2, false),
        (true, 0, false),
        (false, 0, true),
    ] {
        let mut f = fun(
            "x87 fallback call changes XMM registers",
            Box::new(move |a| {
                let mut sse = a.create_label();
                let mut done = a.create_label();
                a.fldz()?;
                a.test(ebx, 1)?;
                a.jz(sse)?;
                a.call((CODE + SPAN) as u64)?;
                if join {
                    a.jmp(done)?;
                } else {
                    a.fstp(dword_ptr(edi))?;
                    a.ret()?;
                }
                a.set_label(&mut sse)?;
                let mut again = a.create_label();
                if looped {
                    a.mov(ecx, 3)?;
                    a.set_label(&mut again)?;
                }
                a.fld1()?;
                a.movaps(xmm2, xmm0)?;
                a.fstp(dword_ptr(edi + 8))?;
                a.movaps(xmm3, xmm2)?;
                if looped {
                    a.dec(ecx)?;
                    a.jnz(again)?;
                }
                a.set_label(&mut done)?;
                a.fstp(dword_ptr(edi))?;
                a.ret()
            }),
            vec![Box::new(|a| {
                a.movaps(xmm2, xmm1)?;
                a.ret()
            })],
        );
        f.enter = enter;
        for native in [false, cfg!(target_arch = "x86_64")] {
            check_target(
                "tc_xmm_paths",
                std::slice::from_ref(&f),
                16,
                &Hooks::none(),
                native,
                |ll| {
                    let block = |k: usize| {
                        let (_, s) = ll.split_once(&format!("\nb{k}:\n")).unwrap();
                        s.split_once(&format!("\nb{}:\n", k + 1)).unwrap().0
                    };
                    // The call, and what follows its return.
                    let (call, after) = (block(1), block(2));
                    assert!(call.contains("call i32 @tcc_"), "{call}");
                    // Neither reads a register: only the way to a join that stores them
                    // loads any.
                    assert!(!call.contains("ptr %xmmb"), "{call}");
                    assert_eq!(after.contains("ptr %xmmb"), join, "{after}");
                },
            );
        }
    }
}

/// Only what a function changed goes to the CPU's registers, and only what it reads comes
/// back, where it reads it.
#[test]
fn tc_vec_edges() {
    let f = fun(
        "one register changed before a call, another read after it on one path",
        Box::new(|a| {
            let mut skip = a.create_label();
            a.movss(xmm1, dword_ptr(esi))?;
            a.call((CODE + SPAN) as u64)?;
            a.test(ebx, 1)?;
            a.jz(skip)?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.set_label(&mut skip)?;
            a.ret()
        }),
        vec![Box::new(|a| {
            a.addps(xmm0, xmm1)?;
            a.ret()
        })],
    );
    check_target(
        "tc_vec_edges",
        std::slice::from_ref(&f),
        16,
        &Hooks::none(),
        false,
        |ll| {
            let f = ll.split("\ndefine ").nth(1).unwrap();
            let cpu = |s: &str| s.matches("i8, ptr %xmmb, i64").count();
            // The prologue has only the block's address; xmm1 (movss clears it whole) is
            // stored before the call, and xmm0 loaded by the block that stores it to memory.
            let (entry, body) = f.split_once("\nb0:").unwrap();
            assert_eq!(cpu(entry), 0, "{entry}");
            assert_eq!(cpu(body), 2, "{body}");
            let read = body
                .split_once("\nb2:")
                .unwrap()
                .1
                .split_once("\nb3:")
                .unwrap()
                .0;
            assert_eq!(cpu(read), 1, "{read}");
            assert!(read.contains("load <4 x float>"), "{read}");
        },
    );
}

/// The next of xorshift64 `s`, its top bits.
pub(crate) fn vec_next(s: &mut u64) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    (*s >> 20) as u32
}

/// `n` random moves and integer operations on parts of xmm0-4 and memory at esi and edi.
pub(crate) fn vec_ops(a: &mut CodeAssembler, s: &mut u64, n: u32) -> Result<(), IcedError> {
    let regs = [xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7];
    for _ in 0..n {
        let (d, k) = (vec_next(s) % 4, vec_next(s) % 5);
        let (x, y) = (regs[d as usize], regs[k as usize]);
        let (from, to) = (esi + 4 * (vec_next(s) % 8), edi + 4 * (vec_next(s) % 40));
        match vec_next(s) % 20 {
            0 => a.movss(x, dword_ptr(from))?,
            1 => a.movss(x, y)?,
            2 => a.movss(dword_ptr(to), x)?,
            3 => a.movups(x, xmmword_ptr(from))?,
            4 => a.movups(xmmword_ptr(to), y)?,
            5 => a.movaps(x, y)?,
            6 => a.paddd(x, y)?,
            7 => a.pxor(x, y)?,
            8 => a.movlps(x, qword_ptr(from))?,
            9 => a.movhps(x, qword_ptr(from))?,
            10 => a.movlps(qword_ptr(to), y)?,
            11 => a.movhps(qword_ptr(to), y)?,
            12 => a.shufps(x, y, vec_next(s) & 0xff)?,
            13 => a.movsd_2(x, y)?,
            14 => a.andps(x, y)?,
            15 => a.movd(x, eax)?,
            16 => a.movd(eax, y)?,
            17 => a.unpcklps(x, y)?,
            18 => {
                a.comisd(x, y)?;
                a.setb(al)?
            }
            _ => a.xorps(x, x)?,
        }
    }
    Ok(())
}

/// Two functions that write and read registers in parts, the first over branches, loops and
/// calls of the second at `callee` (moves and integer operations: a NaN's bits would be
/// anyone's). Each seventh callee touches no register.
pub(crate) fn vec_flow_case(i: u32, callee: u32) -> [Asm; 2] {
    use crate::tests_tcexec_fns::b;
    let callee = callee as u64;
    [
        b(move |a| {
            let mut s = 0x9e37_79b9_7f4a_7c15 ^ (i as u64 + 1) << 32;
            let mut n = |m| vec_next(&mut s) % m;
            let shape = n(8);
            let counts: [u32; 6] = std::array::from_fn(|_| n(5));
            let [mut top, mut other, mut join, mut out] = std::array::from_fn(|_| a.create_label());
            vec_ops(a, &mut s, counts[0])?;
            a.mov(ecx, 3)?;
            a.set_label(&mut top)?;
            vec_ops(a, &mut s, counts[1])?;
            a.test(ebx, 1 << (i % 5))?;
            a.jz(other)?;
            vec_ops(a, &mut s, counts[2])?;
            if shape & 1 != 0 {
                a.call(callee)?;
            }
            vec_ops(a, &mut s, counts[3])?;
            a.jmp(join)?;
            a.set_label(&mut other)?;
            vec_ops(a, &mut s, counts[4])?;
            if shape & 2 != 0 {
                a.call(callee)?;
            }
            a.test(edx, 2)?;
            a.jz(out)?;
            a.set_label(&mut join)?;
            vec_ops(a, &mut s, counts[5])?;
            if shape & 4 != 0 {
                a.dec(ecx)?;
                a.jnz(top)?;
            }
            a.set_label(&mut out)?;
            a.ret()
        }),
        b(move |a| {
            let mut s = 0x1234_5678_9abc_def1 ^ (i as u64 + 1) << 32;
            if i % 7 == 6 {
                a.add(edx, 3)?;
                return a.ret();
            }
            a.push(eax)?;
            let n = 1 + vec_next(&mut s) % 4;
            vec_ops(a, &mut s, n)?;
            a.pop(eax)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_vec_flow() {
    let cases: Vec<Fun> = (0..160u32)
        .map(|i| {
            let [f, callee] = vec_flow_case(i, CODE + (2 * i + 1) * SPAN);
            fun(&format!("parts of registers, {i}"), f, vec![callee])
        })
        .collect();
    for native in [false, cfg!(target_arch = "x86_64")] {
        check_target("tc_vec_flow", &cases, 32, &Hooks::none(), native, |_| {});
    }
}

/// Singles at the conversions' edges: ties (to even), the largest below 2^31, 2^31, -2^31
/// (itself the integer indefinite), just below it, the largest with a fraction, NaNs,
/// infinities, a denormal, -0.
const CVT32: [u32; 24] = [
    0x3f00_0000, // 0.5
    0xbf00_0000, // -0.5
    0x3fc0_0000, // 1.5
    0x4020_0000, // 2.5
    0xc020_0000, // -2.5
    0x4060_0000, // 3.5
    0x3eff_ffff, // just below 0.5
    0x3f00_0001, // just above 0.5
    0x4eff_ffff, // 2^31 - 128
    0x4f00_0000, // 2^31
    0xcf00_0000, // -2^31
    0xcf00_0001, // -2^31 - 256
    0x4aff_ffff, // 8388607.5
    0x4b7f_ffff, // 16777215
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0x7f80_0005,
    0xffc0_0002,
    0x0000_0001,
    0x8000_0000,
    0x5f00_0000, // 2^63
    0xc0a0_0000, // -5
    0x42f6_e979, // 123.456
];

/// cvtss2si, cvttss2si, cvtps2dq, cvttps2dq, cvtps2pi, cvttps2pi over CVT32 (the harness's
/// own singles in the registers besides).
fn cvt_cases() -> Vec<Fun> {
    let put = |a: &mut CodeAssembler| -> Result<(), IcedError> {
        for (k, v) in CVT32.iter().enumerate() {
            a.mov(dword_ptr(edi + 4 * k as u32), *v)?;
        }
        Ok(())
    };
    let mut v = Vec::new();
    for near in [true, false] {
        v.push(fun(
            if near { "cvtss2si" } else { "cvttss2si" },
            Box::new(move |a| {
                put(a)?;
                for k in 0..CVT32.len() as u32 {
                    let m = dword_ptr(edi + 4 * k);
                    if near {
                        a.cvtss2si(eax, m)?;
                    } else {
                        a.cvttss2si(eax, m)?;
                    }
                    a.mov(dword_ptr(edi + 0x80 + 4 * k), eax)?;
                }
                if near {
                    a.cvtss2si(ebx, xmm3)?;
                    a.cvtss2si(edx, xmm5)?;
                } else {
                    a.cvttss2si(ebx, xmm3)?;
                    a.cvttss2si(edx, xmm5)?;
                }
                a.ret()
            }),
            vec![],
        ));
        v.push(fun(
            if near { "cvtps2dq" } else { "cvttps2dq" },
            Box::new(move |a| {
                put(a)?;
                for k in 0..CVT32.len() as u32 / 4 {
                    let m = xmmword_ptr(edi + 16 * k);
                    if near {
                        a.cvtps2dq(xmm0, m)?;
                    } else {
                        a.cvttps2dq(xmm0, m)?;
                    }
                    a.movups(xmmword_ptr(edi + 0x80 + 16 * k), xmm0)?;
                }
                if near {
                    a.cvtps2dq(xmm1, xmm2)?;
                    a.cvtps2dq(xmm4, xmm4)?;
                } else {
                    a.cvttps2dq(xmm1, xmm2)?;
                    a.cvttps2dq(xmm4, xmm4)?;
                }
                a.ret()
            }),
            vec![],
        ));
        v.push(fun(
            if near { "cvtps2pi" } else { "cvttps2pi" },
            Box::new(move |a| {
                put(a)?;
                for k in 0..CVT32.len() as u32 / 2 {
                    let m = qword_ptr(edi + 8 * k);
                    if near {
                        a.cvtps2pi(mm0, m)?;
                    } else {
                        a.cvttps2pi(mm0, m)?;
                    }
                    a.movq(qword_ptr(edi + 0x80 + 8 * k), mm0)?;
                }
                if near {
                    a.cvtps2pi(mm1, xmm6)?;
                } else {
                    a.cvttps2pi(mm1, xmm6)?;
                }
                a.ret()
            }),
            vec![],
        ));
    }
    v
}

#[test]
fn tc_simd_cvt_native() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        check_target(
            "tc_simd_cvt_native",
            cvt_cases(),
            16,
            &Hooks::none(),
            native,
            |ll| {
                // The instructions themselves on x86-64; no libm rounding call either way
                // there.
                assert_eq!(ll.contains("call i32 @llvm.x86.sse.cvtss2si("), native);
                assert_eq!(ll.contains("call i32 @llvm.x86.sse.cvttss2si("), native);
                assert_eq!(ll.contains("@llvm.roundeven.f32(float %"), !native);
                // The packed forms: the instructions on x86-64, four lanes of the same
                // steps elsewhere.
                assert_eq!(ll.contains("@llvm.x86.sse2.cvtps2dq(<4 x float> %"), native);
                assert_eq!(
                    ll.contains("@llvm.x86.sse2.cvttps2dq(<4 x float> %"),
                    native
                );
                assert_eq!(ll.contains("@llvm.roundeven.v4f32(<4 x float> %"), !native);
                // No detour through doubles for a single, and one compare for the range.
                assert!(
                    !ll.contains("@llvm.roundeven.f64(double %") && !ll.contains("<4 x double>")
                );
                assert_eq!(ll.contains("fcmp olt <4 x float> %"), !native);
            },
        );
    }
}

/// pand, por, pxor, pandn, paddd, psubd and the ps and pd forms of the first four as whole
/// registers (ir::Packed::And ..): xmm and mm, register and memory sources, a register with
/// itself (which stays on the lanes), results feeding one another and single lanes.
fn bits_cases() -> Vec<(String, Asm)> {
    vec![
        case("andps andnps orps xorps", |a| {
            a.andps(xmm0, xmm1)?;
            a.andnps(xmm1, xmm2)?;
            a.orps(xmm2, xmmword_ptr(esi))?;
            a.xorps(xmm3, xmmword_ptr(esi + 16))?;
            a.xorps(xmm4, xmm4)?;
            a.andnps(xmm5, xmm5)?;
            a.orps(xmm6, xmm6)?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.ret()
        }),
        case("andpd andnpd orpd xorpd", |a| {
            a.andpd(xmm0, xmmword_ptr(esi + 0x80))?;
            a.andnpd(xmm1, xmm0)?;
            a.orpd(xmm2, xmm1)?;
            a.xorpd(xmm3, xmm2)?;
            a.movupd(xmmword_ptr(edi + 16), xmm3)?;
            a.ret()
        }),
        case("pand pandn por pxor paddd psubd xmm", |a| {
            a.pand(xmm0, xmm1)?;
            a.pandn(xmm1, xmmword_ptr(esi))?;
            a.por(xmm2, xmm0)?;
            a.pxor(xmm3, xmm1)?;
            a.paddd(xmm4, xmm3)?;
            a.psubd(xmm5, xmmword_ptr(esi + 0x20))?;
            a.paddd(xmm6, xmm6)?;
            a.psubd(xmm7, xmm7)?;
            a.movdqu(xmmword_ptr(edi + 0x20), xmm4)?;
            a.ret()
        }),
        case("pand pandn por pxor paddd psubd mm", |a| {
            a.pand(mm0, mm1)?;
            a.pandn(mm1, qword_ptr(esi))?;
            a.por(mm2, mm0)?;
            a.pxor(mm3, mm1)?;
            a.paddd(mm4, mm3)?;
            a.psubd(mm5, qword_ptr(esi + 8))?;
            a.pxor(mm6, mm6)?;
            a.movq(qword_ptr(edi + 0x30), mm4)?;
            a.ret()
        }),
        // The sign mask and a single lane taken from the result: abs and negate as SSE
        // code writes them, around arithmetic.
        case("masks around arithmetic and single lanes", |a| {
            a.mov(dword_ptr(edi + 0x40), 0x7fff_ffffu32)?;
            a.mov(dword_ptr(edi + 0x44), 0x8000_0000u32)?;
            a.mov(dword_ptr(edi + 0x48), 0x7fff_ffffu32)?;
            a.mov(dword_ptr(edi + 0x4c), 0xffff_ffffu32)?;
            a.mulps(xmm0, xmm1)?;
            a.andps(xmm0, xmmword_ptr(edi + 0x40))?;
            a.addps(xmm0, xmm2)?;
            a.xorps(xmm3, xmm0)?;
            a.movss(dword_ptr(edi + 0x50), xmm3)?;
            a.movd(eax, xmm0)?;
            a.andnps(xmm2, xmm3)?;
            a.subps(xmm2, xmm0)?;
            a.movups(xmmword_ptr(edi + 0x60), xmm2)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_packed_bits() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = bits_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target("tc_simd_packed_bits", v, 16, &Hooks::none(), native, |ll| {
            for op in ["and", "or", "xor", "add", "sub"] {
                assert!(ll.contains(&format!(" = {op} <4 x i32> ")), "{op}");
                assert!(ll.contains(&format!(" = {op} <2 x i32> ")), "{op} mm");
            }
        });
    }
}

/// cmpps (all eight predicates), minps, maxps and cvtdq2ps as whole registers
/// (ir::Packed::CmpPs ..), over SPECIAL32 (NaNs of both kinds and signs, -0 against +0,
/// infinities, a denormal) and the harness's own registers: register and memory sources, a
/// register with itself, the scalar forms beside them.
fn cmp_min_cases() -> Vec<(String, Asm)> {
    fn put(a: &mut CodeAssembler) -> Result<(), IcedError> {
        for (k, v) in SPECIAL32.iter().enumerate() {
            a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *v)?;
        }
        // +0 and -0 lane against lane, both ways; a NaN against a number, both ways.
        for (k, v) in [0u32, 0x8000_0000, 0x7fc0_0001, 0x3f80_0000]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x60 + 4 * k as u32), *v)?;
        }
        for (k, v) in [0x8000_0000u32, 0, 0x4000_0000, 0xffc0_0003]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x70 + 4 * k as u32), *v)?;
        }
        Ok(())
    }
    let mut v = Vec::new();
    for p in 0..8i32 {
        v.push(case(&format!("cmpps {p}"), move |a| {
            put(a)?;
            a.movups(xmm0, xmmword_ptr(edi + 0x40))?;
            a.movups(xmm1, xmmword_ptr(edi + 0x50))?;
            a.movups(xmm4, xmmword_ptr(edi + 0x60))?;
            a.cmpps(xmm0, xmm1, p)?;
            a.cmpps(xmm1, xmmword_ptr(edi + 0x40), p)?;
            a.cmpps(xmm4, xmmword_ptr(edi + 0x70), p)?;
            a.cmpps(xmm2, xmm3, p)?;
            a.cmpps(xmm5, xmm5, p)?;
            a.cmpss(xmm6, xmm7, p)?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.movups(xmmword_ptr(edi + 0x10), xmm4)?;
            a.ret()
        }));
    }
    for min in [true, false] {
        v.push(case(if min { "minps" } else { "maxps" }, move |a| {
            put(a)?;
            let op = |a: &mut CodeAssembler, x, y| if min { a.minps(x, y) } else { a.maxps(x, y) };
            a.movups(xmm0, xmmword_ptr(edi + 0x40))?;
            a.movups(xmm1, xmmword_ptr(edi + 0x50))?;
            a.movups(xmm4, xmmword_ptr(edi + 0x60))?;
            a.movups(xmm5, xmmword_ptr(edi + 0x70))?;
            a.movaps(xmm6, xmm5)?;
            op(a, xmm0, xmm1)?;
            op(a, xmm1, xmm0)?;
            op(a, xmm5, xmm4)?;
            op(a, xmm4, xmm6)?;
            op(a, xmm2, xmm3)?;
            op(a, xmm7, xmm7)?;
            if min {
                a.minps(xmm3, xmmword_ptr(edi + 0x40))?;
                a.minss(xmm2, xmm6)?;
            } else {
                a.maxps(xmm3, xmmword_ptr(edi + 0x40))?;
                a.maxss(xmm2, xmm6)?;
            }
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.movups(xmmword_ptr(edi + 0x10), xmm4)?;
            a.movups(xmmword_ptr(edi + 0x20), xmm5)?;
            a.ret()
        }));
    }
    v.push(case("cvtdq2ps", |a| {
        for (k, v) in [0x7fff_ffffu32, 0x8000_0000, 0x0100_0001, 0xfeff_ffff]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *v)?;
        }
        // Ties at 2^24 + 1 and 2^25 + 3, a negative one, 2^31 - 65.
        for (k, v) in [0x0100_0001u32, 0x0200_0003, 0xfeff_ffff, 0x7fff_ffbf]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x50 + 4 * k as u32), *v)?;
        }
        a.cvtdq2ps(xmm0, xmmword_ptr(edi + 0x40))?;
        a.cvtdq2ps(xmm1, xmmword_ptr(edi + 0x50))?;
        a.cvtdq2ps(xmm2, xmm3)?;
        a.cvtdq2ps(xmm4, xmm4)?;
        a.movups(xmmword_ptr(edi), xmm0)?;
        a.movups(xmmword_ptr(edi + 0x10), xmm1)?;
        a.ret()
    }));
    v
}

#[test]
fn tc_simd_packed_cmp_min() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = cmp_min_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target(
            "tc_simd_packed_cmp_min",
            v,
            16,
            &Hooks::none(),
            native,
            |ll| {
                for c in ["oeq", "olt", "ole", "uno", "une", "uge", "ugt", "ord"] {
                    assert!(ll.contains(&format!(" = fcmp {c} <4 x float> ")), "{c}");
                }
                assert!(ll.contains(" = select <4 x i1> "));
                assert!(ll.contains(" = sitofp <4 x i32> "));
            },
        );
    }
}

/// punpcklbw, punpckhbw, punpcklwd, punpckhwd as one shuffle (ir::Packed::UnpackB, UnpackW):
/// xmm and mm, register and memory sources (the MMX low forms' 32-bit one included), a
/// register with itself, results feeding one another.
fn unpack_cases() -> Vec<(String, Asm)> {
    vec![
        case("punpck bw wd xmm", |a| {
            a.punpcklbw(xmm0, xmm1)?;
            a.punpckhbw(xmm1, xmmword_ptr(esi))?;
            a.punpcklwd(xmm2, xmm0)?;
            a.punpckhwd(xmm3, xmmword_ptr(esi + 0x10))?;
            a.punpcklbw(xmm4, xmm4)?;
            a.punpckhwd(xmm5, xmm5)?;
            a.punpckhbw(xmm6, xmm2)?;
            a.punpcklwd(xmm7, xmm6)?;
            a.movdqu(xmmword_ptr(edi), xmm7)?;
            a.ret()
        }),
        case("punpck bw wd mm", |a| {
            a.punpcklbw(mm0, mm1)?;
            a.punpckhbw(mm1, qword_ptr(esi))?;
            a.punpcklwd(mm2, mm0)?;
            a.punpckhwd(mm3, qword_ptr(esi + 8))?;
            a.punpcklbw(mm4, dword_ptr(esi + 0x10))?;
            a.punpcklwd(mm5, dword_ptr(esi + 0x14))?;
            a.punpckhbw(mm6, mm6)?;
            a.punpcklwd(mm7, mm7)?;
            a.movq(qword_ptr(edi + 0x10), mm2)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_packed_unpack() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = unpack_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target(
            "tc_simd_packed_unpack",
            v,
            16,
            &Hooks::none(),
            native,
            |ll| {
                for t in ["<16 x i8>", "<8 x i16>", "<8 x i8>", "<4 x i16>"] {
                    assert!(ll.contains(&format!(" = shufflevector {t} ")), "{t}");
                }
            },
        );
    }
}

/// pmullw, pmulhw, pmulhuw as whole registers (ir::Packed::MulLW ..): xmm and mm, register
/// and memory sources, a register with itself, and words whose signed and unsigned products
/// differ (0x8000, 0xffff, 0x7fff against each other).
fn mulw_cases() -> Vec<(String, Asm)> {
    fn put(a: &mut CodeAssembler) -> Result<(), IcedError> {
        for (k, v) in [0x8000_7fffu32, 0xffff_8000, 0x7fff_ffff, 0x0001_8001]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *v)?;
        }
        for (k, v) in [0xffff_8000u32, 0x8000_8000, 0x7fff_0002, 0xfffe_ffff]
            .iter()
            .enumerate()
        {
            a.mov(dword_ptr(edi + 0x50 + 4 * k as u32), *v)?;
        }
        Ok(())
    }
    vec![
        case("pmullw pmulhw pmulhuw xmm", |a| {
            put(a)?;
            a.movdqu(xmm0, xmmword_ptr(edi + 0x40))?;
            a.movdqa(xmm1, xmm0)?;
            a.movdqa(xmm2, xmm0)?;
            a.pmullw(xmm0, xmmword_ptr(edi + 0x50))?;
            a.pmulhw(xmm1, xmmword_ptr(edi + 0x50))?;
            a.pmulhuw(xmm2, xmmword_ptr(edi + 0x50))?;
            a.pmullw(xmm3, xmm4)?;
            a.pmulhw(xmm4, xmm5)?;
            a.pmulhuw(xmm5, xmm6)?;
            a.pmullw(xmm6, xmm6)?;
            a.pmulhw(xmm7, xmm7)?;
            a.movdqu(xmmword_ptr(edi), xmm0)?;
            a.movdqu(xmmword_ptr(edi + 0x10), xmm1)?;
            a.movdqu(xmmword_ptr(edi + 0x20), xmm2)?;
            a.ret()
        }),
        case("pmullw pmulhw pmulhuw mm", |a| {
            put(a)?;
            a.movq(mm0, qword_ptr(edi + 0x40))?;
            a.movq(mm1, mm0)?;
            a.movq(mm2, qword_ptr(edi + 0x48))?;
            a.pmullw(mm0, qword_ptr(edi + 0x50))?;
            a.pmulhw(mm1, qword_ptr(edi + 0x58))?;
            a.pmulhuw(mm2, qword_ptr(edi + 0x50))?;
            a.pmullw(mm3, mm4)?;
            a.pmulhw(mm4, mm5)?;
            a.pmulhuw(mm5, mm5)?;
            a.movq(qword_ptr(edi), mm0)?;
            a.movq(qword_ptr(edi + 8), mm1)?;
            a.movq(qword_ptr(edi + 0x10), mm2)?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_simd_packed_mulw() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = mulw_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target("tc_simd_packed_mulw", v, 16, &Hooks::none(), native, |ll| {
            for t in ["<8 x i16>", "<4 x i16>"] {
                assert!(ll.contains(&format!(" = mul {t} ")), "{t}");
                assert!(ll.contains(&format!(" = sext {t} ")), "{t}");
                assert!(ll.contains(&format!(" = zext {t} ")), "{t}");
            }
        });
    }
}

/// rcpps, rsqrtps, rcpss and rsqrtss with the table lookup inline (llvm.rs `rt_f32`): every
/// exponent at which the inline path begins or ends (0, 1, 2, 126 to 128, 252 to 255), both
/// signs, and mantissas at both ends of a table entry and of the table.
fn rt_f32_cases() -> Vec<(String, Asm)> {
    let mut vals = Vec::new();
    for sign in [0u32, 0x8000_0000] {
        for exp in [0u32, 1, 2, 126, 127, 128, 252, 253, 254, 255] {
            for mant in [
                0u32, 0xfff, 0x1000, 0x1fff, 0x2000, 0x40_0000, 0x7f_f000, 0x7f_ffff,
            ] {
                vals.push(sign | exp << 23 | mant);
            }
        }
    }
    let mut v = Vec::new();
    for (n, part) in vals.chunks(16).enumerate() {
        let part = part.to_vec();
        v.push(case(&format!("rcp rsqrt {n}"), move |a| {
            for (k, x) in part.iter().enumerate() {
                a.mov(dword_ptr(edi + 0x40 + 4 * k as u32), *x)?;
            }
            for q in 0..4u32 {
                a.movups(xmm0, xmmword_ptr(edi + 0x40 + 16 * q))?;
                a.rcpps(xmm1, xmm0)?;
                a.rsqrtps(xmm2, xmm0)?;
                a.movups(xmmword_ptr(edi + 0x80 + 16 * q), xmm1)?;
                a.movups(xmmword_ptr(edi + 0xc0 + 16 * q), xmm2)?;
                a.rcpss(xmm3, xmm0)?;
                a.rsqrtss(xmm4, dword_ptr(edi + 0x44 + 16 * q))?;
                a.addps(xmm5, xmm3)?;
                a.xorps(xmm6, xmm4)?;
            }
            a.ret()
        }));
    }
    v
}

#[test]
fn tc_simd_rt_f32_inline() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = rt_f32_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target(
            "tc_simd_rt_f32_inline",
            v,
            16,
            &Hooks::none(),
            native,
            |ll| {
                for t in ["tcir_rcp_tab", "tcir_rsqrt_tab"] {
                    assert!(ll.contains(&format!("@{t} = linkonce_odr hidden")), "{t}");
                }
                assert!(ll.contains("call i32 @tcir_rcpss("));
                assert!(ll.contains("call i32 @tcir_rsqrtss("));
            },
        );
    }
}

/// movlps, movhps, movlpd, movhpd and movsd from memory as one 8-byte load (ir::Op::Load64):
/// the half written and the half kept (zeroed for movsd), a load after a dword store to its
/// address (the stored value forwards, the load stays two dwords), and one after a 16-byte
/// store.
fn load64_cases() -> Vec<(String, Asm)> {
    vec![
        case("load64 halves", |a| {
            for k in 0..8u32 {
                a.mov(
                    dword_ptr(edi + 0x40 + 4 * k),
                    0x3f80_0000u32 + 0x0101_0101 * k,
                )?;
            }
            // A 16-byte store ends the dword stores' forwarding.
            a.movups(xmmword_ptr(edi + 0xb0), xmm7)?;
            a.movups(xmm0, xmmword_ptr(edi + 0x50))?;
            a.movaps(xmm1, xmm0)?;
            a.movaps(xmm2, xmm0)?;
            a.movaps(xmm3, xmm0)?;
            a.movaps(xmm4, xmm0)?;
            a.movlps(xmm0, qword_ptr(edi + 0x40))?;
            a.movhps(xmm1, qword_ptr(edi + 0x44))?;
            a.movlpd(xmm2, qword_ptr(edi + 0x48))?;
            a.movhpd(xmm3, qword_ptr(edi + 0x41))?;
            a.movsd_2(xmm4, qword_ptr(edi + 0x4c))?;
            a.mulps(xmm0, xmm1)?;
            a.addps(xmm2, xmm3)?;
            a.xorps(xmm4, xmm0)?;
            a.movups(xmmword_ptr(edi + 0x80), xmm0)?;
            a.movups(xmmword_ptr(edi + 0x90), xmm2)?;
            a.movups(xmmword_ptr(edi + 0xa0), xmm4)?;
            a.ret()
        }),
        case("movq unaligned and forwarded loads", |a| {
            a.movq(xmm0, qword_ptr(edi + 3))?;
            a.movq(mm0, qword_ptr(edi + 13))?;
            a.mov(dword_ptr(edi + 7), 0x7fc0_1234u32)?;
            a.movq(xmm1, qword_ptr(edi + 3))?;
            a.mov(dword_ptr(edi + 13), 0xffff_1234u32)?;
            a.movq(mm1, qword_ptr(edi + 13))?;
            a.ret()
        }),
        case("load64 after stores", |a| {
            a.mov(eax, 0x1234_5678u32)?;
            a.movd(xmm7, eax)?;
            a.pshufd(xmm7, xmm7, 0x10)?;
            a.movups(xmmword_ptr(edi + 0x40), xmm7)?;
            a.movlps(xmm0, qword_ptr(edi + 0x44))?;
            a.mov(dword_ptr(edi + 0x48), 0x4000_0000u32)?;
            a.movhps(xmm0, qword_ptr(edi + 0x48))?;
            a.movsd_2(xmm1, qword_ptr(edi + 0x44))?;
            a.mov(dword_ptr(edi + 0x60), 0xbf80_0000u32)?;
            a.mov(dword_ptr(edi + 0x64), 0x7fc0_1234u32)?;
            a.movlps(xmm2, qword_ptr(edi + 0x60))?;
            a.movups(xmmword_ptr(edi + 0x80), xmm0)?;
            a.movups(xmmword_ptr(edi + 0x90), xmm1)?;
            a.movups(xmmword_ptr(edi + 0xa0), xmm2)?;
            a.ret()
        }),
    ]
}

/// How many of the lines with `what` are the guest's: not a copy between the CPU's registers
/// and the function's own (llvm_vec.rs `copy`, named `_vec`).
fn guests(ll: &str, what: &str) -> usize {
    ll.lines()
        .filter(|l| l.contains(what) && !l.contains("_vec"))
        .count()
}

#[test]
fn tc_simd_load64() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = load64_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target("tc_simd_load64", v, 16, &Hooks::none(), native, |ll| {
            // Five half-register loads, two MOVQs and one after the 16-byte store.
            assert_eq!(guests(ll, "= load <2 x i32>, ptr"), 8);
        });
    }
}

#[test]
fn tc_simd_store64() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let (name, body) = case("unaligned half-register stores", |a| {
            // A prior dword store must not forward across the qword write.
            a.mov(dword_ptr(edi + 5), 7)?;
            a.movq(qword_ptr(edi + 1), xmm0)?;
            a.mov(eax, dword_ptr(edi + 5))?;
            a.movlps(qword_ptr(edi + 11), xmm1)?;
            a.movhps(qword_ptr(edi + 21), xmm2)?;
            a.movlpd(qword_ptr(edi + 31), xmm3)?;
            a.movhpd(qword_ptr(edi + 41), xmm4)?;
            a.movsd_2(qword_ptr(edi + 51), xmm5)?;
            a.movq(qword_ptr(edi + 61), mm0)?;
            a.movntq(qword_ptr(edi + 72), mm1)?;
            a.ret()
        });
        check_target(
            "tc_simd_store64",
            vec![fun(&name, body, Vec::new())],
            16,
            &Hooks::none(),
            native,
            |ll| assert_eq!(guests(ll, "store <2 x i32> "), 8),
        );
    }
}

fn mmx_native_cases() -> Vec<(String, Asm)> {
    vec![
        case("mmx pmaddwd reg and m64 with min*min wrap", |a| {
            // Put 0x8000 in all 4 words at edi+0x40 to test wrapping overflow pair.
            a.mov(dword_ptr(edi + 0x40), 0x8000_8000u32)?;
            a.mov(dword_ptr(edi + 0x44), 0x8000_8000u32)?;
            a.movq(mm0, qword_ptr(edi + 0x40))?;
            a.pmaddwd(mm0, qword_ptr(edi + 0x40))?;
            a.movq(qword_ptr(edi), mm0)?;
            // General signed word products from harness data.
            a.movq(mm1, qword_ptr(esi))?;
            a.pmaddwd(mm1, qword_ptr(esi + 8))?;
            a.movq(mm2, qword_ptr(esi + 16))?;
            a.pmaddwd(mm2, mm1)?;
            a.movq(qword_ptr(edi + 8), mm1)?;
            a.movq(qword_ptr(edi + 16), mm2)?;
            a.emms()?;
            a.ret()
        }),
        case("pshufw pshuflw pshufhw vector shuffles", |a| {
            a.pshufw(mm0, qword_ptr(esi), 0x1b)?;
            a.pshufw(mm1, mm0, 0xe4)?;
            a.pshufw(mm2, mm0, 0xff)?;
            a.movq(qword_ptr(edi + 0x20), mm0)?;
            a.movq(qword_ptr(edi + 0x28), mm1)?;
            a.movq(qword_ptr(edi + 0x30), mm2)?;
            a.pshuflw(xmm0, xmmword_ptr(esi), 0x1b)?;
            a.pshufhw(xmm1, xmm0, 0xb1)?;
            a.movups(xmmword_ptr(edi + 0x40), xmm0)?;
            a.movups(xmmword_ptr(edi + 0x50), xmm1)?;
            a.emms()?;
            a.ret()
        }),
        case("mmx sprite blend loop", |a| {
            let mut lp = a.create_label();
            a.pxor(mm1, mm1)?;
            a.mov(eax, 0x0080_0080u32)?;
            a.movd(mm3, eax)?;
            a.punpckldq(mm3, mm3)?;
            a.mov(eax, 0x00ff_00ffu32)?;
            a.movd(mm4, eax)?;
            a.punpckldq(mm4, mm4)?;
            a.mov(eax, 0x00c0_0080u32)?;
            a.movd(mm5, eax)?;
            a.punpckldq(mm5, mm5)?;
            a.xor(ecx, ecx)?;
            a.set_label(&mut lp)?;
            a.mov(eax, dword_ptr(esi + ecx * 4))?;
            a.mov(edx, dword_ptr(esi + ecx * 4 + 16))?;
            a.movd(mm0, eax)?;
            a.punpcklbw(mm0, mm1)?;
            a.movq(mm2, mm0)?;
            a.punpckhwd(mm2, mm0)?;
            a.movq(mm6, mm2)?;
            a.punpckhdq(mm6, mm2)?;
            a.movq(mm2, mm6)?;
            a.pmullw(mm0, mm5)?;
            a.paddw(mm0, mm3)?;
            a.psrlw(mm0, 8)?;
            a.pmullw(mm0, mm2)?;
            a.movq(mm6, mm4)?;
            a.psubw(mm6, mm2)?;
            a.movd(mm2, edx)?;
            a.punpcklbw(mm2, mm1)?;
            a.pmullw(mm2, mm6)?;
            a.paddw(mm2, mm0)?;
            a.paddw(mm2, mm3)?;
            a.psrlw(mm2, 8)?;
            a.packuswb(mm2, mm1)?;
            a.movd(eax, mm2)?;
            a.mov(dword_ptr(edi + ecx * 4 + 0x60), eax)?;
            a.inc(ecx)?;
            a.cmp(ecx, 4)?;
            a.jne(lp)?;
            a.emms()?;
            a.ret()
        }),
    ]
}

/// MMX native SSA vector lowering (R9): `pmaddwd` (including -32768*-32768 + -32768*-32768
/// wrapping to 0x80000000 and m64 memory loads), `pshufw`/`pshuflw`/`pshufhw` as vector
/// shuffles, and a packed pixel-blend loop keeping MMX values as `<2 x i32>` vectors.
#[test]
fn tc_simd_mmx_native_vectors() {
    for native in [false, cfg!(target_arch = "x86_64")] {
        let v: Vec<Fun> = mmx_native_cases()
            .into_iter()
            .map(|(n, body)| fun(&n, body, Vec::new()))
            .collect();
        check_target(
            "tc_simd_mmx_native_vectors",
            v,
            16,
            &Hooks::none(),
            native,
            |ll| {
                assert!(
                    ll.contains("shufflevector <4 x i16>"),
                    "missing <4 x i16> pshufw shuffle in\n{ll}"
                );
                assert!(
                    ll.contains("shufflevector <8 x i16>"),
                    "missing <8 x i16> pshuflw/pshufhw shuffle in\n{ll}"
                );
                if native {
                    assert!(
                        ll.contains("@llvm.x86.sse2.pmadd.wd("),
                        "missing native pmaddwd intrinsic in\n{ll}"
                    );
                }
            },
        );
    }
}
