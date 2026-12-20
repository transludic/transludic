//! HBM's next fallbacks after jit12-speed (lane 30; HBM bench at 0884920f: Prefetcht0 30 M,
//! Psllw 29 M, Pmulhw 29 M, Movmskps 21 M, Andps 21 M, Fchs 19 M, Fsqrt 9.8 M, Fabs 8.9 M,
//! Pmullw 5.3 M, Psrlw 5.3 M calls a run), each lowered with no fallback and matched against
//! the interpreter, which runs them on the host (ops/mmx.rs: _mm_mullo/_mm_mulhi(_epu16)/
//! _mm_sll/_mm_srl/_mm_sra_epi16; fsqrt: f64::sqrt, sqrtsd), plus a host check of fsqrt:
//!
//! `packed_lowered3`: andps/andpd/andnps/andnpd/orps/orpd/xorps/xorpd, pandn (MMX, XMM),
//! pmullw/pmulhw/pmulhuw, psllw/psrlw/psraw by an immediate (0, 1, 7, 15, 16, 200) and by a
//! register or memory count (small, 15, 16, a high dword set), movmskps/movmskpd, the prefetch
//! hints (SDM vol. 2B PMULLW, PMULHW, PMULHUW, PSLLW/PSRLW/PSRAW: "if the count is greater
//! than 15, the destination is zeroed" / filled with the sign; MOVMSKPS/MOVMSKPD; PREFETCHh:
//! no architectural effect).
//!
//! `x87_unary`: fchs, fabs, fsqrt, fldz, fld1 from every top on both engines (wasm leaves a NaN
//! result's bits to the host: the canonicalising engine shows the JIT picks x86's).

use iced_x86::code_asm::*;
use runtime::Flags;

use crate::diff_run;
use crate::front;
use crate::tests_exec::{Asm, CODE, DATA, DONE, SPAN, STACK, case, check, put, test_ctx};
use crate::tests_x87::{F64S, compiled};

