//! x87 fld/fst/fstp of singles, doubles and st(i) (ir::X87; Crysis: fld 8.6 M, fstp 8.6 M
//! fallbacks at f2d2011c).
//!
//! `x87_hardware`: the conversions against the host CPU's own x87 (fld m32/m64, fstp m32/m64),
//! from signs, zeros, infinities, quiet and signalling NaNs with payloads, denormals and values
//! that round (Intel SDM vol. 1, 4.8.3.4 and table 4-7: a signalling NaN loads quiet with its
//! payload; vol. 1 4.8.4: a store rounds to nearest), the JIT and the interpreter both. A double's
//! signalling NaN loads and stores quiet too (deusex-web issue 2190: both moved it as raw bits).
//! `x87_store_snan`: fst/fstp m64 of an st(0) that holds a signalling NaN stores it quiet (vol. 1
//! 4.8.3.4 with IM masked, the reset state; such a value comes from frstor or the like).
//!
//! `x87_stack`: the stack rules against the interpreter (`diff_run`, which compares the x87 stack),
//! from every top 0..=8 (a push at 0 and a pop at 8 do nothing; st(i) past the end is st[7]), with
//! fallbacks (fsqrt, fchs) between lowered ops.
//!
//! `x87_int_lowered` and `x87_int`: fild m16/m32/m64, fist/fistp m16/m32, fistp m64, fxch st(i)
//! (and its DD/DF aliases), fldcw, fnstcw, fstcw (wait + fnstcw) and wait lower with no fallback
//! and match the interpreter (`diff_run`, which compares the control word too) in each rounding
//! mode, from every top 0..=8: ties, the i16/i32/i64 edges, huge values, infinities, NaNs; frndint
//! and fninit fallbacks between (Abe: fistp 9.86 M, fild 9.62 M, fxch 4.73 M, wait 0.83 M,
//! fldcw 0.83 M, fnstcw 0.42 M fallbacks a run).
//!
//! `x87_arith_lowered` and `x87_arith`: fadd, fsub, fsubr, fmul, fdiv, fdivr in the m32fp,
//! m64fp, st(0)/st(i), st(i)/st(0) and popping forms lower with no fallback and match the
//! interpreter (plain f64 arithmetic, NaN results as its x86 host's) on both engines, from every
//! top, over every pair of F64S (HBM: fmul 939 M, faddp 434 M, fadd 212 M, fsub 205 M fallbacks).
//!
//! `x87_com_lowered` and `x87_com`: fcom, fcomp, fucom, fucomp (m32fp, m64fp, st(i) and the
//! aliases), fcompp, fucompp and fnstsw ax/m16 lower with no fallback and match the interpreter
//! (runtime fpu.rs FPU::compared and FPU::status; `diff_run` compares the condition codes), with
//! an fxam fallback between (HBM: fnstsw 141 M, fcomp 107 M fallbacks).

use iced_x86::code_asm::*;
use runtime::Flags;

use runtime::interp_api::{Flow, step_instr};

use crate::tests_exec::{Asm, CODE, DATA, DONE, SPAN, STACK, case, put, test_ctx};
use crate::{Ent, Jit, diff_run, front};

/// Singles of interest (bits).
const F32S: [u32; 14] = [
    0x3f80_0000,
    0xbfc0_0000,
    0x0000_0000,
    0x8000_0000,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0000,
    0xffc1_2345,
    0x7f80_0001,
    0xffa0_0003,
    0x0000_0001,
    0x807f_ffff,
    0x7f7f_ffff,
    0x4049_0fdb,
];

/// Doubles of interest (bits): the above's kinds, plus values a single can't hold (rounding,
/// overflow to infinity, underflow to a denormal or zero).
pub(crate) const F64S: [u64; 16] = [
    0x3ff0_0000_0000_0000,
    0xbff8_0000_0000_0000,
    0x0000_0000_0000_0000,
    0x8000_0000_0000_0000,
    0x7ff0_0000_0000_0000,
    0xfff0_0000_0000_0000,
    0x7ff8_0000_0000_0000,
    0xfff8_1234_5678_9abc,
    0x7ff0_0000_0000_0001,
    0xfff4_0000_dead_beef,
    0x3ff0_0000_1000_0000,
    0x3ff0_0000_3000_0000,
    0x47ef_ffff_f000_0000,
    0x7fef_ffff_ffff_ffff,
    0x36a0_0000_0000_0000,
    0x0000_0000_0000_0001,
];

