//! tc IR's lowerings of rdtsc, pushfd/popfd, the single min/max, rcp/rsqrt, cmpss and unpckhps,
//! the SSE2 forms of the CRT's math (psllq/psrlq, cmppd, the packed doubles, pshufd .. pmovmskb),
//! the x87 steps f2xm1, fscale, fyl2x, fyl2xp1 and the x87 images (fnstenv .. frstor: a helper
//! call), rcr's every count, the segment register moves and cs/es/gs overrides, loop .. loopne,
//! bt .. btc, bsf/bsr/tzcnt, haddps/hsubps, the rounding conversions, the XMM packssdw, MMX
//! (movntq, emms, mm registers across calls), the fences and TC_ATOMICS's xchg, each run whole
//! against the interpreter (tests_tcexec_fns' harness: every run's registers, selectors, flags,
//! x87, XMM and MMX state and memory).

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{CODE, Fun, Hooks, SPAN, check, check_hooked, fun};

fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static) -> Asm {
    Box::new(f)
}

fn run(name: &str, cases: Vec<(String, Asm)>, runs: usize) {
    let v = cases
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check(name, v, runs);
}

/// rdtsc: one reading's halves in eax and edx (the harness starts the counter 2 short of the
/// low half wrapping, so the third reading carries into edx); the flags stay.
#[test]
fn tc_rdtsc() {
    run(
        "tc_rdtsc",
        vec![case("rdtsc three times, flags kept", |a| {
            a.cmp(esi, edi)?;
            a.rdtsc()?;
            a.mov(dword_ptr(edi), eax)?;
            a.mov(dword_ptr(edi + 4), edx)?;
            a.rdtsc()?;
            a.mov(dword_ptr(edi + 8), eax)?;
            a.mov(dword_ptr(edi + 12), edx)?;
            a.rdtsc()?;
            a.setb(byte_ptr(edi + 16))?;
            a.ret()
        })],
        8,
    );
}

/// pushfd after flag-setting ops (and std), popfd of words from the data (DF, the ID bit and
/// bits the model doesn't use included), then the conditions read back and pushed again; the
/// cpuid probe's toggle of ID.
#[test]
fn tc_pushfd_popfd() {
    let cases = vec![
        case("pushfd after add, std, cmp", |a| {
            a.add(eax, edx)?;
            a.pushfd()?;
            a.std()?;
            a.cmp(ecx, ebx)?;
            a.pushfd()?;
            a.cld()?;
            a.pop(dword_ptr(edi))?;
            a.pop(dword_ptr(edi + 4))?;
            a.ret()
        }),
        case("popfd from data, conditions, pushfd", |a| {
            for k in 0..4u32 {
                a.mov(ebx, dword_ptr(esi + 4 * k))?;
                a.and(ebx, 0x0020_0cd5)?;
                a.or(ebx, 2)?;
                a.push(ebx)?;
                a.popfd()?;
                a.setb(byte_ptr(edi + 8 * k))?;
                a.sete(byte_ptr(edi + 8 * k + 1))?;
                a.sets(byte_ptr(edi + 8 * k + 2))?;
                a.seto(byte_ptr(edi + 8 * k + 3))?;
                a.setp(byte_ptr(edi + 8 * k + 4))?;
                a.pushfd()?;
                a.pop(dword_ptr(edi + 0x40 + 4 * k))?;
            }
            a.mov(dword_ptr(edi + 0x60), 0x0020_0cd7)?;
            a.push(dword_ptr(edi + 0x60))?;
            a.popfd()?;
            a.adc(eax, ecx)?;
            a.mov(dword_ptr(edi + 0x64), eax)?;
            a.pushfd()?;
            a.pop(dword_ptr(edi + 0x68))?;
            a.cld()?;
            a.ret()
        }),
        case("cpuid probe: toggle ID", |a| {
            a.pushfd()?;
            a.pop(eax)?;
            a.mov(ecx, eax)?;
            a.xor(eax, 0x20_0000)?;
            a.push(eax)?;
            a.popfd()?;
            a.pushfd()?;
            a.pop(eax)?;
            a.xor(eax, ecx)?;
            a.mov(dword_ptr(edi), eax)?;
            a.push(ecx)?;
            a.popfd()?;
            a.ret()
        }),
    ]
    .into_iter()
    .map(|(n, body)| fun(&n, body, Vec::new()))
    .collect();
    check_hooked(
        "tc_pushfd_popfd",
        cases,
        16,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.flags = runtime::Flags::from_bits_retain(runtime::Flags::FIXED_1);
            },
            ..Hooks::none()
        },
    );
}

