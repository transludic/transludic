//! The x87 control word's precision and rounding control (deusex-web issue 2463; Intel SDM vol. 1
//! 4.8.4, runtime fpu_pc.rs), in the JIT on both engines and the interpreter, against the host
//! CPU's x87 under the same control word (the host's fldcw):
//! - fst/fstp m32 rounds by RC (X87::St0F32, x87_to_f32), from doubles that round, ties,
//!   overflow past the largest single, underflow below the smallest, both signs;
//! - fadd .. fdivr m64 and fsqrt round by PC (24 or 53 bits) and RC (X87::Arith and
//!   X87::Un(Sqrt): wasm.rs x87_pc, the host's x87_add .. x87_sqrt off the plain path),
//!   results past a double's range overflowing by RC as fst m64 stores them (issue 2551);
//!
//!   each in a region compiled for the control word it runs under (ir::X87Mode, issue 2620) and
//!   in one compiled for any (X87Mode::Generic);
//! - the LLVM back end's fst m32 (llvm.rs X87::St0F32), built and run (issue 2552);
//! - fldcw's notice of what the model approximates (runtime note_control) fires under the JIT
//!   for PC = 24 and not for 0x027f (issue 2552).

use iced_x86::code_asm::*;
use runtime::Flags;

#[cfg(target_arch = "x86_64")]
use runtime::interp_api::Flow;

use crate::tests_exec::{CODE, DATA, DONE, STACK, case, put, test_ctx};
#[cfg(target_arch = "x86_64")]
use crate::tests_x87p::{compile_for, exec_to_done};
use crate::{Jit, front};

const SRCS: [u64; 14] = [
    0x3ff0_0000_1000_0000, // 1 + 2^-24: a tie
    0x3ff0_0000_3000_0000, // 1 + 3 * 2^-24: a tie
    0x3ff0_0000_0800_0001, // 1 + 2^-25 + 2^-52
    0xbff0_0000_0800_0001,
    0x3fb9_9999_9999_999a, // 0.1
    0xbfb9_9999_9999_999a,
    0x47ef_ffff_f000_0000, // between the largest single and 2^128
    0xc7ef_ffff_f000_0000,
    0x4810_0000_0000_0000, // 2^130
    0x36a0_0000_0000_0000, // 2^-149 * 2^-1
    0xb6a0_0000_0000_0001,
    0x3800_0000_0000_0001, // just above the smallest normal single
    0x3ff0_0000_0000_0000, // exact
    0x8000_0000_0000_0000,
];