/// The interpreter from `pc` to the case's `ret`.
fn interp(ctx: &mut runtime::Context, mut pc: u32) {
    for _ in 0..16 {
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let mut d =
            iced_x86::Decoder::with_ip(32, &bytes, pc as u64, iced_x86::DecoderOptions::NONE);
        let ins = d.decode();
        match step_instr(ctx, &ins) {
            Flow::Next => pc = ins.next_ip32(),
            Flow::Ret(_) => return,
            _ => panic!("{pc:#x}: not straight-line"),
        }
    }
    panic!("no ret");
}

/// The hardware cases: (name, guest code from [esi] to [esi+8], host run).
fn hw_cases() -> Vec<(String, Asm)> {
    vec![
        case("fld m32; fstp m32", |a| {
            a.fld(dword_ptr(esi))?;
            a.fstp(dword_ptr(esi + 8))?;
            a.ret()
        }),
        case("fld m32; fstp m64", |a| {
            a.fld(dword_ptr(esi))?;
            a.fstp(qword_ptr(esi + 8))?;
            a.ret()
        }),
        case("fld m64; fstp m32", |a| {
            a.fld(qword_ptr(esi))?;
            a.fstp(dword_ptr(esi + 8))?;
            a.ret()
        }),
        case("fld m64; fst m64; fstp", |a| {
            a.fld(qword_ptr(esi))?;
            a.fst(qword_ptr(esi + 8))?;
            a.fstp(st0)?;
            a.ret()
        }),
    ]
}

/// Case `k` on the host's x87: the 8 bytes at `q` after it, from `src` at `p`.
#[cfg(target_arch = "x86_64")]
fn hw(k: usize, src: u64) -> u64 {
    use std::arch::asm;
    let (s, mut d) = (src, 0u64);
    let (p, q): (*const u64, *mut u64) = (&s, &mut d);
    // SAFETY: p and q point at live locals; each case leaves the x87 stack as it found it.
    unsafe {
        match k {
            0 => asm!("fld dword ptr [{p}]", "fstp dword ptr [{q}]", p = in(reg) p, q = in(reg) q),
            1 => asm!("fld dword ptr [{p}]", "fstp qword ptr [{q}]", p = in(reg) p, q = in(reg) q),
            2 => asm!("fld qword ptr [{p}]", "fstp dword ptr [{q}]", p = in(reg) p, q = in(reg) q),
            _ => asm!("fld qword ptr [{p}]", "fstp qword ptr [{q}]", p = in(reg) p, q = in(reg) q),
        }
        std::ptr::read_volatile(q)
    }
}

/// Compile `cases` at CODE + k * SPAN, on the NaN-canonicalising engine if `canon`.
pub(crate) fn compiled(
    cases: &[(String, Asm)],
    canon: bool,
) -> (runtime::Context, Jit, Vec<usize>) {
    let mut ctx = test_ctx(cases.len() as u32);
    let mut heads = Vec::new();
    for (k, (name, f)) in cases.iter().enumerate() {
        let at = CODE + k as u32 * SPAN;
        put(&mut ctx, at, name, f);
        heads.push(at);
    }
    let mut j = if canon {
        Jit::new_in(&ctx, crate::tests_exec::canon_engine())
    } else {
        Jit::new(&ctx)
    }
    .expect("a state slot");
    j.log_stores = true;
    j.sync = true;
    j.pending = heads.clone();
    while !j.pending.is_empty() {
        j.compile_batch(&ctx);
        j.collect(true);
    }
    let idx = cases
        .iter()
        .zip(&heads)
        .map(|((name, _), h)| match j.map.get(h) {
            Some(&Ent::Done(i)) => i,
            _ => panic!("{name}: not compiled"),
        })
        .collect();
    (ctx, j, idx)
}

