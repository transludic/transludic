//! Flags of a computation whose result is a value an earlier, already materialised one had
//! (issue 2185). Crysis' CrySystem 0x3654b950 does `add dword [ecx+4], -1; cmp dword [ecx+4], 0`:
//! the cmp's load is forwarded from the add's store and `x - 0` folds to `x`, so both pending
//! computations have the same result value. The add's flags were materialised for the store's
//! code check exit (`smc_exit`), and the exit after the cmp then took them for the cmp's: CF 1
//! where `cmp x, 0` always gives 0. Any mid-block materialisation does it (inc/dec, a store's
//! check), with `cmp r, 0` or `add r, 0` after.
//!
//! The expected values come from the host CPU running the same instructions (Intel SDM vol. 2:
//! CMP, ADD, SUB, INC, DEC), not from the interpreter; the interpreter is checked against the
//! same cases too (`check`).

use iced_x86::code_asm::*;
use runtime::Flags;

use crate::Ent;
use crate::Jit;
use crate::tests_exec::{Asm, CODE, DATA, DONE, SPAN, STACK, VALS, case, check, put, test_ctx};

/// The tracked flags: CF PF ZF SF OF (the JIT models no AF).
const MASK: u32 = 0x8c5;

/// The cases, as guest code. eax and ebx are inputs, esi points at a dword of input.
fn cases() -> Vec<(String, Asm)> {
    vec![
        case("add [m], -1; cmp [m], 0", |a| {
            a.add(dword_ptr(esi), -1)?;
            a.cmp(dword_ptr(esi), 0)?;
            a.ret()
        }),
        case("sub [m], ebx; cmp [m], 0; jg", |a| {
            let mut l = a.create_label();
            a.sub(dword_ptr(esi), ebx)?;
            a.cmp(dword_ptr(esi), 0)?;
            a.jg(l)?;
            a.mov(eax, 1)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        case("dec eax; inc ebx; cmp eax, 0", |a| {
            a.dec(eax)?;
            a.inc(ebx)?;
            a.cmp(eax, 0)?;
            a.ret()
        }),
        case("sub eax, ebx; inc ebx; add eax, 0", |a| {
            a.sub(eax, ebx)?;
            a.inc(ebx)?;
            a.add(eax, 0)?;
            a.ret()
        }),
        case("add eax, ebx; mov [m], ebx; cmp eax, 0", |a| {
            a.add(eax, ebx)?;
            a.mov(dword_ptr(esi), ebx)?;
            a.cmp(eax, 0)?;
            a.ret()
        }),
    ]
}

/// Case `k` on the host CPU from eax `a`, ebx `b`, the dword `m` and flags `fl`: eax, ebx, the
/// dword and the flags after.
#[cfg(target_arch = "x86_64")]
fn hw(k: usize, a: u32, b: u32, m: u32, fl: u32) -> [u32; 4] {
    use std::arch::asm;
    let (mut a, mut b, mut m, mut f) = (a, b, m, fl as u64);
    let p: *mut u32 = &mut m;
    // SAFETY: p points at a live local; the flags loaded are arithmetic ones only (and bit 1).
    unsafe {
        match k {
            0 => asm!(
                "push {f}", "popfq",
                "add dword ptr [{p}], -1",
                "cmp dword ptr [{p}], 0",
                "pushfq", "pop {f}",
                f = inout(reg) f, p = in(reg) p,
            ),
            1 => asm!(
                "push {f}", "popfq",
                "sub dword ptr [{p}], {b:e}",
                "cmp dword ptr [{p}], 0",
                "jg 2f",
                "mov {a:e}, 1",
                "2:",
                "pushfq", "pop {f}",
                f = inout(reg) f, p = in(reg) p, a = inout(reg) a, b = in(reg) b,
            ),
            2 => asm!(
                "push {f}", "popfq",
                "dec {a:e}",
                "inc {b:e}",
                "cmp {a:e}, 0",
                "pushfq", "pop {f}",
                f = inout(reg) f, a = inout(reg) a, b = inout(reg) b,
            ),
            3 => asm!(
                "push {f}", "popfq",
                "sub {a:e}, {b:e}",
                "inc {b:e}",
                "add {a:e}, 0",
                "pushfq", "pop {f}",
                f = inout(reg) f, a = inout(reg) a, b = inout(reg) b,
            ),
            _ => asm!(
                "push {f}", "popfq",
                "add {a:e}, {b:e}",
                "mov dword ptr [{p}], {b:e}",
                "cmp {a:e}, 0",
                "pushfq", "pop {f}",
                f = inout(reg) f, p = in(reg) p, a = inout(reg) a, b = in(reg) b,
            ),
        }
        [a, b, std::ptr::read_volatile(p), f as u32]
    }
}

/// Every case from every (eax, ebx, dword) in VALS, flags clear and all set, in the JIT,
/// against the host CPU.
#[cfg(target_arch = "x86_64")]
#[test]
fn folded_result_flags_hardware() {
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
    let mut bad = Vec::new();
    for (k, ((name, _), &h)) in cases.iter().zip(&heads).enumerate() {
        let Some(&Ent::Done(i)) = j.map.get(&h) else {
            panic!("{name}: not compiled");
        };
        for &x in &VALS {
            for &y in &VALS {
                for &m in &VALS {
                    for fl in [0x2u32, 0x8d7] {
                        let r = &mut ctx.cpu.regs;
                        (r.eax, r.ebx, r.esi, r.esp) = (x, y, DATA, STACK);
                        ctx.cpu.flags = Flags::from_bits_retain(fl);
                        ctx.memory.write::<u32>(STACK, DONE);
                        ctx.memory.write::<u32>(DATA, m);
                        let _ = j.exec(&mut ctx, i);
                        let got = [
                            ctx.cpu.regs.eax,
                            ctx.cpu.regs.ebx,
                            ctx.memory.read::<u32>(DATA),
                            ctx.cpu.flags.bits() & MASK,
                        ];
                        let mut want = hw(k, x, y, m, fl);
                        want[3] &= MASK;
                        if got != want {
                            bad.push(format!(
                                "{name}: eax {x:#x} ebx {y:#x} m {m:#x} flags {fl:#x} -> {got:x?}, hw {want:x?}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} wrong: {}",
        bad.len(),
        bad[..bad.len().min(8)].join("; ")
    );
}

/// The same cases against the interpreter (registers, flags, the exit and memory).
#[test]
fn folded_result_flags() {
    check(cases(), true);
}

/// A loop like HBM 0x49e462. The ordinary edge needs only the untracked
/// bits, the poll needs CMP's flags, and a write into code needs ADD's.
#[test]
fn self_loop_flags() {
    use crate::ir::{Op, P_FLAGS, Target};
    use crate::{diff_run, front};
    use runtime::interp_api::Flow;

    let _serial = crate::tests_exec::serial();
    let mut ctx = test_ctx(1);
    for name in [
        "plain",
        "early store",
        "partial then store",
        "zero shift then store",
        "carry",
        "shift",
        "std",
        "cld",
        "fallback",
    ] {
        let (_, f) = case(name, move |a| {
            let mut l = a.create_label();
            a.set_label(&mut l)?;
            match name {
                "early store" => a.mov(dword_ptr(edi + ecx * 4), ebx)?,
                // Liveness calls every incoming flag dead (ADD writes them all),
                // but the store can leave with the ones INC or SHL 0 kept.
                "partial then store" => {
                    a.inc(ebx)?;
                    a.mov(dword_ptr(edi + ecx * 4), ebx)?;
                }
                "zero shift then store" => {
                    a.shl(ebx, 0)?;
                    a.mov(dword_ptr(edi + ecx * 4), ebx)?;
                }
                "carry" => {
                    a.inc(ebx)?;
                    a.adc(eax, 0)?;
                }
                "shift" => {
                    a.shl(ebx, 0)?;
                    a.sbb(eax, 0)?;
                }
                _ => {}
            }
            a.movzx(ebx, word_ptr(esi + ecx * 2))?;
            a.add(ebx, eax)?;
            a.mov(dword_ptr(edi + ecx * 4), ebx)?;
            match name {
                "std" => a.std()?,
                "cld" => a.cld()?,
                "fallback" => a.bswap(eax)?,
                _ => {}
            }
            a.inc(ecx)?;
            a.cmp(ecx, edx)?;
            a.jb(l)?;
            a.ret()
        });
        put(&mut ctx, CODE, name, &f);
        let formed = front::form(CODE, &|a| ctx.memory.read(a), &|a| {
            (CODE..CODE + SPAN).contains(&a)
        })
        .unwrap();
        let (r, st) = front::lower(&formed);
        assert_eq!(st.fallbacks, u32::from(name == "fallback"), "{name}");
        let ops = &r.blocks[0].ops;
        let edge = ops
            .iter()
            .find_map(|op| match op {
                Op::BrIf(_, Target::Block(e)) if e.to == 0 => Some(e),
                _ => None,
            })
            .expect("self edge");
        let arg = edge.args[P_FLAGS as usize];
        let poll = edge.poll.as_ref().unwrap().state[P_FLAGS as usize];
        assert_eq!(
            matches!(ops[arg as usize], Op::Param(P_FLAGS)),
            name == "plain",
            "{name}"
        );
        assert_eq!(arg != poll, name == "plain", "{name}");

        let mut j = Jit::new(&ctx).unwrap();
        j.sync = true;
        j.log_stores = true;
        j.pending = vec![CODE];
        j.compile_batch(&ctx);
        let Ent::Done(i) = j.map[&CODE] else {
            panic!("{name}: not compiled")
        };
        // Fall through after three iterations, poll during a longer run,
        // then overwrite the first instruction on the third iteration.
        let period = crate::POLL.load(std::sync::atomic::Ordering::Relaxed);
        for (limit, dest) in [(3, DATA + 0x400), (period + 1, DATA + 0x400), (3, CODE - 8)] {
            let g = &mut ctx.cpu.regs;
            (g.eax, g.ecx, g.edx, g.esi, g.edi, g.esp) = (u32::MAX, 0, limit, DATA, dest, STACK);
            ctx.cpu.flags = Flags::from_bits_retain(if name == "std" { 2 } else { 0x452 });
            ctx.memory.write::<u32>(STACK, DONE);
            ctx.memory.write::<u16>(DATA + 4, 1);
            let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
            assert!(bad.is_empty(), "{name} {limit} {dest:#x}: {bad:?}");
            if dest < CODE {
                assert!(matches!(x.flow, Flow::Next));
                assert_eq!(ctx.cpu.regs.ecx, 2);
            } else if limit > 3 {
                assert!(matches!(x.flow, Flow::Jump(CODE)));
                assert_eq!(ctx.cpu.regs.ecx, period);
            } else {
                assert!(matches!(x.flow, Flow::Ret(DONE)));
            }
        }
    }
}