/// fld m64; fstp m32 on the host's x87 under control word `cw`.
#[cfg(target_arch = "x86_64")]
fn hw(cw: u16, src: u64) -> u32 {
    use std::arch::asm;
    let (s, mut d, mut old) = (src, 0u32, 0u16);
    let (p, q, c, o): (*const u64, *mut u32, *const u16, *mut u16) = (&s, &mut d, &cw, &mut old);
    // SAFETY: the pointers are to live locals; the control word is restored, the stack left as
    // it was.
    unsafe {
        asm!(
            "fnstcw word ptr [{o}]",
            "fldcw word ptr [{c}]",
            "fld qword ptr [{p}]",
            "fstp dword ptr [{q}]",
            "fldcw word ptr [{o}]",
            p = in(reg) p, q = in(reg) q, c = in(reg) c, o = in(reg) o,
        );
        std::ptr::read_volatile(q)
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn fst_m32_rounds_by_rc() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    let name = "fld m64; fstp m32";
    let f = case(name, |a| {
        a.fld(qword_ptr(esi))?;
        a.fstp(dword_ptr(esi + 8))?;
        a.ret()
    });
    let mut bad = Vec::new();
    let mut n = 0;
    for canon in [false, true] {
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, &f.0, &f.1);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| (CODE..CODE + crate::tests_exec::SPAN).contains(&a);
        let fm = front::form(CODE, &read, &plain).expect("region");
        assert_eq!(front::lower(&fm).1.fallbacks, 0, "falls back");
        for rc in 0..4u16 {
            let cw = 0x027f | rc << 10;
            // For this control word, and for any.
            let mut js: Vec<(Jit, usize)> = [Some(cw), None]
                .into_iter()
                .map(|c| compile_for(&ctx, canon, CODE, c))
                .collect();
            for &src in &SRCS {
                let want = hw(cw, src);
                for how in 0..3 {
                    let interp = how == 2;
                    if interp && canon {
                        continue;
                    }
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.esp) = (DATA, STACK);
                    ctx.cpu.flags = Flags::from_bits_retain(0x2);
                    ctx.cpu.fpu = Default::default();
                    ctx.cpu.fpu.control = cw;
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u64>(DATA, src);
                    ctx.memory.write::<u64>(DATA + 8, 0);
                    if interp {
                        for ins in [[0xdd, 0x06], [0xd9, 0x5e]] {
                            let b = [ins[0], ins[1], 8];
                            let len = if ins[1] == 0x06 { 2 } else { 3 };
                            let d = iced_x86::Decoder::with_ip(
                                32,
                                &b[..len],
                                0x1000,
                                iced_x86::DecoderOptions::NONE,
                            )
                            .decode();
                            let _ = runtime::interp_api::step_instr(&mut ctx, &d);
                        }
                    } else {
                        let (j, i) = js.get_mut(how).expect("a region per kind");
                        let x = j.exec(&mut ctx, *i).0;
                        assert!(matches!(x.flow, Flow::Ret(DONE)), "a mode exit");
                    }
                    let got = ctx.memory.read::<u32>(DATA + 8);
                    n += 1;
                    if got != want {
                        bad.push(format!(
                            "{}{} rc {rc} {src:#018x}: {got:#010x}, hw {want:#010x}",
                            if interp {
                                "interp"
                            } else if canon {
                                "jit canon"
                            } else {
                                "jit"
                            },
                            if how == 1 { " generic" } else { "" }
                        ));
                    }
                }
            }
        }
    }
    assert!(n > 100, "{n} compared");
    assert!(bad.is_empty(), "{} wrong: {}", bad.len(), bad.join("; "));
}

/// fld m64 [a]; `op` m64 [b] (or fsqrt); fstp m64: the ops the arithmetic test runs.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AOp {
    Add,
    Sub,
    SubR,
    Mul,
    Div,
    DivR,
    Sqrt,
}

/// `op` on the host's x87 under control word `cw`: fld qword [a]; op qword [b]; fstp qword.
#[cfg(target_arch = "x86_64")]
pub(crate) fn hw_arith(cw: u16, op: AOp, a: u64, b: u64) -> u64 {
    use std::arch::asm;
    let (x, y, mut d, mut old) = (a, b, 0u64, 0u16);
    let (p, q, r, c, o): (*const u64, *const u64, *mut u64, *const u16, *mut u16) =
        (&x, &y, &mut d, &cw, &mut old);
    macro_rules! run {
        ($ins:literal) => {
            // SAFETY: the pointers are to live locals; the control word is restored, the
            // stack left as it was.
            unsafe {
                asm!(
                    "fnstcw word ptr [{o}]",
                    "fldcw word ptr [{c}]",
                    "fld qword ptr [{p}]",
                    $ins,
                    "fstp qword ptr [{r}]",
                    "fldcw word ptr [{o}]",
                    p = in(reg) p, q = in(reg) q, r = in(reg) r, c = in(reg) c, o = in(reg) o,
                )
            }
        };
    }
    match op {
        AOp::Add => run!("fadd qword ptr [{q}]"),
        AOp::Sub => run!("fsub qword ptr [{q}]"),
        AOp::SubR => run!("fsubr qword ptr [{q}]"),
        AOp::Mul => run!("fmul qword ptr [{q}]"),
        AOp::Div => run!("fdiv qword ptr [{q}]"),
        AOp::DivR => run!("fdivr qword ptr [{q}]"),
        AOp::Sqrt => run!("fsqrt; mov {q}, {q}"),
    }
    // SAFETY: a live local the asm wrote.
    unsafe { std::ptr::read_volatile(r) }
}