#[cfg(target_arch = "x86_64")]
#[test]
fn x87_hardware() {
    let _serial = crate::tests_exec::serial();
    let cases = hw_cases();
    for (name, f) in &cases {
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, name, f);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| (CODE..CODE + SPAN).contains(&a);
        let fm = front::form(CODE, &read, &plain).expect("region");
        assert_eq!(front::lower(&fm).1.fallbacks, 0, "{name}: falls back");
    }
    let mut bad = Vec::new();
    let mut n = 0;
    // The plain engine, and one whose wasm NaN results are canonical (as some hosts' are), which
    // the x86 NaN bits must win over.
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for (k, ((name, _), &i)) in cases.iter().zip(&idx).enumerate() {
            let srcs: Vec<u64> = if k < 2 {
                F32S.iter().map(|&b| b as u64 | 0x5555_5555 << 32).collect()
            } else {
                F64S.to_vec()
            };
            for src in srcs {
                let r = &mut ctx.cpu.regs;
                (r.esi, r.esp) = (DATA, STACK);
                ctx.cpu.flags = Flags::from_bits_retain(0x2);
                ctx.cpu.fpu = Default::default();
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<u64>(DATA, src);
                ctx.memory.write::<u64>(DATA + 8, 0);
                let _ = j.exec(&mut ctx, i);
                let got = ctx.memory.read::<u64>(DATA + 8);
                let want = hw(k, src);
                n += 1;
                if got != want {
                    bad.push(format!(
                        "{name} (canon {canon}): {src:#018x} -> {got:#018x}, hw {want:#018x}"
                    ));
                }
                // The interpreter, from the same state.
                if !canon {
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.esp) = (DATA, STACK);
                    ctx.cpu.fpu = Default::default();
                    ctx.memory.write::<u64>(DATA, src);
                    ctx.memory.write::<u64>(DATA + 8, 0);
                    interp(&mut ctx, CODE + k as u32 * SPAN);
                    let got = ctx.memory.read::<u64>(DATA + 8);
                    if got != want {
                        bad.push(format!(
                            "{name} (interpreter): {src:#018x} -> {got:#018x}, hw {want:#018x}"
                        ));
                    }
                }
                if ctx.cpu.fpu.st_top != 8 {
                    bad.push(format!("{name}: {src:#018x}: top {}", ctx.cpu.fpu.st_top));
                }
            }
        }
    }
    assert!(n > 100, "{n} compared");
    assert!(
        bad.is_empty(),
        "{} wrong: {}",
        bad.len(),
        bad[..bad.len().min(8)].join("; ")
    );
}