/// minps/maxps/minss/maxss (register and memory, NaNs and both zeros among the lanes, a
/// signalling NaN written in), rcpps/rsqrtps/rcpss/rsqrtss.
#[test]
fn tc_sse_minmax_rcp() {
    run(
        "tc_sse_minmax_rcp",
        vec![
            case("minps maxps, register and memory", |a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.movups(xmm1, xmmword_ptr(esi + 0x10))?;
                a.movaps(xmm2, xmm0)?;
                a.minps(xmm2, xmm1)?;
                a.movaps(xmm3, xmm0)?;
                a.maxps(xmm3, xmm1)?;
                a.minps(xmm1, xmmword_ptr(esi + 0x20))?;
                a.maxps(xmm0, xmmword_ptr(esi + 0x30))?;
                a.movups(xmmword_ptr(edi), xmm0)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x20), xmm2)?;
                a.movups(xmmword_ptr(edi + 0x30), xmm3)?;
                a.ret()
            }),
            case("minss maxss, a signalling NaN and both zeros", |a| {
                a.mov(dword_ptr(edi + 0x40), 0x7fa0_0001)?;
                a.mov(dword_ptr(edi + 0x44), 0x8000_0000u32)?;
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.movaps(xmm1, xmm0)?;
                a.minss(xmm1, dword_ptr(edi + 0x40))?;
                a.movaps(xmm2, xmm0)?;
                a.maxss(xmm2, dword_ptr(edi + 0x40))?;
                a.movss(xmm3, dword_ptr(edi + 0x40))?;
                a.movaps(xmm4, xmm3)?;
                a.minss(xmm4, xmm0)?;
                a.maxss(xmm3, xmm0)?;
                a.movss(xmm5, dword_ptr(esi + 8))?;
                a.minss(xmm5, dword_ptr(edi + 0x44))?;
                a.movss(xmm6, dword_ptr(edi + 0x44))?;
                a.maxss(xmm6, dword_ptr(esi + 8))?;
                a.minss(xmm0, dword_ptr(esi + 0x14))?;
                for (k, r) in [xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6]
                    .into_iter()
                    .enumerate()
                {
                    a.movups(xmmword_ptr(edi + 0x10 * k as u32 + 0x50), r)?;
                }
                a.ret()
            }),
            case("rcpps rsqrtps rcpss rsqrtss", |a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.rcpps(xmm1, xmm0)?;
                a.rsqrtps(xmm2, xmmword_ptr(esi + 0x10))?;
                a.movups(xmm3, xmmword_ptr(esi + 0x20))?;
                a.rcpss(xmm3, xmm0)?;
                a.movups(xmm4, xmmword_ptr(esi + 0x30))?;
                a.rsqrtss(xmm4, dword_ptr(esi + 0x24))?;
                a.movups(xmmword_ptr(edi), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm2)?;
                a.movups(xmmword_ptr(edi + 0x20), xmm3)?;
                a.movups(xmmword_ptr(edi + 0x30), xmm4)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// f2xm1, fscale, fyl2x, fyl2xp1 on doubles from the data (signs, zeros, infinities, NaNs,
/// denormals: the harness's DVALS) over the starting stack, and on the stack it starts with.
#[test]
fn tc_x87_rt() {
    run(
        "tc_x87_rt",
        vec![
            case("f2xm1 fscale on loaded doubles", |a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.f2xm1()?;
                a.fstp(qword_ptr(edi))?;
                a.fld(qword_ptr(esi + 0x88))?;
                a.fld(qword_ptr(esi + 0x90))?;
                a.fscale()?;
                a.fstp(qword_ptr(edi + 8))?;
                a.fstp(qword_ptr(edi + 0x10))?;
                a.fld(qword_ptr(esi + 0x98))?;
                a.fld(qword_ptr(esi + 0xa0))?;
                a.fscale()?;
                a.fstp(qword_ptr(edi + 0x18))?;
                a.fstp(qword_ptr(edi + 0x20))?;
                a.ret()
            }),
            case("fyl2x fyl2xp1 on loaded doubles", |a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fld(qword_ptr(esi + 0x88))?;
                a.fyl2x()?;
                a.fstp(qword_ptr(edi))?;
                a.fld(qword_ptr(esi + 0x90))?;
                a.fld(qword_ptr(esi + 0x98))?;
                a.fyl2xp1()?;
                a.fstp(qword_ptr(edi + 8))?;
                a.fld(qword_ptr(esi + 0xa8))?;
                a.fld(qword_ptr(esi + 0xb0))?;
                a.fyl2x()?;
                a.fstp(qword_ptr(edi + 0x10))?;
                a.ret()
            }),
            case("on the starting stack (as deep as it is)", |a| {
                a.fscale()?;
                a.f2xm1()?;
                a.fyl2xp1()?;
                a.fld1()?;
                a.fxch(st0, st1)?;
                a.fyl2x()?;
                a.ret()
            }),
            case("pow's x87 core: fyl2x, frndint, f2xm1, fscale", |a| {
                // 2^(y log2 x) as the CRT's x87 pow builds it.
                a.fld(qword_ptr(esi + 0x88))?;
                a.fld(qword_ptr(esi + 0x80))?;
                a.fabs()?;
                a.fyl2x()?;
                a.fld(st0)?;
                a.frndint()?;
                a.fsub_2(st1, st0)?;
                a.fxch(st0, st1)?;
                a.f2xm1()?;
                a.fld1()?;
                a.faddp(st1, st0)?;
                a.fscale()?;
                a.fstp(st1)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// psllq/psrlq on xmm by immediates across 0..=64 and past.
#[test]
fn tc_qword_shift_imm() {
    run(
        "tc_qword_shift_imm",
        vec![case("psllq psrlq xmm, imm", |a| {
            for (n, k) in [0u32, 1, 13, 31, 32, 33, 47, 63, 64, 255]
                .into_iter()
                .enumerate()
            {
                let o = 0x20 * n as u32;
                a.movaps(xmm1, xmm0)?;
                a.psllq(xmm1, k)?;
                a.movups(xmmword_ptr(edi + o), xmm1)?;
                a.movaps(xmm2, xmm3)?;
                a.psrlq(xmm2, k)?;
                a.movups(xmmword_ptr(edi + o + 0x10), xmm2)?;
            }
            a.ret()
        })],
        8,
    );
}

/// psllq/psrlq by an xmm or m128 count: under 32, 32, past 32, 63, 64, a high half set, all ones.
#[test]
fn tc_qword_shift_count() {
    let counts: [(u32, u32); 10] = [
        (0, 0),
        (5, 0),
        (31, 0),
        (32, 0),
        (37, 0),
        (63, 0),
        (64, 0),
        (0, 1),
        (1, 1),
        (0xffff_ffff, 0),
    ];
    let cases = counts
        .iter()
        .map(|&(lo, hi)| {
            case(format!("count {lo:#x}:{hi:#x}"), move |a| {
                a.mov(dword_ptr(edi + 0x180), lo)?;
                a.mov(dword_ptr(edi + 0x184), hi)?;
                a.movups(xmm7, xmmword_ptr(edi + 0x180))?;
                a.movaps(xmm1, xmm0)?;
                a.psllq(xmm1, xmm7)?;
                a.movaps(xmm2, xmm3)?;
                a.psrlq(xmm2, xmm7)?;
                a.psllq(xmm4, xmmword_ptr(edi + 0x180))?;
                a.psrlq(xmm5, xmmword_ptr(edi + 0x180))?;
                a.movaps(xmm6, xmm7)?;
                a.psllq(xmm6, xmm6)?;
                a.psrlq(xmm7, xmm7)?;
                for (k, r) in [xmm1, xmm2, xmm4, xmm5, xmm6, xmm7].into_iter().enumerate() {
                    a.movups(xmmword_ptr(edi + 0x10 * k as u32), r)?;
                }
                a.ret()
            })
        })
        .collect();
    run("tc_qword_shift_count", cases, 8);
}

/// cmppd's eight predicates, register (the starting XMM bits: NaNs, infinities among the
/// doubles they make) and memory (DVALS) sources.
#[test]
fn tc_cmppd() {
    run(
        "tc_cmppd",
        vec![
            case("cmppd xmm, xmm, 0..8", |a| {
                for p in 0..8u32 {
                    a.movaps(xmm1, xmm0)?;
                    a.cmppd(xmm1, xmm2, p)?;
                    a.movups(xmmword_ptr(edi + 0x10 * p), xmm1)?;
                }
                a.ret()
            }),
            case("cmppd on DVALS, xmm and m128", |a| {
                for p in 0..8u32 {
                    a.movups(xmm4, xmmword_ptr(esi + 0x80))?;
                    a.movups(xmm5, xmmword_ptr(esi + 0x90))?;
                    a.cmppd(xmm4, xmm5, p)?;
                    a.movups(xmmword_ptr(edi + 0x20 * p), xmm4)?;
                    a.movups(xmm6, xmmword_ptr(esi + 0xa0))?;
                    a.cmppd(xmm6, xmmword_ptr(esi + 0xb0), p)?;
                    a.movups(xmmword_ptr(edi + 0x20 * p + 0x10), xmm6)?;
                }
                a.ret()
            }),
        ],
        16,
    );
}

/// cmpss's eight predicates (register and m32, the upper lanes kept) and unpckhps.
#[test]
fn tc_cmpss_unpckhps() {
    run(
        "tc_cmpss_unpckhps",
        vec![
            case("cmpss xmm, xmm/m32, 0..8", |a| {
                for p in 0..8u32 {
                    a.movaps(xmm1, xmm0)?;
                    a.cmpss(xmm1, xmm2, p)?;
                    a.movups(xmmword_ptr(edi + 0x20 * p), xmm1)?;
                    a.movaps(xmm3, xmm4)?;
                    a.cmpss(xmm3, dword_ptr(esi + 4 * p), p)?;
                    a.movups(xmmword_ptr(edi + 0x20 * p + 0x10), xmm3)?;
                }
                a.ret()
            }),
            case("unpckhps xmm, xmm/m128", |a| {
                a.movaps(xmm1, xmm0)?;
                a.unpckhps(xmm1, xmm2)?;
                a.unpckhps(xmm3, xmmword_ptr(esi + 0x10))?;
                a.unpckhps(xmm4, xmm4)?;
                a.movups(xmmword_ptr(edi), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x10), xmm3)?;
                a.movups(xmmword_ptr(edi + 0x20), xmm4)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// addpd .. sqrtpd on the starting XMM bits and on DVALS (register and m128 sources, the
/// destination as the source), cvtdq2pd, unpcklpd, unpckhpd.
#[test]
fn tc_packed_double() {
    run(
        "tc_packed_double",
        vec![
            case(
                "addpd subpd mulpd divpd minpd maxpd sqrtpd, registers",
                |a| {
                    a.movaps(xmm1, xmm0)?;
                    a.addpd(xmm1, xmm2)?;
                    a.movaps(xmm3, xmm0)?;
                    a.subpd(xmm3, xmm2)?;
                    a.movaps(xmm4, xmm0)?;
                    a.mulpd(xmm4, xmm2)?;
                    a.movaps(xmm5, xmm0)?;
                    a.divpd(xmm5, xmm2)?;
                    a.movaps(xmm6, xmm0)?;
                    a.minpd(xmm6, xmm2)?;
                    a.maxpd(xmm0, xmm2)?;
                    a.sqrtpd(xmm7, xmm2)?;
                    a.mulpd(xmm2, xmm2)?;
                    for (k, r) in [xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7]
                        .into_iter()
                        .enumerate()
                    {
                        a.movups(xmmword_ptr(edi + 0x10 * k as u32), r)?;
                    }
                    a.ret()
                },
            ),
            case("the same on DVALS from m128", |a| {
                a.movups(xmm0, xmmword_ptr(esi + 0x80))?;
                a.movaps(xmm1, xmm0)?;
                a.addpd(xmm1, xmmword_ptr(esi + 0x90))?;
                a.movaps(xmm2, xmm0)?;
                a.subpd(xmm2, xmmword_ptr(esi + 0xa0))?;
                a.movaps(xmm3, xmm0)?;
                a.mulpd(xmm3, xmmword_ptr(esi + 0xb0))?;
                a.movaps(xmm4, xmm0)?;
                a.divpd(xmm4, xmmword_ptr(esi + 0x90))?;
                a.movaps(xmm5, xmm0)?;
                a.minpd(xmm5, xmmword_ptr(esi + 0xa0))?;
                a.movaps(xmm6, xmm0)?;
                a.maxpd(xmm6, xmmword_ptr(esi + 0xb0))?;
                a.sqrtpd(xmm7, xmmword_ptr(esi + 0x90))?;
                for (k, r) in [xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7]
                    .into_iter()
                    .enumerate()
                {
                    a.movups(xmmword_ptr(edi + 0x10 * k as u32), r)?;
                }
                a.ret()
            }),
            case("cvtdq2pd unpcklpd unpckhpd", |a| {
                a.cvtdq2pd(xmm1, xmm0)?;
                a.cvtdq2pd(xmm2, qword_ptr(esi + 0x18))?;
                a.cvtdq2pd(xmm3, xmm3)?;
                a.movaps(xmm4, xmm0)?;
                a.unpcklpd(xmm4, xmm5)?;
                a.movaps(xmm6, xmm0)?;
                a.unpckhpd(xmm6, xmm5)?;
                a.unpcklpd(xmm7, xmmword_ptr(esi + 0x20))?;
                a.unpckhpd(xmm5, xmmword_ptr(esi + 0x30))?;
                a.unpckhpd(xmm0, xmm0)?;
                for (k, r) in [xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7]
                    .into_iter()
                    .enumerate()
                {
                    a.movups(xmmword_ptr(edi + 0x10 * k as u32), r)?;
                }
                a.ret()
            }),
        ],
        16,
    );
}

/// addsd .. sqrtsd, comisd, ucomisd, cvtsi2sd, cvttsd2si and cvtsd2si (ir::Sd, in place on a tc
/// function's xmm locals) on the starting XMM bits and on DVALS: register and m64 sources,
/// results left in registers no other instruction reads (the exit's copy back must hold them:
/// llvm.rs vec_mask), the compare flags as setcc values and at the exit.
#[test]
fn tc_scalar_double() {
    run(
        "tc_scalar_double",
        vec![
            // xmm7 only a source: copied in for the Sd ops alone.
            case("addsd .. sqrtsd, registers, left in them", |a| {
                a.addsd(xmm1, xmm2)?;
                a.subsd(xmm3, xmm0)?;
                a.mulsd(xmm4, xmm5)?;
                a.divsd(xmm5, xmm6)?;
                a.minsd(xmm6, xmm7)?;
                a.maxsd(xmm1, xmm7)?;
                a.sqrtsd(xmm0, xmm2)?;
                a.mulsd(xmm2, xmm2)?;
                a.ret()
            }),
            case("the same on DVALS from m64", |a| {
                a.movsd_2(xmm0, qword_ptr(esi + 0x80))?;
                a.movsd_2(xmm1, qword_ptr(esi + 0x98))?;
                a.addsd(xmm0, qword_ptr(esi + 0x88))?;
                a.subsd(xmm1, qword_ptr(esi + 0x90))?;
                a.mulsd(xmm2, qword_ptr(esi + 0xa0))?;
                a.divsd(xmm3, qword_ptr(esi + 0xa8))?;
                a.minsd(xmm4, qword_ptr(esi + 0xb0))?;
                a.maxsd(xmm5, qword_ptr(esi + 0xb8))?;
                a.sqrtsd(xmm6, qword_ptr(esi + 0x88))?;
                a.movsd_2(qword_ptr(edi), xmm0)?;
                a.movsd_2(qword_ptr(edi + 8), xmm1)?;
                a.ret()
            }),
            case("comisd ucomisd cvtsi2sd cvttsd2si cvtsd2si", |a| {
                a.movsd_2(xmm4, qword_ptr(esi + 0x90))?;
                a.comisd(xmm0, xmm1)?;
                a.setb(al)?;
                a.sete(ah)?;
                a.setp(cl)?;
                a.comisd(xmm4, qword_ptr(esi + 0x98))?;
                a.setb(ch)?;
                a.sete(dl)?;
                a.setp(dh)?;
                a.cvtsi2sd(xmm3, ebx)?;
                a.cvtsi2sd(xmm5, dword_ptr(esi + 4))?;
                a.cvttsd2si(ebx, xmm4)?;
                a.cvtsd2si(ebp, qword_ptr(esi + 0xa0))?;
                a.cvttsd2si(edi, qword_ptr(esi + 0xa8))?;
                a.cvtsd2si(esi, xmm3)?;
                a.ucomisd(xmm4, xmm5)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// The SSE2 integer forms the CRT's SSE2 math uses: pshufd, pcmpeqd, paddq, psubq, pmaxsw,
/// pminsw, pextrw, pinsrw, pmovmskb.
#[test]
fn tc_sse2_int() {
    run(
        "tc_sse2_int",
        vec![
            case("pshufd pcmpeqd paddq psubq pmaxsw pminsw", |a| {
                a.pshufd(xmm1, xmm0, 0x1b)?;
                a.pshufd(xmm2, xmmword_ptr(esi + 0x10), 0xe4)?;
                a.pshufd(xmm3, xmm3, 0x4e)?;
                a.movaps(xmm4, xmm0)?;
                a.pcmpeqd(xmm4, xmm1)?;
                a.pcmpeqd(xmm5, xmm5)?;
                a.movaps(xmm6, xmm0)?;
                a.paddq(xmm6, xmm2)?;
                a.movaps(xmm7, xmm0)?;
                a.psubq(xmm7, xmmword_ptr(esi + 0x20))?;
                for (k, r) in [xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7]
                    .into_iter()
                    .enumerate()
                {
                    a.movups(xmmword_ptr(edi + 0x10 * k as u32), r)?;
                }
                a.movaps(xmm1, xmm0)?;
                a.pmaxsw(xmm1, xmm2)?;
                a.pminsw(xmm0, xmmword_ptr(esi + 0x30))?;
                a.movups(xmmword_ptr(edi + 0x70), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x80), xmm0)?;
                a.ret()
            }),
            case("pextrw pinsrw pmovmskb", |a| {
                for w in 0..8u32 {
                    a.pextrw(eax, xmm0, w)?;
                    a.mov(dword_ptr(edi + 4 * w), eax)?;
                }
                a.pinsrw(xmm1, ecx, 3)?;
                a.pinsrw(xmm1, word_ptr(esi + 6), 4)?;
                a.pinsrw(xmm1, edx, 0)?;
                a.pinsrw(xmm1, ebx, 15)?;
                a.movups(xmmword_ptr(edi + 0x20), xmm1)?;
                a.pmovmskb(eax, xmm2)?;
                a.pmovmskb(edx, xmm0)?;
                a.mov(dword_ptr(edi + 0x30), eax)?;
                a.mov(dword_ptr(edi + 0x34), edx)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// fnstenv/fldenv, fnsave/frstor and their wait and 16-bit operand size forms (tc's helper call,
/// `tcir_fpu_image`): the x87 locals reach the runtime before each and come back after, so the
/// control word, TOP and condition codes an image restores are what later x87 code sees (a
/// fistp under the restored rounding mode, the reinitialized FPU after fnsave).
#[test]
fn tc_fpu_image() {
    run(
        "tc_fpu_image",
        vec![
            case("fnstenv, edit the rounding mode, fldenv", |a| {
                a.fnstenv(ptr(edi))?;
                a.or(dword_ptr(edi), 0x3f)?;
                a.and(dword_ptr(edi), 0xffff_f3ffu32 as i32)?;
                a.or(dword_ptr(edi), 0x0c00)?;
                a.fld1()?;
                a.fldenv(ptr(edi))?;
                a.fld(qword_ptr(esi + 0x80))?;
                a.fistp(dword_ptr(edi + 0x40))?;
                a.fnstcw(word_ptr(edi + 0x44))?;
                a.fnstsw(word_ptr(edi + 0x46))?;
                a.ret()
            }),
            case("fnsave, the reset FPU, frstor", |a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fnsave(ptr(edi))?;
                a.fld1()?;
                a.fstp(qword_ptr(edi + 0x70))?;
                a.fnstcw(word_ptr(edi + 0x78))?;
                a.fnstsw(word_ptr(edi + 0x7a))?;
                a.frstor(ptr(edi))?;
                a.fstp(qword_ptr(edi + 0x80))?;
                a.fistp(dword_ptr(edi + 0x88))?;
                a.ret()
            }),
            case("16-bit operand size and wait forms", |a| {
                a.fld(qword_ptr(esi + 0x88))?;
                // o16 fnstenv [edi], o16 fldenv [edi]: the 14-byte image.
                a.db(&[0x66, 0xd9, 0x37])?;
                a.fld1()?;
                a.db(&[0x66, 0xd9, 0x27])?;
                // fstenv [edi+0x70] (9B D9 /6) and fsave [edi] (9B DD /6), then the 32-bit
                // frstor of that image.
                a.db(&[0x9b, 0xd9, 0x77, 0x70])?;
                a.db(&[0x9b, 0xdd, 0x37])?;
                a.fldz()?;
                a.frstor(ptr(edi))?;
                // o16 fnsave [edi], o16 frstor [edi]: the 94-byte image.
                a.db(&[0x66, 0xdd, 0x37])?;
                a.fldpi()?;
                a.db(&[0x66, 0xdd, 0x27])?;
                a.fstp(qword_ptr(edi + 0x90))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// rcr by every class of immediate count, on registers and memory of each width: 0 and the
/// width + 1 (masked to 5 bits, modulo width + 1) change nothing, flags included; up to the
/// width itself the operand and CF rotate as one value (runtime ops/shift.rs rcr). CF starts
/// set (esi < edi); each step's CF and OF are kept.
#[test]
fn tc_rcr_counts() {
    const COUNTS: [u32; 14] = [0, 1, 2, 7, 8, 9, 10, 15, 16, 17, 18, 31, 32, 0xc9];
    let mut cases = Vec::new();
    for size in [1, 2, 4] {
        cases.push(case(
            format!("rcr r/m{} by each count", size * 8),
            move |a| {
                a.cmp(esi, edi)?;
                for (k, &n) in COUNTS.iter().enumerate() {
                    let o = 8 * k as i32;
                    match size {
                        1 => {
                            a.mov(al, byte_ptr(esi + o))?;
                            a.rcr(al, n)?;
                            a.mov(byte_ptr(edi + o), al)?;
                            a.rcr(byte_ptr(esi + o + 1), n)?;
                        }
                        2 => {
                            a.mov(ax, word_ptr(esi + o))?;
                            a.rcr(ax, n)?;
                            a.mov(word_ptr(edi + o), ax)?;
                            a.rcr(word_ptr(esi + o + 2), n)?;
                        }
                        _ => {
                            a.mov(eax, dword_ptr(esi + o))?;
                            a.rcr(eax, n)?;
                            a.mov(dword_ptr(edi + o), eax)?;
                            a.rcr(dword_ptr(esi + o + 4), n)?;
                        }
                    }
                    a.setb(byte_ptr(edi + o + 6))?;
                    a.seto(byte_ptr(edi + o + 7))?;
                }
                a.ret()
            },
        ));
    }
    run("tc_rcr_counts", cases, 16);
}

/// The segment register moves (tc's state words, runtime Regs' cs .. ss): push and pop,
/// mov to and from registers and memory, the far pointer loads at both operand sizes, each
/// selector next to another in its word (the harness compares cs .. ss).
#[test]
fn tc_sreg_moves() {
    run(
        "tc_sreg_moves",
        vec![
            case("push and pop segment registers", |a| {
                a.push(es)?;
                a.push(cs)?;
                a.push(gs)?;
                a.pop(es)?;
                a.pop(gs)?;
                a.pop(eax)?;
                a.push(ss)?;
                a.push(ds)?;
                a.pop(fs)?;
                a.pop(ss)?;
                a.push(dword_ptr(esi))?;
                a.pop(ds)?;
                a.ret()
            }),
            case("mov to and from segment registers", |a| {
                a.mov(ecx, es)?;
                a.mov(word_ptr(edi), gs)?;
                a.mov(dword_ptr(edi + 4), ecx)?;
                a.mov(es, eax)?;
                a.mov(gs, word_ptr(esi + 6))?;
                a.mov(ss, esp)?;
                a.mov(edx, ss)?;
                a.mov(word_ptr(edi + 8), es)?;
                a.mov(ds, word_ptr(esi + 0x10))?;
                // o16 mov bx, ds and o16 mov fs, bx (66 8C DB, 66 8E E3).
                a.db(&[0x66, 0x8c, 0xdb])?;
                a.db(&[0x66, 0x8e, 0xe3])?;
                a.ret()
            }),
            case("les, lds, lfs, lgs, lss: m16:32 and m16:16", |a| {
                a.les(ecx, ptr(esi))?;
                a.lgs(edx, ptr(esi + 0x0a))?;
                a.lfs(ebx, ptr(esi + 0x13))?;
                a.lss(eax, ptr(esi + 0x20))?;
                a.lds(ebp, ptr(esi + 0x26))?;
                a.les(cx, ptr(esi + 0x30))?;
                a.lgs(dx, ptr(esi + 0x35))?;
                a.lss(ax, ptr(esi + 0x3a))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// cs:, es: and gs: overrides add no base in 32-bit Windows code (Rust mode's addressing; the
/// harness's selectors have none in the interpreter either). Only loads go through cs (a store
/// through it would fault on hardware).
#[test]
fn tc_segment_overrides() {
    run(
        "tc_segment_overrides",
        vec![case(
            "loads, stores and arithmetic through cs, es, gs",
            |a| {
                a.mov(eax, dword_ptr(esi + 4).gs())?;
                a.add(byte_ptr(edi + 1).gs(), al)?;
                a.mov(ecx, dword_ptr(esi + 8).es())?;
                a.mov(dword_ptr(edi + 0x10).es(), ecx)?;
                a.add(edx, dword_ptr(esi + ebx * 4 + 0x20).cs())?;
                a.mov(word_ptr(edi + 0x14).es(), dx)?;
                a.lea(ebx, ptr(esi + 0x40).gs())?;
                a.push(dword_ptr(esi + 0x18).es())?;
                a.pop(dword_ptr(edi + 0x18).gs())?;
                a.ret()
            },
        )],
        16,
    );
}

/// loop, loope and loopne (ecx): ecx counts down with the flags kept, and loope/loopne stop on
/// ZF as well (a scan for a byte, a compare of two runs); ecx = 1 falls through at once.
#[test]
fn tc_loops() {
    run(
        "tc_loops",
        vec![
            case("loop: a sum, then ecx = 1", |a| {
                let mut l = a.create_label();
                let mut m = a.create_label();
                a.mov(ecx, 37)?;
                a.xor(eax, eax)?;
                a.cmp(esi, edi)?;
                a.set_label(&mut l)?;
                a.add(eax, dword_ptr(esi + ecx * 4))?;
                a.loop_(l)?;
                a.mov(dword_ptr(edi), eax)?;
                a.setb(byte_ptr(edi + 4))?;
                a.mov(ecx, 1)?;
                a.set_label(&mut m)?;
                a.inc(edx)?;
                a.loop_(m)?;
                a.ret()
            }),
            case("loopne: scan for a byte", |a| {
                let mut l = a.create_label();
                a.mov(ecx, 0x40)?;
                a.mov(ebx, esi)?;
                a.mov(al, byte_ptr(esi + 0x17))?;
                a.set_label(&mut l)?;
                a.inc(ebx)?;
                a.cmp(byte_ptr(ebx), al)?;
                a.loopne(l)?;
                a.sete(byte_ptr(edi))?;
                a.ret()
            }),
            case("loope: compare two runs", |a| {
                let mut l = a.create_label();
                a.mov(ecx, 0x20)?;
                a.xor(ebx, ebx)?;
                a.set_label(&mut l)?;
                a.mov(al, byte_ptr(esi + ebx))?;
                a.inc(ebx)?;
                a.cmp(al, byte_ptr(esi + ebx + 0x3f))?;
                a.loope(l)?;
                a.setne(byte_ptr(edi))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// bt, bts, btr, btc: register and immediate offsets (taken modulo the width) into registers
/// and memory of 16 and 32 bits, and bit-string offsets into memory (positive, negative, a
/// 16-bit register's as an i16). CF is the bit; the other flags stay (set by the cmp first).
#[test]
fn tc_bit_tests() {
    run(
        "tc_bit_tests",
        vec![
            case("registers, by register and immediate", |a| {
                a.cmp(esi, edi)?;
                a.mov(eax, dword_ptr(esi + 4))?;
                a.mov(ebx, dword_ptr(esi + 8))?;
                a.bt(eax, 3)?;
                a.setb(byte_ptr(edi))?;
                a.bts(eax, 37)?;
                a.setb(byte_ptr(edi + 1))?;
                a.mov(ecx, 0x4d)?;
                a.btr(ebx, ecx)?;
                a.setb(byte_ptr(edi + 2))?;
                a.btc(bx, 17)?;
                a.setb(byte_ptr(edi + 3))?;
                a.mov(dx, 0x23)?;
                a.bts(ax, dx)?;
                a.setb(byte_ptr(edi + 4))?;
                a.btc(eax, ebx)?;
                a.sete(byte_ptr(edi + 5))?;
                a.sets(byte_ptr(edi + 6))?;
                a.seto(byte_ptr(edi + 7))?;
                a.ret()
            }),
            case("memory, by immediate", |a| {
                a.cmp(edi, esi)?;
                a.bts(dword_ptr(edi + 0x10), 37)?;
                a.setb(byte_ptr(edi))?;
                a.btr(word_ptr(esi + 4), 3)?;
                a.setb(byte_ptr(edi + 1))?;
                a.btc(dword_ptr(esi + 8), 31)?;
                a.setb(byte_ptr(edi + 2))?;
                a.bt(word_ptr(esi + 0x0e), 0x1f)?;
                a.setb(byte_ptr(edi + 3))?;
                a.ret()
            }),
            case("bit strings: positive, negative and 16-bit offsets", |a| {
                a.mov(eax, 100)?;
                a.bts(dword_ptr(edi + 0x20), eax)?;
                a.setb(byte_ptr(edi))?;
                a.mov(eax, -5i32 as u32)?;
                a.btc(dword_ptr(edi + 0x20), eax)?;
                a.setb(byte_ptr(edi + 1))?;
                a.mov(ebx, 0xffff_ffe1u32)?;
                a.btr(word_ptr(edi + 0x40), bx)?;
                a.setb(byte_ptr(edi + 2))?;
                a.mov(ecx, 0x39)?;
                a.bt(dword_ptr(esi + 0x10), ecx)?;
                a.setb(byte_ptr(edi + 3))?;
                a.bts(dword_ptr(esp - 0x40), ecx)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// bsf, bsr and tzcnt: 32- and 16-bit, register and memory sources, a zero source (bsf/bsr:
/// ZF and the destination kept; tzcnt: the width and CF), the other flags kept from a cmp.
#[test]
fn tc_bit_scans() {
    run(
        "tc_bit_scans",
        vec![
            case("bsf and bsr, nonzero and zero sources", |a| {
                a.cmp(esi, edi)?;
                a.mov(eax, dword_ptr(esi + 4))?;
                a.or(eax, 0x100)?;
                a.cmp(edi, esi)?;
                a.mov(ebx, 0x1234_5678)?;
                a.bsf(ebx, eax)?;
                a.mov(dword_ptr(edi), ebx)?;
                a.mov(ecx, 0x7777_7777)?;
                a.bsr(ecx, eax)?;
                a.mov(dword_ptr(edi + 4), ecx)?;
                a.bsr(ebx, dword_ptr(esi + 8))?;
                a.mov(dword_ptr(edi + 8), ebx)?;
                a.mov(dword_ptr(edi + 0x10), 0)?;
                a.bsf(edx, dword_ptr(edi + 0x10))?;
                a.setz(byte_ptr(edi + 0x0c))?;
                a.mov(ebx, 0)?;
                a.bsr(ecx, ebx)?;
                a.setz(byte_ptr(edi + 0x0d))?;
                a.ret()
            }),
            case("16-bit bsf and bsr", |a| {
                a.cmp(esi, edi)?;
                a.mov(eax, 0xffff_8000u32)?;
                a.mov(edx, 0x5555_5555)?;
                a.bsr(dx, ax)?;
                a.mov(dword_ptr(edi), edx)?;
                a.bsf(bx, word_ptr(esi + 12))?;
                a.mov(dword_ptr(edi + 4), ebx)?;
                a.mov(eax, 0x0001_0000)?;
                a.bsf(cx, ax)?;
                a.setz(byte_ptr(edi + 8))?;
                a.ret()
            }),
            case("tzcnt, nonzero and zero, 32- and 16-bit", |a| {
                a.cmp(esi, edi)?;
                a.tzcnt(eax, dword_ptr(esi + 4))?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(dword_ptr(edi + 0x10), 0)?;
                a.tzcnt(ebx, dword_ptr(edi + 0x10))?;
                a.setb(byte_ptr(edi + 4))?;
                a.setz(byte_ptr(edi + 5))?;
                a.mov(ecx, 0xffff_0000u32)?;
                a.tzcnt(cx, cx)?;
                a.setb(byte_ptr(edi + 6))?;
                a.mov(edx, 1)?;
                a.tzcnt(dx, dx)?;
                a.setz(byte_ptr(edi + 7))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// haddps and hsubps: register and memory sources, a register with itself, the harness's NaNs
/// and infinities among the lanes (SSE's first-operand NaN rule).
#[test]
fn tc_horizontal() {
    run(
        "tc_horizontal",
        vec![case("haddps, hsubps", |a| {
            a.haddps(xmm0, xmm1)?;
            a.hsubps(xmm2, xmmword_ptr(esi))?;
            a.haddps(xmm3, xmm3)?;
            a.hsubps(xmm4, xmm5)?;
            a.haddps(xmm6, xmmword_ptr(esi + 0x30))?;
            a.ret()
        })],
        16,
    );
}

/// Singles to integers, rounded (cvtps2dq, cvtss2si: ties to even) and truncated (cvttps2dq):
/// halves, values next to 2^31, out of range and the harness's NaNs and infinities.
#[test]
fn tc_round_conversions() {
    const VALS: [u32; 12] = [
        0x4020_0000, // 2.5
        0x3f00_0000, // 0.5
        0xbf00_0000, // -0.5
        0x4060_0000, // 3.5
        0xc020_0000, // -2.5
        0x5015_02f9, // 1e10
        0x4eff_ffff, // 2^31 - 128
        0xcf00_0000, // -2^31
        0x3fbf_ffff, // 1.4999999
        0xcf32_d05e, // -3e9
        0x3fc0_0000, // 1.5
        0xbfc0_0001, // -1.5000001
    ];
    run(
        "tc_round_conversions",
        vec![case("cvtps2dq, cvttps2dq, cvtss2si", |a| {
            for (k, &v) in VALS.iter().enumerate() {
                a.mov(dword_ptr(edi + 4 * k as i32), v)?;
            }
            a.cvtps2dq(xmm0, xmmword_ptr(edi))?;
            a.cvtps2dq(xmm1, xmmword_ptr(edi + 16))?;
            a.cvttps2dq(xmm2, xmmword_ptr(edi + 32))?;
            a.cvtps2dq(xmm3, xmm4)?;
            a.cvttps2dq(xmm5, xmm6)?;
            for k in 0..12 {
                a.cvtss2si(eax, dword_ptr(edi + 4 * k))?;
                a.mov(dword_ptr(edi + 0x40 + 4 * k), eax)?;
            }
            a.cvtss2si(ebx, xmm7)?;
            a.ret()
        })],
        16,
    );
}

/// packssdw's XMM form: the destination's four dwords, then the source's, each to a word with
/// signed saturation (the harness's 0x7fff, -1, 0x12345678, NaN bits among them).
#[test]
fn tc_packssdw_xmm() {
    run(
        "tc_packssdw_xmm",
        vec![case("packssdw xmm, xmm/m128", |a| {
            a.packssdw(xmm0, xmm1)?;
            a.packssdw(xmm2, xmmword_ptr(esi + 0x20))?;
            a.packssdw(xmm3, xmm3)?;
            a.ret()
        })],
        16,
    );
}

/// MMX in tc functions (mm0-7 in its locals, copied from and to the runtime's CPU::mmx): moves,
/// the packed integer ops, the conversions from singles (rounded and truncated), movntq,
/// emms and the fences; and mm registers live across a call that changes others (the callee
/// runs in the interpreter).
#[test]
fn tc_mmx() {
    let cases = vec![
        fun(
            "moves, packed ops, conversions, movntq, emms, fences",
            b(|a| {
                a.movq(mm0, qword_ptr(esi))?;
                a.movq(mm1, mm2)?;
                a.paddd(mm0, mm1)?;
                a.packssdw(mm3, qword_ptr(esi + 8))?;
                a.cvtps2pi(mm4, xmm0)?;
                a.cvttps2pi(mm5, qword_ptr(esi + 0x10))?;
                a.mov(dword_ptr(edi + 0x60), 0x4020_0000)?;
                a.mov(dword_ptr(edi + 0x64), 0xbfc0_0000u32)?;
                a.cvtps2pi(mm6, qword_ptr(edi + 0x60))?;
                a.movntq(qword_ptr(edi + 0x40), mm0)?;
                a.sfence()?;
                a.movd(eax, mm3)?;
                a.movd(mm7, ecx)?;
                a.psubw(mm7, mm4)?;
                a.lfence()?;
                a.mfence()?;
                a.movq(qword_ptr(edi + 0x48), mm7)?;
                a.emms()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "mm registers across a call",
            b(|a| {
                a.movq(mm0, qword_ptr(esi))?;
                a.paddw(mm1, mm0)?;
                a.call(CODE as u64 + 2 * SPAN as u64)?;
                a.paddd(mm2, mm1)?;
                a.movq(qword_ptr(edi), mm2)?;
                a.ret()
            }),
            vec![b(|a| {
                a.movq(mm2, qword_ptr(esi + 0x18))?;
                a.pxor(mm3, mm3)?;
                a.ret()
            })],
        ),
    ];
    check("tc_mmx", cases, 16);
}

/// xchg with memory under TC_ATOMICS (the atomic swap, `tcir_xchg`), at each width, with loads
/// after it of what it wrote (the forwarding is dropped); and mfence's fence.
#[test]
fn tc_xchg_atomic() {
    let f = fun(
        "xchg m8/m16/m32 atomically",
        b(|a| {
            a.mov(eax, dword_ptr(esi + 4))?;
            a.xchg(dword_ptr(edi), eax)?;
            a.mov(ecx, dword_ptr(edi))?;
            a.xchg(word_ptr(esi + 0x0a), bx)?;
            a.xchg(byte_ptr(edi + 7), dl)?;
            // The prefix changes nothing.
            a.lock().xchg(dword_ptr(edi + 0x14), edx)?;
            a.add(edx, dword_ptr(edi + 0x14))?;
            a.mfence()?;
            a.add(ecx, dword_ptr(esi + 0x0a))?;
            a.xchg(dword_ptr(esp - 8), ecx)?;
            a.mov(dword_ptr(edi + 0x10), ecx)?;
            a.ret()
        }),
        Vec::new(),
    );
    let cases = vec![Fun { atomics: true, ..f }];
    check("tc_xchg_atomic", cases, 16);
}

/// The counted build (TC_IR_COUNT, issue 2693): every instruction run is counted once, as
/// inline or helper, across a loop, segments cut by a call (its callee interpreted), helpers
/// (the atomic xchg) and a divide.
#[test]
fn tc_count() {
    let f = fun(
        "a loop with a call, a helper and a divide",
        b(|a| {
            let mut top = a.create_label();
            a.mov(ecx, 3)?;
            a.set_label(&mut top)?;
            a.add(eax, dword_ptr(esi))?;
            a.xchg(dword_ptr(edi), ebx)?;
            a.call(CODE as u64 + SPAN as u64)?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.xor(edx, edx)?;
            a.mov(ebx, 7)?;
            a.div(ebx)?;
            a.mov(dword_ptr(edi + 4), eax)?;
            a.ret()
        }),
        vec![b(|a| {
            a.add(ebx, dword_ptr(esi + 4))?;
            a.ret()
        })],
    );
    let cases = vec![Fun {
        atomics: true,
        count: Some(3),
        ..f
    }];
    check("tc_count", cases, 8);
}