/// Operand pairs: with normal results, ties and near-ties at 24 bits, inexact quotients, an
/// exact zero difference (-0 under RC down), both signs; then results past a double's range,
/// which fst m64 stores as the largest double when RC rounds toward zero (the f64 stack keeps
/// that: issue 2551), and a zero divide's exact infinity.
const PAIRS: [(u64, u64); 13] = [
    (0x3ff0_0000_0000_0000, 0x3e70_0000_0000_0000), // 1, 2^-24
    (0x3ff0_0000_0000_0000, 0x3e78_0000_0000_0000), // 1, 1.5 * 2^-24
    (0xbff0_0000_0000_0000, 0x3e70_0000_0000_0000), // -1, 2^-24
    (0x3ff0_0000_0000_0000, 0x4008_0000_0000_0000), // 1, 3
    (0xbfb9_9999_9999_999a, 0x3fc9_9999_9999_999a), // -0.1, 0.2
    (0x3ff0_0000_0000_0001, 0x3ff8_0000_0000_0000), // 1 + 2^-52, 1.5
    (0x4630_0000_0000_0000, 0xc008_0000_0000_0000), // 2^100, -3
    (0x3ff0_0000_0000_0000, 0x3ff0_0000_0000_0000), // 1, 1
    (0x4000_0000_0000_0000, 0x3fd5_5555_5555_5555), // 2, ~1/3
    (0x7fef_ffff_ffff_ffff, 0x7fef_ffff_ffff_ffff), // the largest double, twice
    (0xffef_ffff_ffff_ffff, 0x7fef_ffff_ffff_ffff), // its negation, it
    (0x7e70_0000_0000_0000, 0x3e10_0000_0000_0000), // 2^1000, 2^-30: the quotient overflows
    (0x3ff0_0000_0000_0000, 0x0000_0000_0000_0000), // 1, 0
];