#[test]
fn packed_lowered3() {
    let v = vec![
        case("logic ps pd", |a| {
            a.andps(xmm0, xmm1)?;
            a.andps(xmm2, xmmword_ptr(esi + 0x10))?;
            a.andpd(xmm3, xmm3)?;
            a.andnps(xmm4, xmm5)?;
            a.andnpd(xmm5, xmmword_ptr(esi + 0x20))?;
            a.orps(xmm6, xmm7)?;
            a.orpd(xmm7, xmm0)?;
            a.xorps(xmm1, xmm1)?;
            a.xorpd(xmm2, xmm3)?;
            a.xorps(xmm3, xmmword_ptr(esi))?;
            a.ret()
        }),
        case("pandn", |a| {
            a.pandn(mm0, mm1)?;
            a.pandn(mm2, mm2)?;
            a.pandn(mm3, qword_ptr(esi + 4))?;
            a.pandn(xmm0, xmm1)?;
            a.pandn(xmm2, xmmword_ptr(esi + 0x10))?;
            a.ret()
        }),
        case("pmul words", |a| {
            a.pmullw(mm0, mm1)?;
            a.pmullw(mm2, qword_ptr(esi + 6))?;
            a.pmullw(xmm0, xmm1)?;
            a.pmullw(xmm2, xmm2)?;
            a.pmulhw(mm3, mm4)?;
            a.pmulhw(mm5, mm5)?;
            a.pmulhw(xmm3, xmm4)?;
            a.pmulhw(xmm5, xmmword_ptr(esi + 0x20))?;
            a.pmulhuw(mm6, mm7)?;
            a.pmulhuw(mm7, qword_ptr(esi + 2))?;
            a.pmulhuw(xmm6, xmm7)?;
            a.pmulhuw(xmm7, xmm7)?;
            a.ret()
        }),
        // The integer registers' words (VALS: 0x7fff, 0x8000, 0xffff...) as factors.
        case("pmul edges", |a| {
            a.movd(mm0, eax)?;
            a.movd(mm1, ebx)?;
            a.movq(mm2, mm0)?;
            a.movq(mm3, mm0)?;
            a.pmullw(mm0, mm1)?;
            a.pmulhw(mm2, mm1)?;
            a.pmulhuw(mm3, mm1)?;
            a.movd(xmm0, eax)?;
            a.movd(xmm1, ebx)?;
            a.pmulhw(xmm0, xmm1)?;
            a.ret()
        }),
        case("word shifts imm", |a| {
            a.psllw(mm0, 0)?;
            a.psllw(mm1, 1)?;
            a.psrlw(mm2, 7)?;
            a.psraw(mm3, 15)?;
            a.psllw(mm4, 16)?;
            a.psrlw(mm5, 200)?;
            a.psraw(mm6, 16)?;
            a.psraw(mm7, 3)?;
            a.psllw(xmm0, 5)?;
            a.psrlw(xmm1, 15)?;
            a.psraw(xmm2, 9)?;
            a.psraw(xmm3, 200)?;
            a.psllw(xmm4, 16)?;
            a.psrlw(xmm5, 1)?;
            a.ret()
        }),
        // ecx is 1..=5; 15, 16 and a set high dword from the integer registers.
        case("word shifts reg", |a| {
            a.movd(mm1, ecx)?;
            a.psllw(mm0, mm1)?;
            a.psrlw(mm2, mm1)?;
            a.psraw(mm3, mm1)?;
            a.movd(xmm1, ecx)?;
            a.psllw(xmm0, xmm1)?;
            a.psrlw(xmm2, xmm1)?;
            a.psraw(xmm3, xmm1)?;
            a.mov(edx, 15)?;
            a.movd(mm4, edx)?;
            a.psraw(mm5, mm4)?;
            a.psllw(mm6, mm4)?;
            a.mov(edx, 16)?;
            a.movd(xmm4, edx)?;
            a.psrlw(xmm5, xmm4)?;
            a.psraw(xmm6, xmm4)?;
            a.movd(mm4, ecx)?;
            a.movd(mm7, ebx)?;
            a.punpckldq(mm4, mm7)?;
            a.psrlw(mm0, mm4)?;
            a.psraw(mm2, mm4)?;
            a.psllw(mm7, qword_ptr(esi))?;
            a.psraw(xmm7, xmmword_ptr(esi + 0x10))?;
            a.ret()
        }),
        case("movmsk", |a| {
            a.movmskps(eax, xmm0)?;
            a.movmskps(ebx, xmm3)?;
            a.movmskpd(ecx, xmm1)?;
            a.movmskpd(edx, xmm6)?;
            a.movd(xmm2, edi)?;
            a.movmskps(esi, xmm2)?;
            a.ret()
        }),
        case("prefetch", |a| {
            a.prefetcht0(byte_ptr(esi + 0x40))?;
            a.prefetcht1(byte_ptr(esi))?;
            a.prefetcht2(byte_ptr(eax + ebx * 4))?;
            a.prefetchnta(byte_ptr(0x10))?;
            a.add(eax, 1)?;
            a.ret()
        }),
    ];
    check(v, true);
}

fn unary_cases() -> Vec<(String, Asm)> {
    vec![
        case("fchs", |a| {
            a.fchs()?;
            a.ret()
        }),
        case("fabs", |a| {
            a.fabs()?;
            a.ret()
        }),
        case("fsqrt", |a| {
            a.fsqrt()?;
            a.ret()
        }),
        case("fsqrt; fstp m64", |a| {
            a.fsqrt()?;
            a.fstp(qword_ptr(esi + 16))?;
            a.ret()
        }),
        case("fldz; fld1; faddp; fchs", |a| {
            a.fldz()?;
            a.fld1()?;
            a.faddp(st1, st0)?;
            a.fchs()?;
            a.ret()
        }),
        case("fld1; fabs; fsqrt; fxch", |a| {
            a.fld1()?;
            a.fabs()?;
            a.fsqrt()?;
            a.fxch(st0, st1)?;
            a.fsqrt()?;
            a.ret()
        }),
    ]
}

