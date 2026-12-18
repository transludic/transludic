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
//! a fallback (fadd) between lowered ops.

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
const F64S: [u64; 16] = [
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
fn compiled(cases: &[(String, Asm)], canon: bool) -> (runtime::Context, Jit, Vec<usize>) {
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
        case("fadd (a fallback) between", |a| {
            a.fld(dword_ptr(esi))?;
            a.fadd_2(st0, st1)?;
            a.fst(dword_ptr(esi + 8))?;
            a.fld(st2)?;
            a.fmul_2(st0, st0)?;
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