#[cfg(target_arch = "x86_64")]
#[test]
fn arith_m64_rounds_by_pc_and_rc() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    let mut n = 0;
    for op in [
        AOp::Add,
        AOp::Sub,
        AOp::SubR,
        AOp::Mul,
        AOp::Div,
        AOp::DivR,
        AOp::Sqrt,
    ] {
        let name = format!("fld m64; {op:?} m64; fstp m64");
        let f = case(name.clone(), move |a| {
            a.fld(qword_ptr(esi))?;
            match op {
                AOp::Add => a.fadd(qword_ptr(esi + 8))?,
                AOp::Sub => a.fsub(qword_ptr(esi + 8))?,
                AOp::SubR => a.fsubr(qword_ptr(esi + 8))?,
                AOp::Mul => a.fmul(qword_ptr(esi + 8))?,
                AOp::Div => a.fdiv(qword_ptr(esi + 8))?,
                AOp::DivR => a.fdivr(qword_ptr(esi + 8))?,
                AOp::Sqrt => a.fsqrt()?,
            }
            a.fstp(qword_ptr(esi + 16))?;
            a.ret()
        });
        for canon in [false, true] {
            let mut ctx = test_ctx(1);
            put(&mut ctx, CODE, &f.0, &f.1);
            let code = ctx.memory.read::<[u8; 32]>(CODE);
            let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
            let plain = |a: u32| (CODE..CODE + crate::tests_exec::SPAN).contains(&a);
            let fm = front::form(CODE, &read, &plain).expect("region");
            assert_eq!(front::lower(&fm).1.fallbacks, 0, "{name}: falls back");
            // PC 24 and 53 bits (PC 64 is computed at 53: fpu_pc.rs), each RC; 0x027f is plain.
            for pc in [0u16, 2] {
                for rc in 0..4u16 {
                    let cw = 0x007f | pc << 8 | rc << 10;
                    // For this control word, and for any.
                    let mut js: Vec<(Jit, usize)> = [Some(cw), None]
                        .into_iter()
                        .map(|c| compile_for(&ctx, canon, CODE, c))
                        .collect();
                    for &(x, y) in &PAIRS {
                        let want = hw_arith(cw, op, x, y);
                        for how in 0..3 {
                            let interp = how == 2;
                            if interp && canon {
                                continue;
                            }
                            let r = &mut ctx.cpu.regs;
                            (r.esi, r.esp) = (DATA, STACK);
                            ctx.cpu.flags = Flags::from_bits_retain(0x2);
                            ctx.cpu.fpu = Default::default();
                            ctx.cpu.fpu.control = cw;
                            ctx.memory.write::<u32>(STACK, DONE);
                            ctx.memory.write::<u64>(DATA, x);
                            ctx.memory.write::<u64>(DATA + 8, y);
                            ctx.memory.write::<u64>(DATA + 16, 0);
                            if interp {
                                let mut d = iced_x86::Decoder::with_ip(
                                    32,
                                    &code,
                                    CODE as u64,
                                    iced_x86::DecoderOptions::NONE,
                                );
                                loop {
                                    let ins = d.decode();
                                    if ins.mnemonic() == iced_x86::Mnemonic::Ret {
                                        break;
                                    }
                                    let _ = runtime::interp_api::step_instr(&mut ctx, &ins);
                                }
                            } else {
                                let (j, i) = js.get_mut(how).expect("a region per kind");
                                let e = j.exec(&mut ctx, *i).0;
                                assert!(matches!(e.flow, Flow::Ret(DONE)), "a mode exit");
                            }
                            let got = ctx.memory.read::<u64>(DATA + 16);
                            n += 1;
                            if got != want {
                                bad.push(format!(
                                    "{}{} {op:?} cw {cw:#06x} {x:#018x} {y:#018x}: {got:#018x}, hw {want:#018x}",
                                    if interp {
                                        "interp"
                                    } else if canon {
                                        "jit canon"
                                    } else {
                                        "jit"
                                    },
                                    if how == 1 { " generic" } else { "" }
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(n > 1000, "{n} compared");
    assert!(bad.is_empty(), "{} wrong: {}", bad.len(), bad.join("; "));
}

/// The notices given (the thread, "area: what"), recorded by `record` once a test has set it.
/// The other tests' regions run on their own threads and give their own notices (the default
/// control word 0x037f gives the 64-bit one), so a test reads only its own thread's (`mine`).
static NOTES: std::sync::Mutex<Vec<(std::thread::ThreadId, String)>> =
    std::sync::Mutex::new(Vec::new());

fn record(_kind: &'static str, area: &'static str, what: &str) {
    NOTES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((std::thread::current().id(), format!("{area}: {what}")));
}

/// The notices this thread has been given since `NOTES` was last cleared.
fn mine() -> Vec<String> {
    let me = std::thread::current().id();
    NOTES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(t, _)| *t == me)
        .map(|(_, w)| w.clone())
        .collect()
}

/// fldcw under the JIT reports what the x87 model approximates as the interpreter's
/// FPU::set_control does (runtime note_control; deusex-web issue 2552): the region loads a
/// control word, runs an x87 op and loads 0x027f back, so its exit leaves the one it started
/// with. A region compiled while the notice is still to give leaves after a fldcw that loads
/// such a control word (front::EXIT_NOTE), and the host gives it there. PC = 24 (0x007f) gives
/// exactly that notice; 0x027f (53 bits, nearest) gives no x87 notice at all, also right
/// after a PC = 24 run.
/// Deterministic under a parallel run: only this thread's notices are read, and the tests
/// that load PC = 24 (this file's) hold `serial`.
#[cfg(target_arch = "x86_64")]
#[test]
fn fldcw_notice_fires_under_the_jit() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = crate::tests_exec::serial();
    let name = "fldcw; fld m64; fstp m64; fldcw";
    let f = case(name, |a| {
        a.fldcw(word_ptr(esi))?;
        a.fld(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(esi + 16))?;
        a.fldcw(word_ptr(esi + 2))?;
        a.ret()
    });
    runtime::set_x87_notice(record);
    let mut n = 0;
    for canon in [false, true] {
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, &f.0, &f.1);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| (CODE..CODE + crate::tests_exec::SPAN).contains(&a);
        let fm = front::form(CODE, &read, &plain).expect("region");
        assert_eq!(front::lower(&fm).1.fallbacks, 0, "falls back");
        for (cw, fires) in [(0x027fu16, false), (0x007f, true), (0x027f, false)] {
            runtime::x87_notice_reset();
            NOTES.lock().unwrap_or_else(|e| e.into_inner()).clear();
            // Compiled with the notices still to give (runtime x87_noted).
            let (mut j, i) = compile_for(&ctx, canon, CODE, Some(0x027f));
            let r = &mut ctx.cpu.regs;
            (r.esi, r.esp) = (DATA, STACK);
            ctx.cpu.flags = Flags::from_bits_retain(0x2);
            ctx.cpu.fpu = Default::default();
            ctx.cpu.fpu.control = 0x027f;
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<u16>(DATA, cw);
            ctx.memory.write::<u16>(DATA + 2, 0x027f);
            ctx.memory.write::<u64>(DATA + 8, 1.5f64.to_bits());
            let x = exec_to_done(&mut ctx, &mut j, i);
            assert_eq!(
                !matches!(x.flow, Flow::Ret(DONE)),
                fires,
                "canon {canon}, fldcw {cw:#06x}: left for the notice"
            );
            assert_eq!(ctx.cpu.fpu.control, 0x027f, "the control word at the end");
            assert_eq!(
                ctx.memory.read::<u64>(DATA + 16),
                1.5f64.to_bits(),
                "fstp m64"
            );
            let notes = mine();
            let x87: Vec<&String> = notes.iter().filter(|w| w.starts_with("x87: ")).collect();
            let tag = format!("{cw:#06x}");
            if fires {
                assert!(
                    x87.len() == 1
                        && x87[0].contains("precision control 24 bits")
                        && x87[0].contains(&tag),
                    "canon {canon}, fldcw {tag}: want the one 24-bit notice, got {notes:?}"
                );
            } else {
                assert!(
                    x87.is_empty(),
                    "canon {canon}, fldcw {tag}: want no x87 notice, got {notes:?}"
                );
            }
            n += 1;
        }
    }
    runtime::x87_notice_reset();
    assert_eq!(n, 6);
}

/// fst m32 of the double `src` under rounding control `rc` (Intel SDM vol. 1 4.8.4, table 4-8):
/// 0 nearest (even on a tie), 1 down (toward -inf), 2 up (toward +inf), 3 toward zero. A result
/// past the largest single is infinity only where the rounding goes that way; otherwise it is
/// the largest single of that sign (SDM vol. 1 4.9.1.4). No NaN is among `SRCS`.
#[cfg(target_arch = "x86_64")]
fn sdm_m32(rc: u16, src: u64) -> u32 {
    let x = f64::from_bits(src);
    let near = x as f32;
    let up = |f: f32| if f64::from(f) < x { f.next_up() } else { f };
    let down = |f: f32| if f64::from(f) > x { f.next_down() } else { f };
    let r = match rc {
        0 => near,
        1 => down(near),
        2 => up(near),
        _ if x < 0.0 => up(near),
        _ => down(near),
    };
    r.to_bits()
}

/// The LLVM back end's fst m32 (llvm.rs X87::St0F32), run and not only compiled: each region
/// lowered into an llvm::module, built with rustup's opt and llc and linked by cc to a small C
/// driver (state struct, 1 MiB of guest memory; tcir_x87 rounds a double to a single under the
/// control word it is given, the other helpers abort), run from each source
/// under each RC. The rounding is decided at translation time: a mode the function itself
/// loads (fldcw before the store) is followed; a mode set before entry (by the caller) is not,
/// and the store rounds to nearest. Expected singles from the SDM's rules (`sdm_m32`), which
/// the host's x87 (`hw`) is checked to agree with. The tools are required, as in
/// tests_x87nan: a missing one fails this test instead of skipping it.
#[cfg(target_arch = "x86_64")]
#[test]
fn fst_m32_llvm_rounds_by_rc() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    use crate::ir::{S_FCW, S_FTOP, STATE_SIZE};
    use crate::llvm;
    use std::process::Command;
    let _serial = crate::tests_exec::serial();
    for rc in 0..4u16 {
        let cw = 0x027f | rc << 10;
        for &src in &SRCS {
            assert_eq!(
                sdm_m32(rc, src),
                hw(cw, src),
                "rule vs host: cw {cw:#06x} {src:#018x}"
            );
            // Operation 5 of the runtime's helper, which the driver below stands in for.
            let helper = runtime::tcir::tcir_x87(5, cw.into(), f64::from_bits(src), 0.0) as f32;
            assert_eq!(
                helper.to_bits(),
                sdm_m32(rc, src),
                "tcir_x87: cw {cw:#06x} {src:#018x}"
            );
        }
    }
    let tool = |n: &str| {
        crate::tests_ir::tool(n).unwrap_or_else(|| {
            panic!("{n}: not in the toolchain (rustup component add llvm-tools)")
        })
    };
    // (what, the function loads its control word from DATA + 16 first)
    for (what, own) in [
        ("mode set by the caller", false),
        ("fldcw in the function", true),
    ] {
        let f = case(what, move |a| {
            if own {
                a.fldcw(word_ptr(esi + 16))?;
            }
            a.fld(qword_ptr(esi))?;
            a.fstp(dword_ptr(esi + 8))?;
            a.ret()
        });
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, &f.0, &f.1);
        let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
        let plain = |a: u32| (CODE..CODE + crate::tests_exec::SPAN).contains(&a);
        let fm = front::form(CODE, &read, &plain).expect("region");
        let (r, st) = front::lower(&fm);
        assert_eq!(st.fallbacks, 0, "{what}: a fallback (the driver has none)");
        let ll = llvm::module(&[&r]);
        let dir = std::env::temp_dir().join(format!(
            "theseus-jit-x87pc-ll-{}-{}",
            std::process::id(),
            u8::from(own)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n);
        std::fs::write(p("r.ll"), &ll).unwrap();
        let driver = format!(
            r#"#include <fenv.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int32_t r_{code:x}(void *, void *);
int32_t jit_fallback(void *s, int32_t k) {{ fprintf(stderr, "jit_fallback %d\n", k); exit(3); }}
int32_t jit_ext(void *s, int32_t t) {{ fprintf(stderr, "jit_ext %d\n", t); exit(3); }}
int32_t jit_poll(void *s) {{ return 0; }}
void jit_call(void *s, void *m, int32_t t, int32_t r) {{ fprintf(stderr, "jit_call\n"); exit(3); }}
double tcir_x87(int32_t op, int32_t cw, double a, double b) {{
    static const int mode[4] = {{ FE_TONEAREST, FE_DOWNWARD, FE_UPWARD, FE_TOWARDZERO }};
    if (op != 5) {{ fprintf(stderr, "tcir_x87 %d\n", op); exit(3); }}
    volatile double v = a;
    fesetround(mode[(cw >> 10) & 3]);
    volatile float f = (float)v;
    fesetround(FE_TONEAREST);
    return f;
}}
/* Records in: the state struct, the 18 bytes at DATA (the double, 8 cleared, the control word
   at DATA + 16); out: the u32 at DATA + 8, the next pc. */
int main(int argc, char **argv) {{
    FILE *in = fopen(argv[1], "rb"), *out = fopen(argv[2], "wb");
    uint8_t *mem = calloc(1, 0x100000);
    _Alignas(16) uint8_t st[{state}];
    uint32_t done = {done};
    if (!in || !out || !mem) return 2;
    while (fread(st, {state}, 1, in) == 1) {{
        if (fread(mem + {data}, 18, 1, in) != 1) return 2;
        memcpy(mem + {stack}, &done, 4);
        int32_t next = r_{code:x}(st, mem);
        fwrite(mem + {data} + 8, 4, 1, out);
        fwrite(&next, 4, 1, out);
    }}
    return fclose(out) != 0;
}}
"#,
            code = CODE,
            state = STATE_SIZE,
            done = DONE,
            data = DATA,
            stack = STACK,
        );
        std::fs::write(p("driver.c"), driver).unwrap();
        let run = |c: &mut Command, step: &str| {
            let o = c.output().unwrap_or_else(|e| panic!("{what}, {step}: {e}"));
            assert!(
                o.status.success(),
                "{what}, {step}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        };
        run(
            Command::new(tool("opt"))
                .args(["-O2", "-o"])
                .arg(p("r.bc"))
                .arg(p("r.ll")),
            "opt",
        );
        run(
            Command::new(tool("llc"))
                .args(["-O2", "-filetype=obj", "-relocation-model=pic", "-o"])
                .arg(p("r.o"))
                .arg(p("r.bc")),
            "llc",
        );
        run(
            Command::new("cc")
                .args(["-O1", "-frounding-math", "-o"])
                .arg(p("drv"))
                .arg(p("driver.c"))
                .arg(p("r.o"))
                .arg("-lm"),
            "cc",
        );
        let (mut input, mut want) = (Vec::new(), Vec::new());
        for rc in 0..4u16 {
            let cw = 0x027f | rc << 10;
            // The caller's mode is the one at entry, the function's the one it loads; entry is
            // nearest when the function loads its own.
            let (entry, loaded) = if own { (0x027f, cw) } else { (cw, 0x027f) };
            for &src in &SRCS {
                want.push((cw, src, sdm_m32(if own { rc } else { 0 }, src)));
                let mut st = vec![0u8; STATE_SIZE as usize];
                let w32 = |st: &mut [u8], o: usize, v: u32| {
                    st[o..o + 4].copy_from_slice(&v.to_le_bytes())
                };
                w32(&mut st, std::mem::offset_of!(runtime::Regs, esi), DATA);
                w32(&mut st, std::mem::offset_of!(runtime::Regs, esp), STACK);
                w32(&mut st, S_FTOP as usize, 8);
                w32(&mut st, S_FCW as usize, entry as u32);
                input.extend(st);
                input.extend(src.to_le_bytes());
                input.extend([0; 8]);
                input.extend(loaded.to_le_bytes());
            }
        }
        std::fs::write(p("in.bin"), input).unwrap();
        run(
            Command::new(p("drv")).arg(p("in.bin")).arg(p("out.bin")),
            "driver",
        );
        let out = std::fs::read(p("out.bin")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.len(), want.len() * 8, "{what}: driver output");
        let mut bad = Vec::new();
        for (&(cw, src, want), rec) in want.iter().zip(out.chunks(8)) {
            let got = u32::from_le_bytes(rec[..4].try_into().unwrap());
            let next = u32::from_le_bytes(rec[4..].try_into().unwrap());
            if got != want || next != DONE {
                bad.push(format!(
                    "cw {cw:#06x} {src:#018x}: {got:#010x} (next {next:#x}), SDM {want:#010x}"
                ));
            }
        }
        assert!(want.len() >= 56, "{what}: {} compared", want.len());
        assert!(
            bad.is_empty(),
            "LLVM, {what}, {} wrong:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }
}