/// fst/fstp m64 of an st(0) holding a signalling NaN: stored quiet, the payload and sign kept
/// (Intel SDM vol. 1 4.8.3.4: an SNaN operand with the invalid-operation exception masked gives
/// the QNaN, the SNaN with its top fraction bit set). Other values store as they are. The JIT on
/// both engines, and the interpreter.
#[test]
fn x87_store_snan() {
    let _serial = crate::tests_exec::serial();
    let cases = vec![
        case("fst m64; fstp", |a| {
            a.fst(qword_ptr(esi + 8))?;
            a.fstp(st0)?;
            a.ret()
        }),
        case("fstp m64", |a| {
            a.fstp(qword_ptr(esi + 8))?;
            a.ret()
        }),
    ];
    let quiet = |b: u64| {
        let nan = b & 0x7ff0_0000_0000_0000 == 0x7ff0_0000_0000_0000 && b << 12 != 0;
        if nan { b | 1 << 51 } else { b }
    };
    let srcs = [
        0x7ff0_0000_0000_0001u64,
        0xfff4_0000_dead_beef,
        0x7ff7_ffff_ffff_ffff,
        0xfff0_0000_8000_0000,
        0x7ff8_0000_0000_0001,
        0x7ff0_0000_0000_0000,
        0x3ff0_0000_0000_0001,
    ];
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for (k, ((name, _), &i)) in cases.iter().zip(&idx).enumerate() {
            for src in srcs {
                for jit in [true, false] {
                    if !jit && canon {
                        continue;
                    }
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.esp) = (DATA, STACK);
                    ctx.cpu.flags = Flags::from_bits_retain(0x2);
                    ctx.cpu.fpu = Default::default();
                    ctx.cpu.fpu.push(f64::from_bits(src));
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u64>(DATA + 8, 0);
                    if jit {
                        let _ = j.exec(&mut ctx, i);
                    } else {
                        interp(&mut ctx, CODE + k as u32 * SPAN);
                    }
                    let got = ctx.memory.read::<u64>(DATA + 8);
                    if got != quiet(src) {
                        bad.push(format!(
                            "{name} ({}): {src:#018x} -> {got:#018x}, want {:#018x}",
                            if jit {
                                if canon { "jit canon" } else { "jit" }
                            } else {
                                "interpreter"
                            },
                            quiet(src)
                        ));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} wrong: {}", bad.len(), bad.join("; "));
}

/// Stack rules against the interpreter, from every top and the st values below.
#[test]
fn x87_stack() {
    let _serial = crate::tests_exec::serial();
    let cases = vec![
        case("fld st(i); fst st(i); fstp st(i)", |a| {
            a.fld(st1)?;
            a.fst(st3)?;
            a.fld(st7)?;
            a.fstp(st2)?;
            a.fstp(qword_ptr(esi + 8))?;
            a.ret()
        }),
        case("pushes and pops past the ends", |a| {
            a.fld(dword_ptr(esi))?;
            a.fld(qword_ptr(esi))?;
            a.fld(st0)?;
            a.fstp(dword_ptr(esi + 8))?;
            a.fstp(qword_ptr(esi + 16))?;
            a.fstp(dword_ptr(esi + 24))?;
            a.fstp(st0)?;
            a.fstp(st0)?;
            a.ret()
        }),
        case("a pop at the bottom, then a push", |a| {
            a.fstp(st0)?;
            a.fstp(st0)?;
            a.fld(dword_ptr(esi))?;
            a.fst(dword_ptr(esi + 8))?;
            a.ret()
        }),
        case("fsqrt, fchs (fallbacks) between", |a| {
            a.fld(dword_ptr(esi))?;
            a.fsqrt()?;
            a.fst(dword_ptr(esi + 8))?;
            a.fld(st2)?;
            a.fchs()?;
            a.fstp(qword_ptr(esi + 16))?;
            a.ret()
        }),
    ];
    let (mut ctx, mut j, idx) = compiled(&cases, false);
    let vals: [u64; 8] = [
        0x3ff0_0000_0000_0000,
        0xc000_0000_0000_0000,
        0x7ff8_0000_0000_0001,
        0x4008_0000_0000_0000,
        0x8000_0000_0000_0000,
        0x3fd5_5555_5555_5555,
        0x7ff0_0000_0000_0000,
        0x4010_0000_0000_0000,
    ];
    let mut runs = 0;
    for ((name, _), &i) in cases.iter().zip(&idx) {
        for top in 0..=8usize {
            for (m, &src) in F64S.iter().enumerate().step_by(3) {
                let r = &mut ctx.cpu.regs;
                (r.esi, r.esp) = (DATA, STACK);
                ctx.cpu.flags = Flags::from_bits_retain(0x2);
                ctx.cpu.fpu = Default::default();
                ctx.cpu.fpu.st_top = top;
                for (k, v) in ctx.cpu.fpu.st.iter_mut().enumerate() {
                    *v = f64::from_bits(vals[(k + m) % 8]);
                }
                ctx.memory.write::<u32>(STACK, DONE);
                ctx.memory.write::<u64>(DATA, src);
                for w in 1..4 {
                    ctx.memory.write::<u64>(DATA + 8 * w, 0);
                }
                let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
                assert!(
                    bad.is_empty(),
                    "{name}, top {top}, src {src:#x}: {}",
                    bad.join("; ")
                );
                assert!(x.instrs > 0, "{name}: ran nothing");
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 4 * 9 * 6);
}

/// fist/fistp sources (bits): zeros, ties (positive and negative, to even and odd), the edges
/// of i16/i32/i64 either side, values a double holds only as even integers, huge values,
/// infinities, quiet and signalling NaNs, denormals.
fn fist_srcs() -> Vec<u64> {
    let f = [
        0.0f64,
        -0.0,
        0.5,
        -0.5,
        1.5,
        -1.5,
        2.5,
        -2.5,
        -3.5,
        0.499_999_999_999_999_94,
        -0.499_999_999_999_999_94,
        32767.5,
        -32768.5,
        32768.5,
        -32769.0,
        32768.0,
        -32768.0,
        32767.0,
        2147483647.5,
        -2147483648.5,
        2147483648.0,
        -2147483649.0,
        2147483647.0,
        4503599627370497.0,
        9.223372036854775808e18,
        -9.223372036854775808e18,
        1e10,
        -1e10,
        1e300,
        -1e300,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut v: Vec<u64> = f.iter().map(|x| x.to_bits()).collect();
    v.extend([
        0x43df_ffff_ffff_ffff, // the largest double below 2^63
        0xc3df_ffff_ffff_ffff,
        0xc3e0_0000_0000_0001, // just below -2^63
        0x7ff8_0000_0000_0000,
        0xfff8_1234_5678_9abc,
        0x7ff0_0000_0000_0001,
        0xfff4_0000_dead_beef,
        0x0000_0000_0000_0001,
        0x8000_0000_0000_0001,
    ]);
    v
}

/// fild sources: the low 2, 4 or 8 bytes are the integer. i16/i32/i64 extremes and their
/// neighbours, and i64s a double can't hold (2^53 + 1 and 2^53 + 3 are ties, to even).
const FILD_SRCS: [u64; 18] = [
    0,
    1,
    u64::MAX,
    0x7fff,
    0x8000,
    0xffff_8000,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff_8000_0000,
    0x7fff_ffff_ffff_ffff,
    0x8000_0000_0000_0000,
    0x8000_0000_0000_0001,
    (1 << 53) + 1,
    (1 << 53) + 3,
    (1u64 << 53).wrapping_add(1).wrapping_neg(),
    0x1234_5678_9abc_def0,
    0x0000_0001_0000_0000,
    0x7fff_ffff_ffff_fdff,
];

/// fild, fist/fistp, fxch, fldcw/fnstcw/fstcw and wait: the forms the front end lowers (none
/// may fall back), as (name, code, sources). The code reads [esi] (the source) and [esi+32] (a
/// control word) and writes [esi+8..esi+32].
fn int_cases() -> Vec<(String, Asm, bool)> {
    let fist = true;
    vec![
        {
            let (n, c) = case("fldcw; fld; fist m16, m32; fistp m64; fnstcw", |a| {
                a.fldcw(word_ptr(esi + 32))?;
                a.fld(qword_ptr(esi))?;
                a.fist(word_ptr(esi + 8))?;
                a.fist(dword_ptr(esi + 12))?;
                a.fistp(qword_ptr(esi + 16))?;
                a.fnstcw(word_ptr(esi + 24))?;
                a.ret()
            });
            (n, c, fist)
        },
        {
            // The rounding mode is ctx's (no fldcw): the host's copy in.
            let (n, c) = case("fld; fld st0; fistp m16; fistp m32", |a| {
                a.fld(qword_ptr(esi))?;
                a.fld(st0)?;
                a.fistp(word_ptr(esi + 8))?;
                a.fistp(dword_ptr(esi + 12))?;
                a.ret()
            });
            (n, c, fist)
        },
        {
            let (n, c) = case("fild m16, m32, m64", |a| {
                a.fild(word_ptr(esi))?;
                a.fild(dword_ptr(esi))?;
                a.fild(qword_ptr(esi))?;
                a.fstp(qword_ptr(esi + 8))?;
                a.fstp(qword_ptr(esi + 16))?;
                a.fstp(qword_ptr(esi + 24))?;
                a.ret()
            });
            (n, c, !fist)
        },
        {
            let (n, c) = case("fild m64; fistp m64; fild m32; fistp m16", |a| {
                a.fild(qword_ptr(esi))?;
                a.fistp(qword_ptr(esi + 8))?;
                a.fild(dword_ptr(esi))?;
                a.fistp(word_ptr(esi + 16))?;
                a.ret()
            });
            (n, c, !fist)
        },
        {
            let (n, c) = case("fxch st(1..7) and its aliases", |a| {
                a.fld(qword_ptr(esi))?;
                a.fxch(st0, st1)?;
                a.fxch(st0, st2)?;
                a.fxch(st0, st3)?;
                a.fxch(st0, st4)?;
                a.fxch(st0, st5)?;
                a.fxch(st0, st6)?;
                a.fxch(st0, st7)?;
                a.fxch(st0, st0)?;
                a.db(&[0xdd, 0xca])?; // fxch st(2), DD C8+i
                a.db(&[0xdf, 0xcd])?; // fxch st(5), DF C8+i
                a.fstp(qword_ptr(esi + 8))?;
                a.fxch(st0, st7)?;
                a.ret()
            });
            (n, c, fist)
        },
        {
            // fstcw is wait + fnstcw.
            let (n, c) = case("wait; fstcw; fldcw; fnstcw", |a| {
                a.wait()?;
                a.fstcw(word_ptr(esi + 8))?;
                a.fldcw(word_ptr(esi + 32))?;
                a.wait()?;
                a.fnstcw(word_ptr(esi + 10))?;
                a.ret()
            });
            (n, c, fist)
        },
    ]
}

/// The same with fallbacks between: frndint reads the control word fldcw set, fninit resets it
/// (fnstcw after must see the reset), fchs works on the stack fild made.
fn int_fallback_cases() -> Vec<(String, Asm, bool)> {
    vec![
        {
            let (n, c) = case(
                "fldcw; frndint (fallback); fistp; fstcw; fninit (fallback); fnstcw",
                |a| {
                    a.fldcw(word_ptr(esi + 32))?;
                    a.fld(qword_ptr(esi))?;
                    a.frndint()?;
                    a.fist(dword_ptr(esi + 8))?;
                    a.fstp(qword_ptr(esi + 16))?;
                    a.fstcw(word_ptr(esi + 24))?;
                    a.fninit()?;
                    a.fnstcw(word_ptr(esi + 26))?;
                    a.fld(qword_ptr(esi))?;
                    a.fistp(dword_ptr(esi + 28))?;
                    a.ret()
                },
            );
            (n, c, true)
        },
        {
            let (n, c) = case("fild; fchs (fallback); fxch; fistp", |a| {
                a.fild(dword_ptr(esi))?;
                a.fld(qword_ptr(esi))?;
                a.fchs()?;
                a.fxch(st0, st1)?;
                a.fistp(dword_ptr(esi + 8))?;
                a.fistp(qword_ptr(esi + 16))?;
                a.ret()
            });
            (n, c, true)
        },
    ]
}

/// The lowered forms leave nothing to the interpreter.
#[test]
fn x87_int_lowered() {
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    for (name, f, _) in &int_cases() {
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

/// fild, fist/fistp, fxch, fldcw/fnstcw and wait against the interpreter (`diff_run`, which
/// compares the x87 stack and the control word), in each rounding mode (fldcw's, and ctx's
/// for the code without one), from every top 0..=8.
#[test]
fn x87_int() {
    let _serial = crate::tests_exec::serial();
    let mut named = Vec::new();
    let mut kinds = Vec::new();
    for (n, c, is_fist) in int_cases().into_iter().chain(int_fallback_cases()) {
        named.push((n, c));
        kinds.push(is_fist);
    }
    let (mut ctx, mut j, idx) = compiled(&named, false);
    let vals: [u64; 8] = [
        0x4004_0000_0000_0000, // 2.5
        0xbff8_0000_0000_0000, // -1.5
        0x7ff8_0000_0000_0001,
        0x41e0_0000_0000_0000, // 2^31
        0x8000_0000_0000_0000,
        0x3fe0_0000_0000_0000, // 0.5
        0xfff0_0000_0000_0000,
        0x40df_ffe0_0000_0000, // 32767.5
    ];
    let fist = fist_srcs();
    let mut runs = 0;
    let mut bad = Vec::new();
    for (((name, _), &i), &is_fist) in named.iter().zip(&idx).zip(&kinds) {
        let srcs: &[u64] = if is_fist { &fist } else { &FILD_SRCS };
        for rc in 0..4u16 {
            for top in 0..=8usize {
                for (m, &src) in srcs.iter().enumerate() {
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.esp) = (DATA, STACK);
                    ctx.cpu.flags = Flags::from_bits_retain(0x2);
                    ctx.cpu.fpu = Default::default();
                    ctx.cpu.fpu.control = 0x037f & !0xc00 | rc << 10;
                    ctx.cpu.fpu.st_top = top;
                    for (k, v) in ctx.cpu.fpu.st.iter_mut().enumerate() {
                        *v = f64::from_bits(vals[(k + m) % 8]);
                    }
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u64>(DATA, src);
                    for w in 1..4 {
                        // Not zero: a store wider than its operand shows.
                        ctx.memory.write::<u64>(DATA + 8 * w, 0xa5a5_a5a5_a5a5_a5a5);
                    }
                    // fldcw's word: another rounding mode and precision, infinity control set.
                    let cw = 0x127f & !0xc00 | ((rc + 1) & 3) << 10;
                    ctx.memory.write::<u64>(DATA + 32, cw as u64);
                    let ((x, _), d) = diff_run(&mut j, &mut ctx, i);
                    if !d.is_empty() && bad.len() < 8 {
                        bad.push(format!(
                            "{name}, rc {rc}, top {top}, src {src:#x}: {}",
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
    assert!(runs > 8000, "{runs} runs");
}

/// fadd, fsub, fsubr, fmul, fdiv and fdivr in each form: m32fp, m64fp, `st(0), st(i)`,
/// `st(i), st(0)` and the popping `st(i), st(0)` (faddp ...), plus chains of them with a
/// fallback (fsqrt) between, as (name, code). The code reads [esi] (a double) and [esi+8] (a
/// single); the stack is the test's.
fn arith_cases() -> Vec<(String, Asm)> {
    macro_rules! forms {
        ($($n:literal $op:ident $op2:ident $opp:ident;)*) => {
            vec![$(
                case(concat!($n, " m32fp"), |a| {
                    a.$op(dword_ptr(esi + 8))?;
                    a.ret()
                }),
                case(concat!($n, " m64fp"), |a| {
                    a.$op(qword_ptr(esi))?;
                    a.ret()
                }),
                case(concat!($n, " st(0), st(3)"), |a| {
                    a.$op2(st0, st3)?;
                    a.ret()
                }),
                case(concat!($n, " st(3), st(0)"), |a| {
                    a.$op2(st3, st0)?;
                    a.ret()
                }),
                case(concat!($n, " st(0), st(0)"), |a| {
                    a.$op2(st0, st0)?;
                    a.ret()
                }),
                case(concat!($n, "p st(2), st(0)"), |a| {
                    a.$opp(st2, st0)?;
                    a.ret()
                }),
            )*]
        };
    }
    let mut v = forms! {
        "fadd" fadd fadd_2 faddp;
        "fsub" fsub fsub_2 fsubp;
        "fsubr" fsubr fsubr_2 fsubrp;
        "fmul" fmul fmul_2 fmulp;
        "fdiv" fdiv fdiv_2 fdivp;
        "fdivr" fdivr fdivr_2 fdivrp;
    };
    v.push(case(
        "fld; fmul m32; fadd st(1); fsubp; fdivr m64; fstp",
        |a| {
            a.fld(qword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 8))?;
            a.fadd_2(st0, st1)?;
            a.fsubp(st1, st0)?;
            a.fdivr(qword_ptr(esi))?;
            a.fmulp(st7, st0)?;
            a.fstp(qword_ptr(esi + 16))?;
            a.ret()
        },
    ));
    v.push(case("fmul; fsqrt (fallback); faddp; fdivp; fsubrp", |a| {
        a.fmul_2(st0, st1)?;
        a.fsqrt()?;
        a.faddp(st1, st0)?;
        a.fdivp(st1, st0)?;
        a.fsubrp(st1, st0)?;
        a.fst(dword_ptr(esi + 16))?;
        a.ret()
    }));
    v
}

/// The arithmetic forms leave nothing to the interpreter (HBM at 911976de: fmul 939 M, faddp
/// 434 M, fadd 212 M, fsub 205 M fallbacks a run).
#[test]
fn x87_arith_lowered() {
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    let cases = arith_cases();
    for (name, f) in &cases[..cases.len() - 1] {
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

/// The arithmetic against the interpreter (`diff_run`: the x87 stack, top, condition codes and
/// control word), on the plain engine and the NaN-canonicalising one (wasm leaves a NaN
/// result's bits to the host; the JIT must pick the interpreter's), from every top 0..=8 (st(i)
/// past the end is st[7], so st(0) and st(3) alias at the bottom), with st(0) = a and the rest
/// = b for each pair (a, b) of F64S, [esi] = b and [esi+8] = a single from F32S: zeros,
/// infinities (inf - inf, 0 * inf: the default NaN), quiet and signalling NaNs with payloads
/// either way round, denormals, overflow and underflow, x / 0.
#[test]
fn x87_arith() {
    let _serial = crate::tests_exec::serial();
    let cases = arith_cases();
    let mut runs = 0;
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for ((name, _), &i) in cases.iter().zip(&idx) {
            for top in 0..=8usize {
                for (ai, &a) in F64S.iter().enumerate() {
                    for (bi, &b) in F64S.iter().enumerate() {
                        let r = &mut ctx.cpu.regs;
                        (r.esi, r.esp) = (DATA, STACK);
                        ctx.cpu.flags = Flags::from_bits_retain(0x2);
                        ctx.cpu.fpu = Default::default();
                        ctx.cpu.fpu.st_top = top;
                        // Not the reset C3: arithmetic leaves the condition codes alone.
                        ctx.cpu.fpu.cc = 0x0500;
                        ctx.cpu.fpu.st = [f64::from_bits(b); 8];
                        ctx.cpu.fpu.st[top.min(7)] = f64::from_bits(a);
                        ctx.memory.write::<u32>(STACK, DONE);
                        ctx.memory.write::<u64>(DATA, b);
                        ctx.memory
                            .write::<u64>(DATA + 8, F32S[(ai + bi) % F32S.len()] as u64);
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
    assert_eq!(runs, 2 * cases.len() * 9 * F64S.len() * F64S.len());
}

/// fcom, fcomp, fucom, fucomp (m32fp, m64fp, st(i) and the DC D0+i, DC D8+i, DE D0+i aliases),
/// fcompp, fucompp, then fnstsw ax and fnstsw m16, as (name, code): the condition codes and
/// the top as the status word (HBM at 911976de: fnstsw 141 M, fcomp 107 M fallbacks a run).
/// The code reads [esi] (a double) and [esi+8] (a single) and writes [esi+16..].
fn com_cases() -> Vec<(String, Asm)> {
    let sw = |a: &mut CodeAssembler| {
        a.fnstsw(ax)?;
        a.fnstsw(word_ptr(esi + 16))
    };
    let mut v = vec![
        case("fcom m32fp", move |a| {
            a.fcom(dword_ptr(esi + 8))?;
            sw(a)?;
            a.ret()
        }),
        case("fcom m64fp", move |a| {
            a.fcom(qword_ptr(esi))?;
            sw(a)?;
            a.ret()
        }),
        case("fcomp m32fp", move |a| {
            a.fcomp(dword_ptr(esi + 8))?;
            sw(a)?;
            a.ret()
        }),
        case("fcomp m64fp", move |a| {
            a.fcomp(qword_ptr(esi))?;
            sw(a)?;
            a.ret()
        }),
        case("fcom st(3); fcomp st(1)", move |a| {
            a.fcom_2(st0, st3)?;
            a.fnstsw(word_ptr(esi + 18))?;
            a.fcomp_2(st0, st1)?;
            sw(a)?;
            a.ret()
        }),
        case("fucom st(2); fucomp st(5)", move |a| {
            a.fucom(st0, st2)?;
            a.fnstsw(word_ptr(esi + 18))?;
            a.fucomp(st0, st5)?;
            sw(a)?;
            a.ret()
        }),
        case("fcompp", move |a| {
            a.fcompp()?;
            sw(a)?;
            a.ret()
        }),
        case("fucompp", move |a| {
            a.fucompp()?;
            sw(a)?;
            a.ret()
        }),
        case("fcom/fcomp aliases DC D0+i, DC D8+i, DE D0+i", move |a| {
            a.db(&[0xdc, 0xd3])?; // fcom st(3)
            a.fnstsw(word_ptr(esi + 18))?;
            a.db(&[0xdc, 0xd9])?; // fcomp st(1)
            a.fnstsw(word_ptr(esi + 20))?;
            a.db(&[0xde, 0xd2])?; // fcomp st(2)
            sw(a)?;
            a.ret()
        }),
        // The condition codes as the region found them (the host's copy in).
        case("fnstsw (no compare)", move |a| {
            sw(a)?;
            a.ret()
        }),
        case("fcomp; fnstsw ax; test ah, 41h; setz", move |a| {
            a.fcomp(dword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x41)?;
            a.setz(byte_ptr(esi + 22))?;
            a.ret()
        }),
    ];
    v.push(case("fcom; fxam (fallback); fnstsw; fucompp", move |a| {
        a.fcom(qword_ptr(esi))?;
        a.fxam()?;
        a.fnstsw(word_ptr(esi + 18))?;
        a.fucompp()?;
        sw(a)?;
        a.ret()
    }));
    v
}

/// The compare forms and fnstsw leave nothing to the interpreter.
#[test]
fn x87_com_lowered() {
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    let cases = com_cases();
    for (name, f) in &cases[..cases.len() - 1] {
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

/// The compares and fnstsw against the interpreter (`diff_run`: eax, the stores, the x87 stack,
/// top and condition codes), from every top 0..=8 with each preset condition code pattern (C1
/// too), over every pair (a, b) of F64S as in `x87_arith`: less, equal (+0 and -0 too),
/// greater, and unordered with either operand a NaN; both engines.
#[test]
fn x87_com() {
    let _serial = crate::tests_exec::serial();
    let cases = com_cases();
    let mut runs = 0;
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&cases, canon);
        for ((name, _), &i) in cases.iter().zip(&idx) {
            for top in 0..=8usize {
                for (ai, &a) in F64S.iter().enumerate() {
                    for (bi, &b) in F64S.iter().enumerate() {
                        let r = &mut ctx.cpu.regs;
                        (r.esi, r.esp, r.eax) = (DATA, STACK, 0x1234_5678);
                        ctx.cpu.flags = Flags::from_bits_retain(0x2);
                        ctx.cpu.fpu = Default::default();
                        ctx.cpu.fpu.st_top = top;
                        // C1 (0x200) too: a compare clears it.
                        ctx.cpu.fpu.cc = [0, 0x4000, 0x4500, 0x0100, 0x4700][(ai + bi + top) % 5];
                        ctx.cpu.fpu.st = [f64::from_bits(b); 8];
                        ctx.cpu.fpu.st[top.min(7)] = f64::from_bits(a);
                        ctx.memory.write::<u32>(STACK, DONE);
                        ctx.memory.write::<u64>(DATA, b);
                        ctx.memory
                            .write::<u64>(DATA + 8, F32S[(ai + bi) % F32S.len()] as u64);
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
    assert_eq!(runs, 2 * cases.len() * 9 * F64S.len() * F64S.len());
}
