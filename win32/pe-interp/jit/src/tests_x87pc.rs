//! The x87 control word's precision and rounding control (deusex-web issue 2463; Intel SDM vol. 1
//! 4.8.4, runtime fpu_pc.rs), in the JIT on both engines and the interpreter, against the host
//! CPU's x87 under the same control word (the host's fldcw):
//! - fst/fstp m32 rounds by RC (X87::St0F32, x87_to_f32), from doubles that round, ties,
//!   overflow past the largest single, underflow below the smallest, both signs;
//! - fadd .. fdivr m64 and fsqrt round by PC (24 or 53 bits) and RC (X87::Arith and
//!   X87::Un(Sqrt): wasm.rs x87_pc, the host's x87_add .. x87_sqrt off the plain path).

use iced_x86::code_asm::*;
use runtime::Flags;

use crate::tests_exec::{CODE, DATA, DONE, STACK, case, put, test_ctx};
use crate::{Ent, Jit, front};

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
        let mut j = if canon {
            Jit::new_in(&ctx, crate::tests_exec::canon_engine())
        } else {
            Jit::new(&ctx)
        }
        .expect("a state slot");
        j.sync = true;
        j.pending = vec![CODE];
        while !j.pending.is_empty() {
            j.compile_batch(&ctx);
            j.collect(true);
        }
        let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
            panic!("not compiled");
        };
        for rc in 0..4u16 {
            let cw = 0x027f | rc << 10;
            for &src in &SRCS {
                let want = hw(cw, src);
                for interp in [false, true] {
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
                        let _ = j.exec(&mut ctx, i);
                    }
                    let got = ctx.memory.read::<u32>(DATA + 8);
                    n += 1;
                    if got != want {
                        bad.push(format!(
                            "{} rc {rc} {src:#018x}: {got:#010x}, hw {want:#010x}",
                            if interp {
                                "interp"
                            } else if canon {
                                "jit canon"
                            } else {
                                "jit"
                            }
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
enum AOp {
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
fn hw_arith(cw: u16, op: AOp, a: u64, b: u64) -> u64 {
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

/// Operand pairs with normal results (the x87's wider exponent range not in play): ties and
/// near-ties at 24 bits, inexact quotients, an exact zero difference (-0 under RC down), both
/// signs.
const PAIRS: [(u64, u64); 9] = [
    (0x3ff0_0000_0000_0000, 0x3e70_0000_0000_0000), // 1, 2^-24
    (0x3ff0_0000_0000_0000, 0x3e78_0000_0000_0000), // 1, 1.5 * 2^-24
    (0xbff0_0000_0000_0000, 0x3e70_0000_0000_0000), // -1, 2^-24
    (0x3ff0_0000_0000_0000, 0x4008_0000_0000_0000), // 1, 3
    (0xbfb9_9999_9999_999a, 0x3fc9_9999_9999_999a), // -0.1, 0.2
    (0x3ff0_0000_0000_0001, 0x3ff8_0000_0000_0000), // 1 + 2^-52, 1.5
    (0x4630_0000_0000_0000, 0xc008_0000_0000_0000), // 2^100, -3
    (0x3ff0_0000_0000_0000, 0x3ff0_0000_0000_0000), // 1, 1
    (0x4000_0000_0000_0000, 0x3fd5_5555_5555_5555), // 2, ~1/3
];

#[cfg(target_arch = "x86_64")]
#[test]
fn arith_m64_rounds_by_pc_and_rc() {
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
            let mut j = if canon {
                Jit::new_in(&ctx, crate::tests_exec::canon_engine())
            } else {
                Jit::new(&ctx)
            }
            .expect("a state slot");
            j.sync = true;
            j.pending = vec![CODE];
            while !j.pending.is_empty() {
                j.compile_batch(&ctx);
                j.collect(true);
            }
            let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
                panic!("{name}: not compiled");
            };
            // PC 24 and 53 bits (PC 64 is computed at 53: fpu_pc.rs), each RC; 0x027f is plain.
            for pc in [0u16, 2] {
                for rc in 0..4u16 {
                    let cw = 0x007f | pc << 8 | rc << 10;
                    for &(x, y) in &PAIRS {
                        let want = hw_arith(cw, op, x, y);
                        for interp in [false, true] {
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
                                let _ = j.exec(&mut ctx, i);
                            }
                            let got = ctx.memory.read::<u64>(DATA + 16);
                            n += 1;
                            if got != want {
                                bad.push(format!(
                                    "{} {op:?} cw {cw:#06x} {x:#018x} {y:#018x}: {got:#018x}, hw {want:#018x}",
                                    if interp {
                                        "interp"
                                    } else if canon {
                                        "jit canon"
                                    } else {
                                        "jit"
                                    }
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