#[test]
fn x87_unary_lowered() {
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    for (name, f) in &unary_cases() {
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, name, f);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| (CODE..CODE + SPAN).contains(&a);
        let fm = front::form(CODE, &read, &plain).expect("region");
        let n = front::lower(&fm).1.fallbacks;
        if n != 0 {
            bad.push(format!("{name}: {n} fallbacks"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// The unary ops against the interpreter (`diff_run`: the stack, top, condition codes, memory),
/// on both engines, from every top 0..=8, st(0) = a and the rest b over F64S (zeros of both
/// signs, infinities, quiet and signalling NaNs with payloads, negatives: fsqrt's default NaN,
/// denormals).
#[test]
fn x87_unary() {
    let _serial = crate::tests_exec::serial();
    let cases = unary_cases();
    let mut runs = 0;
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for ((name, _), &i) in cases.iter().zip(&idx) {
            for top in 0..=8usize {
                for &a in &F64S {
                    for &b in &F64S[..4] {
                        let r = &mut ctx.cpu.regs;
                        (r.esi, r.esp) = (DATA, STACK);
                        ctx.cpu.flags = Flags::from_bits_retain(0x2);
                        ctx.cpu.fpu = Default::default();
                        ctx.cpu.fpu.st_top = top;
                        ctx.cpu.fpu.cc = 0x0500;
                        ctx.cpu.fpu.st = [f64::from_bits(b); 8];
                        ctx.cpu.fpu.st[top.min(7)] = f64::from_bits(a);
                        ctx.memory.write::<u32>(STACK, DONE);
                        ctx.memory.write::<u64>(DATA + 16, 0xa5a5_a5a5_a5a5_a5a5);
                        let ((x, _), d) = diff_run(&mut j, &mut ctx, i);
                        if !d.is_empty() && bad.len() < 12 {
                            bad.push(format!(
                                "{name}, canon {canon}, top {top}, a {a:#x}, b {b:#x}: {}",
                                d.join("; ")
                            ));
                        }
                        assert!(x.instrs > 0, "{name}: ran nothing");
                        runs += 1;
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert_eq!(runs, 2 * cases.len() * 9 * F64S.len() * 4);
}

/// cvttsd2si and cvtsd2si (memory source) against the host's SSE2 (_mm_cvttsd_si32,
/// _mm_cvtsd_si32 at the default MXCSR, round to nearest even): out of range, NaN and infinity
/// give the integer indefinite 0x8000_0000 (SDM vol. 2A CVTSD2SI), on both engines. The values
/// straddle both ends of the i32 range, by truncation and by rounding.
#[cfg(target_arch = "x86_64")]
#[test]
fn cvtsd2si_hardware() {
    use std::arch::x86_64::{_mm_cvtsd_si32, _mm_cvttsd_si32, _mm_set_sd};
    let _serial = crate::tests_exec::serial();
    let cases = vec![case("cvttsd2si m64; cvtsd2si m64", |a| {
        a.cvttsd2si(eax, qword_ptr(esi))?;
        a.mov(dword_ptr(esi + 8), eax)?;
        a.cvtsd2si(ecx, qword_ptr(esi))?;
        a.mov(dword_ptr(esi + 12), ecx)?;
        a.ret()
    })];
    let vals: [f64; 22] = [
        0.0,
        -0.0,
        1.5,
        2.5,
        -2.5,
        2147483647.0,
        2147483647.4,
        2147483647.5,
        2147483648.0,
        3e9,
        4294967295.0,
        4294967296.0,
        1e300,
        -2147483648.0,
        -2147483648.4,
        -2147483648.5,
        -2147483649.0,
        -3e9,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(0xfff4_0000_dead_beef),
    ];
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for &v in &vals {
            // SAFETY: SSE2 is in the x86_64 baseline.
            let want = unsafe {
                [
                    _mm_cvttsd_si32(_mm_set_sd(v)) as u32,
                    _mm_cvtsd_si32(_mm_set_sd(v)) as u32,
                ]
            };
            let r = &mut ctx.cpu.regs;
            (r.eax, r.ecx, r.esi, r.esp) = (0, 0, DATA, STACK);
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<u64>(DATA, v.to_bits());
            ctx.memory.write::<u64>(DATA + 8, 0);
            let (_, d) = diff_run(&mut j, &mut ctx, idx[0]);
            let got = [
                ctx.memory.read::<u32>(DATA + 8),
                ctx.memory.read::<u32>(DATA + 12),
            ];
            if !d.is_empty() || got != want {
                bad.push(format!(
                    "canon {canon}, {v:e} ({:#x}): got {got:#x?}, host {want:#x?} {d:?}",
                    v.to_bits()
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The host x87's fsqrt of the double `a`: fld m64 (an SNaN comes in quieted), fsqrt at double
/// precision (control word 0x027f, so a result is rounded once, as the f64 model rounds it),
/// fstp m64.
#[cfg(target_arch = "x86_64")]
fn fsqrt_hw(a: u64) -> u64 {
    use std::arch::asm;
    let (mut r, mut cw, pcw) = (0u64, 0u16, 0x027fu16);
    let (pa, pr, pc, pp) = (
        &a as *const u64,
        &mut r as *mut u64,
        &mut cw as *mut u16,
        &pcw as *const u16,
    );
    // SAFETY: the pointers are live locals; fninit then fldcw restore the control word, and
    // the stack is left empty as the sequence found it.
    unsafe {
        asm!("fnstcw [{c}]", "fninit", "fldcw [{p}]", "fld qword ptr [{a}]", "fsqrt",
            "fstp qword ptr [{r}]", "fnclex", "fldcw [{c}]",
            a = in(reg) pa, r = in(reg) pr, c = in(reg) pc, p = in(reg) pp);
        std::ptr::read_volatile(pr)
    }
}
/// sqrtsd and sqrtss (register destination, memory source) against the host's SSE
/// (_mm_sqrt_sd/_mm_sqrt_ss): the JIT's and the interpreter's bits must be the hardware's for
/// every F64S value (and each one's single-precision high half), NaNs included: an SNaN source
/// comes back quiet, a negative gives the default NaN.
#[cfg(target_arch = "x86_64")]
#[test]
fn sse_sqrt_hardware() {
    use std::arch::x86_64::{
        _mm_castps_si128, _mm_castsi128_ps, _mm_cvtsd_f64, _mm_cvtsi128_si32, _mm_set_sd,
        _mm_set1_epi32, _mm_setzero_pd, _mm_sqrt_sd, _mm_sqrt_ss,
    };
    let _serial = crate::tests_exec::serial();
    let cases = vec![
        case("sqrtsd m64; movsd m64", |a| {
            a.sqrtsd(xmm0, qword_ptr(esi))?;
            a.movsd_2(qword_ptr(esi + 8), xmm0)?;
            a.ret()
        }),
        case("sqrtss m32; movss m32", |a| {
            a.sqrtss(xmm1, dword_ptr(esi))?;
            a.movss(dword_ptr(esi + 8), xmm1)?;
            a.ret()
        }),
    ];
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for &a in &F64S {
            let a32 = (a >> 32) as u32;
            // SAFETY: SSE2 is in the x86_64 baseline.
            let want = unsafe {
                [
                    _mm_cvtsd_f64(_mm_sqrt_sd(_mm_setzero_pd(), _mm_set_sd(f64::from_bits(a))))
                        .to_bits(),
                    _mm_cvtsi128_si32(_mm_castps_si128(_mm_sqrt_ss(_mm_castsi128_ps(
                        _mm_set1_epi32(a32 as i32),
                    )))) as u32 as u64,
                ]
            };
            for (k, &i) in idx.iter().enumerate() {
                let r = &mut ctx.cpu.regs;
                (r.esi, r.esp) = (DATA, STACK);
                // A QNaN in the destination's low lane (double and single): sqrt's NaN is the
                // source's, never the destination's.
                ctx.cpu64.xmm[0] = 0x7ffc_0000_7fc0_beef;
                ctx.cpu64.xmm[1] = 0x7ffc_0000_7fc0_beef;
                ctx.memory.write::<u32>(STACK, DONE);
                if k == 0 {
                    ctx.memory.write::<u64>(DATA, a);
                    ctx.memory.write::<u64>(DATA + 8, 0);
                } else {
                    ctx.memory.write::<u32>(DATA, a32);
                    ctx.memory.write::<u64>(DATA + 8, 0);
                }
                let (_, d) = diff_run(&mut j, &mut ctx, i);
                let got = ctx.memory.read::<u64>(DATA + 8);
                if !d.is_empty() || got != want[k] {
                    bad.push(format!(
                        "{}, canon {canon}, {a:#x}: got {got:#x}, host {:#x} {d:?}",
                        cases[k].0, want[k]
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// fsqrt's result bits from the JIT and the interpreter against the host's own fsqrt
/// (`fsqrt_hw`), so the expected values are the hardware's, not the interpreter's: a NaN comes
/// back quiet, a negative gives the default NaN.
#[cfg(target_arch = "x86_64")]
#[test]
fn x87_sqrt_hardware() {
    let _serial = crate::tests_exec::serial();
    let cases = vec![case("fld m64; fsqrt; fstp m64", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsqrt()?;
        a.fstp(qword_ptr(esi + 8))?;
        a.ret()
    })];
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for &a in &F64S {
            let want = fsqrt_hw(a);
            let r = &mut ctx.cpu.regs;
            (r.esi, r.esp) = (DATA, STACK);
            ctx.cpu.fpu = Default::default();
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<u64>(DATA, a);
            let (_, d) = diff_run(&mut j, &mut ctx, idx[0]);
            let got = ctx.memory.read::<u64>(DATA + 8);
            if !d.is_empty() || got != want {
                bad.push(format!(
                    "canon {canon}, {a:#x}: got {got:#x}, host {want:#x} {d:?}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The scalar SSE2 double forms (lane 30, for the sse2 kernels: fp_matmul and fp_nbody fall
/// back on movsd/addsd/mulsd/subsd...), lowered with no fallback and matched against the
/// interpreter from every init (`check`: xmm lanes from FVALS, memory from VALS).
fn sd_cases() -> Vec<(String, Asm)> {
    vec![
        case("movsd forms", |a| {
            a.movsd_2(xmm0, xmm1)?;
            a.movsd_2(xmm2, qword_ptr(esi + 8))?;
            a.movsd_2(qword_ptr(edi + 4), xmm3)?;
            a.movsd_2(xmm3, xmm3)?;
            a.movapd(xmm4, xmm5)?;
            a.movupd(xmm5, xmmword_ptr(esi + 0x10))?;
            a.movapd(xmmword_ptr(edi + 0x10), xmm6)?;
            a.movupd(xmmword_ptr(edi + 0x20), xmm7)?;
            a.movlpd(xmm6, qword_ptr(esi + 0x18))?;
            a.movhpd(xmm7, qword_ptr(esi + 0x20))?;
            a.movlpd(qword_ptr(edi + 0x30), xmm1)?;
            a.movhpd(qword_ptr(edi + 0x38), xmm2)?;
            a.ret()
        }),
        case("sd arith", |a| {
            a.addsd(xmm0, xmm1)?;
            a.subsd(xmm2, qword_ptr(esi + 8))?;
            a.mulsd(xmm3, xmm3)?;
            a.divsd(xmm4, xmm5)?;
            a.minsd(xmm5, xmm6)?;
            a.maxsd(xmm6, qword_ptr(esi))?;
            a.sqrtsd(xmm7, xmm0)?;
            a.sqrtsd(xmm1, qword_ptr(esi + 0x10))?;
            a.mulsd(xmm0, xmm0)?;
            a.addsd(xmm1, xmm0)?;
            a.ret()
        }),
        // A product chain whose operands a later instruction reads back as lanes.
        case("sd chain", |a| {
            a.movsd_2(xmm0, qword_ptr(esi))?;
            a.mulsd(xmm0, qword_ptr(esi + 8))?;
            a.addsd(xmm0, xmm2)?;
            a.movd(eax, xmm0)?;
            a.movsd_2(qword_ptr(edi), xmm0)?;
            a.ret()
        }),
        case("sd compares", |a| {
            a.comisd(xmm0, xmm1)?;
            a.setb(al)?;
            a.sete(bl)?;
            a.setp(cl)?;
            a.ucomisd(xmm2, qword_ptr(esi + 8))?;
            a.seta(dl)?;
            a.ucomisd(xmm3, xmm3)?;
            a.ret()
        }),
        case("sd conversions", |a| {
            a.cvtsi2sd(xmm0, eax)?;
            a.cvtsi2sd(xmm1, dword_ptr(esi + 4))?;
            a.cvttsd2si(ebx, xmm2)?;
            a.cvtsd2si(ecx, xmm3)?;
            a.cvttsd2si(edx, qword_ptr(esi + 8))?;
            a.cvtsd2si(esi, xmm0)?;
            a.ret()
        }),
    ]
}

#[test]
fn sd_lowered() {
    check(sd_cases(), true);
}

/// The arithmetic, compares and conversions on chosen doubles: xmm0's low 64 bits = a, xmm1's
/// and [esi] = b over F64S pairs (NaNs both ways round, zeros of both signs, infinities,
/// denormals, out-of-range for the conversions), both engines.
#[test]
fn sd_values() {
    let _serial = crate::tests_exec::serial();
    let ops: Vec<(String, Asm)> = vec![
        case("addsd", |a| {
            a.addsd(xmm0, xmm1)?;
            a.ret()
        }),
        case("subsd m64", |a| {
            a.subsd(xmm0, qword_ptr(esi))?;
            a.ret()
        }),
        case("mulsd", |a| {
            a.mulsd(xmm0, xmm1)?;
            a.ret()
        }),
        case("divsd m64", |a| {
            a.divsd(xmm0, qword_ptr(esi))?;
            a.ret()
        }),
        case("minsd", |a| {
            a.minsd(xmm0, xmm1)?;
            a.ret()
        }),
        case("maxsd", |a| {
            a.maxsd(xmm0, xmm1)?;
            a.ret()
        }),
        case("sqrtsd", |a| {
            a.sqrtsd(xmm0, xmm1)?;
            a.ret()
        }),
        case("comisd", |a| {
            a.comisd(xmm0, xmm1)?;
            a.ret()
        }),
        case("ucomisd m64", |a| {
            a.ucomisd(xmm0, qword_ptr(esi))?;
            a.ret()
        }),
        case("cvttsd2si cvtsd2si", |a| {
            a.cvttsd2si(eax, xmm0)?;
            a.cvtsd2si(ebx, xmm1)?;
            a.ret()
        }),
    ];
    let mut runs = 0;
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&ops, canon);
        for ((name, _), &i) in ops.iter().zip(&idx) {
            for &a in &F64S {
                for &b in &F64S {
                    let r = &mut ctx.cpu.regs;
                    (r.eax, r.ebx, r.esi, r.esp) = (0, 0, DATA, STACK);
                    ctx.cpu.flags = Flags::from_bits_retain(0x8d7);
                    ctx.cpu64.xmm[0] = a as u128 | 0x1111_2222_3333_4444u128 << 64;
                    ctx.cpu64.xmm[1] = b as u128 | 0x5555_6666_7777_8888u128 << 64;
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u64>(DATA, b);
                    let ((x, _), d) = diff_run(&mut j, &mut ctx, i);
                    if !d.is_empty() && bad.len() < 12 {
                        bad.push(format!(
                            "{name}, canon {canon}, a {a:#x}, b {b:#x}: {}",
                            d.join("; ")
                        ));
                    }
                    assert!(x.instrs > 0, "{name}: ran nothing");
                    runs += 1;
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert_eq!(runs, 2 * ops.len() * F64S.len() * F64S.len());
}

/// The new IR ops (X87::Un, Sd) through both back ends (tests_ir `both`: the region verifies,
/// its wasm validates, its LLVM IR compiles through opt and llc), every operation and source.
#[test]
fn ir_ops_lowered3() {
    use crate::ir::*;
    use crate::tests_ir::{both, one, push};
    for (k, u) in [FUn::Chs, FUn::Abs, FUn::Sqrt].into_iter().enumerate() {
        both(
            &one(
                |o| {
                    push(o, Op::X87(X87::Un(u)));
                    0
                },
                0,
            ),
            &format!("x87_un_{k}"),
        );
    }
    let ops = [
        SdOp::Add,
        SdOp::Sub,
        SdOp::Mul,
        SdOp::Div,
        SdOp::Min,
        SdOp::Max,
        SdOp::Sqrt,
        SdOp::Mov,
    ];
    for (k, op) in ops.into_iter().enumerate() {
        for (s, src) in [SdSrc::Xmm(3), SdSrc::Mem(1, 2), SdSrc::I32(4)]
            .into_iter()
            .enumerate()
        {
            both(
                &one(
                    |o| {
                        push(o, Op::Sd(Sd::Arith(op, 5, src)));
                        let c = push(o, Op::Sd(Sd::Cmp(7, src)));
                        let t = push(o, Op::Sd(Sd::ToI32(src, k % 2 == 0)));
                        push(o, Op::Bin(Bin::Add, c, t))
                    },
                    0,
                ),
                &format!("sd_{k}_{s}"),
            );
        }
    }
}
