//! The long-mode pipeline where the host processor can't be the witness (tests_long_hw.rs
//! runs the rest on it), each with where its expected value comes from:
//!
//! - divide errors: the Intel SDM's conditions for #DE (DIV, IDIV: a zero divisor, or a
//!   quotient that doesn't fit). The translation raises the runtime's divide error naming the
//!   instruction; the nearest quotients that do fit run on the processor.
//! - trap instructions (int3, ud2, hlt, int n): a translation gap at their address, as in
//!   Rust mode, which has no translation for them either.
//! - addresses over 4 GiB and the gs segment: the guest's address space is 4 GiB and gs is
//!   the TEB (runtime `Regs64::gs_base`), so by construction: the low 32 bits of the address
//!   count, as Rust mode's `as u32`.
//! - builtin calls, redirects out of them, split functions: by construction from the
//!   runtime's contract (`call_builtin64`, `Context::redirect`), with the unsplit function's
//!   result on the processor as the split one's expected value.
//! - what the front end refuses, by reason.
//! - spin checks (`Op::Spin`): by construction from Rust mode's rule (tc func.rs: the
//!   runtime's `spin_wait` every time round a loop head, or every 4096th time the function's
//!   loop heads come round), with the loops' results by arithmetic.
//! - a mutation sample: deliberately wrong lowerings each have to differ from the processor.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::front_long::{Env, Target};
use crate::ir;
use crate::ir_long::{self, Bin, Callee, Cast, Cc, Flag, Func, Op, SseOp, Term};
use crate::llvm_long;
use crate::tests_long_hw::{
    Built, Case, Lib, Mem, State, Xl, assemble, case, check, compile, differences, host_runs,
    inputs, lay, leaves, lower, lower_env, translate,
};
use iced_x86::code_asm::*;
use iced_x86::{Instruction, Mnemonic};
use runtime::tcir::TFn;
use runtime::{Cont, Context, tcir_long};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

/// The message of the panic `f` ends in, if it does.
fn panic_of<T>(f: impl FnOnce() -> T) -> Option<String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(_) => None,
        Err(e) => Some(
            e.downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        ),
    }
}

/// The address of the case's first instruction with this mnemonic.
fn at(b: &Built, m: Mnemonic) -> u32 {
    b.instrs
        .iter()
        .find(|i| i.mnemonic() == m)
        .unwrap_or_else(|| panic!("{}: no {m:?}", b.name))
        .ip32()
}

/// The functions compiled and loaded: `funcs[k]` is `built[k]`'s.
fn load(built: &[&Built], funcs: &[Func], name: &str, extra: &[(&str, usize)]) -> (Xl, Lib) {
    let (ll, _) = llvm_long::module(funcs, true);
    let lib = compile(&ll, name, extra);
    let with: Vec<(&Built, TFn)> = built.iter().map(|b| (*b, lib.sym(b.start))).collect();
    (Xl::new(&lay(), &with), lib)
}

// ---- Divide errors.

/// Cases that raise #DE on a processor (Intel SDM vol. 2, DIV and IDIV: "#DE: If the source
/// operand (divisor) is 0. If the quotient is too large for the designated register."; for
/// IDIV the quotient's range is the signed one of the register).
pub(crate) fn faulting() -> Vec<(Case, Mnemonic)> {
    use Mnemonic::{Div, Idiv};
    let c = |name: &str, m, f: fn(&mut CodeAssembler) -> Result<(), IcedError>| {
        (
            case(name, move |a, _| {
                f(a)?;
                a.ret()
            }),
            m,
        )
    };
    vec![
        c("div r64 by zero", Div, |a| {
            a.xor(ecx, ecx)?;
            a.div(rcx)
        }),
        c("div r32 by zero", Div, |a| {
            a.xor(ecx, ecx)?;
            a.div(ecx)
        }),
        c("div r16 by zero", Div, |a| {
            a.xor(ecx, ecx)?;
            a.div(cx)
        }),
        c("div r8 by zero", Div, |a| {
            a.xor(ecx, ecx)?;
            a.div(cl)
        }),
        // Only the operand's own width is the divisor.
        c("div r32 by a register whose low half is zero", Div, |a| {
            a.mov(rcx, 0x1_0000_0000u64)?;
            a.div(ecx)
        }),
        c("idiv r64 by zero", Idiv, |a| {
            a.xor(ecx, ecx)?;
            a.idiv(rcx)
        }),
        c("idiv r8 by zero", Idiv, |a| {
            a.xor(ecx, ecx)?;
            a.idiv(cl)
        }),
        // 2^64 / 1.
        c("div r64, quotient 2^64", Div, |a| {
            a.mov(edx, 1)?;
            a.xor(eax, eax)?;
            a.mov(ecx, 1)?;
            a.div(rcx)
        }),
        // The upper half equal to the divisor: the smallest quotient that doesn't fit.
        c("div r64, upper half equal to the divisor", Div, |a| {
            a.mov(edx, 7)?;
            a.xor(eax, eax)?;
            a.mov(ecx, 7)?;
            a.div(rcx)
        }),
        c("div r32, quotient 2^32", Div, |a| {
            a.mov(edx, 1)?;
            a.xor(eax, eax)?;
            a.mov(ecx, 1)?;
            a.div(ecx)
        }),
        c("div r16, quotient 2^16", Div, |a| {
            a.mov(edx, 1)?;
            a.xor(eax, eax)?;
            a.mov(ecx, 1)?;
            a.div(cx)
        }),
        c("div r8, quotient 256", Div, |a| {
            a.mov(eax, 0x100)?;
            a.mov(ecx, 1)?;
            a.div(cl)
        }),
        // -2^63 / -1 = 2^63.
        c("idiv r64, -2^63 / -1", Idiv, |a| {
            a.mov(rax, 0x8000_0000_0000_0000u64)?;
            a.cqo()?;
            a.mov(rcx, -1i64)?;
            a.idiv(rcx)
        }),
        c("idiv r32, -2^31 / -1", Idiv, |a| {
            a.mov(eax, 0x8000_0000u32)?;
            a.cdq()?;
            a.mov(ecx, -1)?;
            a.idiv(ecx)
        }),
        c("idiv r16, 32768 / 1", Idiv, |a| {
            a.mov(eax, 0x8000)?;
            a.xor(edx, edx)?;
            a.mov(ecx, 1)?;
            a.idiv(cx)
        }),
        c("idiv r8, 128 / 1", Idiv, |a| {
            a.mov(eax, 128)?;
            a.mov(ecx, 1)?;
            a.idiv(cl)
        }),
        c("idiv r8, -129 / 1", Idiv, |a| {
            a.mov(eax, 0xff7f)?;
            a.mov(ecx, 1)?;
            a.idiv(cl)
        }),
        // 2^63 / 1 as a 128-bit dividend: positive, one past the largest quotient.
        c("idiv r64, 2^63 / 1", Idiv, |a| {
            a.mov(rax, 0x8000_0000_0000_0000u64)?;
            a.xor(edx, edx)?;
            a.mov(ecx, 1)?;
            a.idiv(rcx)
        }),
    ]
}

#[test]
fn a_divide_error_is_raised_at_the_instruction() {
    let l = lay();
    let (cases, ms): (Vec<Case>, Vec<Mnemonic>) = faulting().into_iter().unzip();
    let built = assemble(&cases, &l);
    let (mut xl, _lib) = translate(&built, "edge-de", true, &|_| {});
    let (state, mem) = inputs(&l).swap_remove(0);
    let mut wrong = Vec::new();
    for (b, m) in built.iter().zip(ms) {
        let ip = at(b, m);
        let msg = panic_of(|| xl.run(b.start, &state, &mem));
        let want = format!("divide error (#DE) at {ip:#x}");
        match msg {
            Some(s) if s.contains(&want) => {}
            other => wrong.push(format!("{}: wanted \"{want}\", got {other:?}", b.name)),
        }
        // The error is the runtime's "divide-error" failure at that instruction.
        let noted = runtime::take_failure();
        if noted != Some(("divide-error", ip)) {
            wrong.push(format!("{}: failure noted as {noted:?}", b.name));
        }
        // The registers are in the Context as the instructions before left them (rcx is
        // 0x14 in this input).
        if b.name.ends_with("by zero") && xl.ctx.cpu64.regs.rcx != 0 {
            wrong.push(format!("{}: rcx {:#x}", b.name, xl.ctx.cpu64.regs.rcx));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The nearest quotients that fit, on the processor: none may be taken for an error.
#[test]
fn the_largest_quotients_that_fit_divide() {
    let c = |name: &str, f: fn(&mut CodeAssembler) -> Result<(), IcedError>| {
        case(name, move |a, _| {
            f(a)?;
            a.ret()
        })
    };
    check(
        vec![
            // (5 * 2^64 - 1) / 5 = 2^64 - 1, remainder 4.
            c("div r64, quotient 2^64 - 1", |a| {
                a.mov(edx, 4)?;
                a.mov(rax, -1i64)?;
                a.mov(ecx, 5)?;
                a.div(rcx)
            }),
            c("div r32, quotient 2^32 - 1", |a| {
                a.mov(edx, 4)?;
                a.mov(eax, -1)?;
                a.mov(ecx, 5)?;
                a.div(ecx)
            }),
            c("div r16, quotient 2^16 - 1", |a| {
                a.mov(edx, 4)?;
                a.mov(eax, 0xffff)?;
                a.mov(ecx, 5)?;
                a.div(cx)
            }),
            c("div r8, quotient 255", |a| {
                a.mov(eax, 255)?;
                a.mov(ecx, 1)?;
                a.div(cl)
            }),
            c("idiv r64, -2^63 / 1", |a| {
                a.mov(rax, 0x8000_0000_0000_0000u64)?;
                a.cqo()?;
                a.mov(ecx, 1)?;
                a.idiv(rcx)
            }),
            c("idiv r64, (2^63 - 1) / 1", |a| {
                a.mov(rax, 0x7fff_ffff_ffff_ffffu64)?;
                a.cqo()?;
                a.mov(ecx, 1)?;
                a.idiv(rcx)
            }),
            c("idiv r64, (2^63 - 1) / -1", |a| {
                a.mov(rax, 0x7fff_ffff_ffff_ffffu64)?;
                a.cqo()?;
                a.mov(rcx, -1i64)?;
                a.idiv(rcx)
            }),
            c("idiv r32, -2^31 / 1", |a| {
                a.mov(eax, 0x8000_0000u32)?;
                a.cdq()?;
                a.mov(ecx, 1)?;
                a.idiv(ecx)
            }),
            c("idiv r16, -32768 / 1", |a| {
                a.mov(eax, 0x8000)?;
                a.cwd()?;
                a.mov(ecx, 1)?;
                a.idiv(cx)
            }),
            c("idiv r8, -128 / 1", |a| {
                a.mov(eax, 0xff80)?;
                a.mov(ecx, 1)?;
                a.idiv(cl)
            }),
            c("idiv r8, 128 / -1", |a| {
                a.mov(eax, 128)?;
                a.mov(ecx, -1)?;
                a.idiv(cl)
            }),
            c("idiv r8, 127 / 1", |a| {
                a.mov(eax, 127)?;
                a.mov(ecx, 1)?;
                a.idiv(cl)
            }),
            // The remainder has the dividend's sign.
            c("idiv r64, -7 / 2", |a| {
                a.mov(rax, -7i64)?;
                a.cqo()?;
                a.mov(ecx, 2)?;
                a.idiv(rcx)
            }),
            c("idiv r32, 7 / -2", |a| {
                a.mov(eax, 7)?;
                a.cdq()?;
                a.mov(ecx, -2)?;
                a.idiv(ecx)
            }),
        ],
        "edge-quotients",
    );
}

// ---- Trap instructions.

thread_local! {
    pub(crate) static TRAP_HANDLER: Cell<Option<fn(&mut Context, u32, u32) -> Option<u32>>> =
        const { Cell::new(None) };
    static LAST_TRAP: Cell<Option<(u32, u32, u64)>> = const { Cell::new(None) };
    static TRAP_RESUME: Cell<(u32, u64)> = const { Cell::new((0, 0)) };
}

fn dispatch_trap_hook(ctx: &mut Context, code: u32, ip: u32) -> Option<u32> {
    TRAP_HANDLER.with(|h| h.get().and_then(|f| f(ctx, code, ip)))
}

pub(crate) fn ensure_trap_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| runtime::set_trap64_hook(dispatch_trap_hook));
}

#[test]
fn a_trap_instruction_is_a_translation_gap() {
    let l = lay();
    let cases = vec![
        case("hlt", |a, _| {
            a.mov(eax, 8)?;
            a.hlt()
        }),
        case("int 0x2e", |a, _| {
            a.mov(eax, 9)?;
            a.add(rcx, 2)?;
            a.int(0x2e)?;
            // Never reached, and not lowered.
            a.mov(eax, 6)?;
            a.ret()
        }),
    ];
    let built = assemble(&cases, &l);
    let traps = [Mnemonic::Hlt, Mnemonic::Int];
    let mut wrong = Vec::new();
    for (b, m) in built.iter().zip(traps) {
        let f = lower(b).unwrap_or_else(|r| panic!("{}: refused: {r:?}", b.name));
        if f.gaps != [at(b, m)] {
            wrong.push(format!("{}: gaps {:x?}", b.name, f.gaps));
        }
        if !leaves(&f).contains(&ir::EXIT_GAP) {
            wrong.push(format!("{}: doesn't leave with EXIT_GAP", b.name));
        }
    }
    let (mut xl, _lib) = translate(&built, "edge-gap", true, &|_| {});
    let (state, mem) = inputs(&l).swap_remove(0);
    for (b, m) in built.iter().zip(traps) {
        let ip = at(b, m);
        let msg = panic_of(|| xl.run(b.start, &state, &mem));
        let want = format!("translation gap at {ip:#x}");
        match msg {
            Some(s) if s.contains(&want) => {}
            other => wrong.push(format!("{}: wanted \"{want}\", got {other:?}", b.name)),
        }
        let noted = runtime::take_failure();
        if noted != Some(("translation-gap", ip)) {
            wrong.push(format!("{}: failure noted as {noted:?}", b.name));
        }
    }
    // What ran before the gap is in the Context.
    let r = &xl.ctx.cpu64.regs;
    if (r.rax, r.rcx) != (9, state.gpr[1] + 2) {
        wrong.push(format!(
            "before int 0x2e: rax {:#x}, rcx {:#x}",
            r.rax, r.rcx
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Issue 3123: reached `int3`, `int1`, and `ud2` raise native Windows exceptions
/// (`0x80000003`, `0x80000004`, `0xc000001d`) at their address: without a handler they panic
/// naming code and address; with a handler they deliver the exact code and address, allow
/// resuming past the trap, and allow redirecting into an outer recursive activation.
#[test]
fn int3_int1_and_ud2_raise_native_exceptions() {
    ensure_trap_hook();
    let l = lay();
    let cases = vec![
        case("int3", |a, _| {
            a.mov(eax, 11)?;
            a.int3()?;
            a.add(eax, 100)?;
            a.ret()
        }),
        case("int1", |a, _| {
            a.mov(eax, 22)?;
            a.db(&[0xf1])?; // int1 (ICEBP)
            a.add(eax, 200)?;
            a.ret()
        }),
        case("ud2", |a, _| {
            a.mov(eax, 33)?;
            a.ud2()?;
            a.add(eax, 300)?;
            a.ret()
        }),
    ];
    let built = assemble(&cases, &l);
    let specs = [
        (Mnemonic::Int3, 0x8000_0003u32, 11u64, 111u64),
        (Mnemonic::Int1, 0x8000_0004u32, 22u64, 222u64),
        (Mnemonic::Ud2, 0xc000_001du32, 33u64, 333u64),
    ];
    for (b, &(m, code, _, _)) in built.iter().zip(&specs) {
        let f = lower(b).unwrap_or_else(|r| panic!("{}: refused: {r:?}", b.name));
        assert!(
            f.gaps.is_empty(),
            "{}: unexpected gaps {:x?}",
            b.name,
            f.gaps
        );
        assert!(
            f.blocks
                .iter()
                .any(|blk| blk.term == Term::Trap { code, at: at(b, m) }),
            "{}: missing Term::Trap",
            b.name
        );
    }
    let (mut xl, _lib) = translate(&built, "edge-traps", true, &|_| {});
    let (state, mem) = inputs(&l).swap_remove(0);

    // 1. Without a handler: panics naming code and address, records "trap64", preserves regs.
    TRAP_HANDLER.set(None);
    for (b, &(m, code, before_rax, _)) in built.iter().zip(&specs) {
        let ip = at(b, m);
        let msg = panic_of(|| xl.run(b.start, &state, &mem));
        let want = format!("exception {code:#010x} at {ip:#x}");
        assert!(
            msg.as_deref().is_some_and(|s| s.contains(&want)),
            "{}: wanted \"{want}\", got {msg:?}",
            b.name
        );
        assert_eq!(runtime::take_failure(), Some(("trap64", ip)), "{}", b.name);
        assert_eq!(xl.ctx.cpu64.regs.rax, before_rax, "{}", b.name);
    }

    // 2. With a handler that resumes at the instruction after the trap: continues cleanly.
    fn resume_past_trap(ctx: &mut Context, code: u32, ip: u32) -> Option<u32> {
        LAST_TRAP.set(Some((code, ip, ctx.cpu64.regs.rax)));
        let (to, stack) = TRAP_RESUME.get();
        if stack != 0 {
            ctx.cpu64.regs.rsp = stack;
        }
        Some(to)
    }
    TRAP_HANDLER.set(Some(resume_past_trap));
    for (b, &(m, code, before_rax, after_rax)) in built.iter().zip(&specs) {
        let instr = b.instrs.iter().find(|i| i.mnemonic() == m).unwrap();
        let ip = instr.ip32();
        let next = instr.next_ip32();
        LAST_TRAP.set(None);
        TRAP_RESUME.set((next, 0));
        let (out, _) = xl.run(b.start, &state, &mem);
        assert_eq!(LAST_TRAP.get(), Some((code, ip, before_rax)), "{}", b.name);
        assert_eq!(out.gpr[0], after_rax, "{}", b.name);
        assert_eq!(xl.ctx.depth, 0, "{}", b.name);
    }

    // 3. A trap handler redirecting to an outer recursive activation's return address
    //    (review 8.3: llvm_long.rs Term::Call reloads all guest state from Context).
    let rec = assemble(
        &[case("trap redirect to outer activation", |a, _| {
            let (mut f, mut leaf, mut back) =
                (a.create_label(), a.create_label(), a.create_label());
            a.mov(ecx, 2)?;
            a.call(f)?;
            a.add(rax, 1000)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.test(ecx, ecx)?;
            a.je(leaf)?;
            a.push(rcx)?;
            a.dec(ecx)?;
            a.call(f)?;
            a.set_label(&mut back)?;
            a.pop(rbx)?;
            a.add(rax, rbx)?;
            a.ret()?;
            a.set_label(&mut leaf)?;
            a.mov(eax, 7)?;
            a.ud2()?;
            a.ret()
        })],
        &l,
    );
    let rb = &rec[0];
    let back = rb
        .instrs
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Call)
        .nth(1)
        .unwrap()
        .next_ip32();
    let ud2_ip = at(rb, Mnemonic::Ud2);
    let (mut rxl, _rlib) = translate(&rec, "edge-trap-unwind", true, &|_| {});
    // Stack at `back` inside f(2): top - 8 (main's ret) - 8 (push rcx=2).
    let outer_rsp = l.top - 16;
    LAST_TRAP.set(None);
    TRAP_RESUME.set((back, outer_rsp));
    let (out, _) = rxl.run(rb.start, &state, &mem);
    TRAP_HANDLER.set(None);
    assert_eq!(LAST_TRAP.get(), Some((0xc000_001d, ud2_ip, 7)));
    // Resumed in f(2): rax=7, pops rbx=2 -> rax=9, returns to main -> +1000 = 1009.
    assert_eq!((out.gpr[0], out.gpr[4]), (1009, l.top + 8));
    assert_eq!(rxl.ctx.depth, 0);
}

/// Issue 3159: `stc; call f` where `f` starts with `sbb eax, eax` returns `-1` when `f` enters
/// through `runtime::tcir::enter_with_flags` (what tc's tcir_long wrapper emits for flag-reading
/// callees), matching the host processor.
#[test]
fn cross_call_flags_work_with_enter_with_flags() {
    let l = lay();
    let cases = vec![
        case("stc; call f (sbb eax, eax)", |a, _| {
            let mut f = a.create_label();
            a.stc()?;
            a.call(f)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.sbb(eax, eax)?;
            a.ret()
        }),
        case("clc; call f (sbb eax, eax)", |a, _| {
            let mut f = a.create_label();
            a.clc()?;
            a.call(f)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.sbb(eax, eax)?;
            a.ret()
        }),
    ];
    let built = assemble(&cases, &l);
    // Split each case into caller (function 0) and callee `f` (function 1) so the call goes
    // through `tcc_<callee>` -> `runtime::tcir::enter_with_flags`.
    thread_local! {
        static CALLEE: Cell<(u32, Option<TFn>)> = const { Cell::new((0, None)) };
    }
    fn callee_wrapper(ctx: &mut Context, entry: u32) -> u32 {
        let (whole, t) = CALLEE.get();
        ctx.depth += 1;
        let r = runtime::tcir::enter_with_flags(ctx, entry, whole, t.unwrap());
        ctx.depth -= 1;
        r
    }
    extern "C-unwind" fn tcc_callee(st: *mut u8, entry: u32) -> u32 {
        unsafe { runtime::tcir::shim(st, entry, callee_wrapper) }
    }

    let (state, mem) = inputs(&l).swap_remove(0);
    for (idx, (b, want_eax)) in built.iter().zip([0xffff_ffffu64, 0u64]).enumerate() {
        let callee_pc = b.blocks[2].0;
        let caller_blocks: Vec<(u32, &[Instruction])> =
            b.blocks[..2].iter().map(|(a, is)| (*a, &is[..])).collect();
        let callee_blocks: Vec<(u32, &[Instruction])> =
            b.blocks[2..].iter().map(|(a, is)| (*a, &is[..])).collect();
        let direct = |t: u32| {
            if t == callee_pc {
                Target::Func {
                    owner: callee_pc,
                    pc: callee_pc,
                }
            } else {
                Target::Dispatch
            }
        };
        let env = Env {
            direct: &direct,
            hinted: &|_| None,
            siblings: &HashSet::new(),
            spins: &HashMap::new(),
            barriers: &HashSet::new(),
            coverage: None,
        };
        let f_caller = crate::front_long::lower(b.start, &caller_blocks, &env).unwrap();
        let f_callee = crate::front_long::lower(callee_pc, &callee_blocks, &env).unwrap();
        let (ll, _) = llvm_long::module(&[f_caller, f_callee], true);
        let sym_name = format!("tcc_{callee_pc:x}");
        let lib = compile(
            &ll,
            &format!("edge-callflags-{idx}"),
            &[(&sym_name, tcc_callee as *const () as usize)],
        );
        CALLEE.set((callee_pc, Some(lib.sym(callee_pc))));
        let mut xl = Xl::new(&l, &[(b, lib.sym(b.start))]);
        let (out, _) = xl.run(b.start, &state, &mem);
        let host = host_runs(std::slice::from_ref(b), &[(state.clone(), mem.clone())]);
        assert_eq!(out.gpr[0], want_eax, "{}", b.name);
        assert_eq!(out.gpr[0], host[0][0].0.gpr[0], "{}", b.name);
    }
}

// ---- Addresses.

fn u64_at(m: &Mem, off: usize) -> u64 {
    u64::from_le_bytes(m.data[off..off + 8].try_into().unwrap())
}

/// The guest's address space is 4 GiB: only an address's low 32 bits count, whatever the
/// registers hold (Rust mode's `as u32` on every address).
#[test]
fn only_the_low_half_of_an_address_counts() {
    let l = lay();
    let cases = vec![case("addresses over 4 GiB", |a, l| {
        a.mov(rsi, 0x1_0000_0000u64 + l.data + 0x100)?;
        a.mov(rax, qword_ptr(rsi))?;
        a.mov(qword_ptr(rsi + 0x40), rcx)?;
        a.mov(rdx, 0x7_0000_0000u64)?; // exit-kind-lint: ok (an address)
        a.mov(r8, qword_ptr(rsi + rdx + 8))?;
        // lea is arithmetic: all 64 bits.
        a.lea(r9, qword_ptr(rsi + rdx + 8))?;
        // A sum that carries out of the low half.
        a.mov(rbx, 0xffff_fff0u64)?;
        a.lea(rdi, qword_ptr(l.data + 0x210))?;
        a.movzx(r10d, word_ptr(rdi + rbx))?;
        a.ret()
    })];
    let built = assemble(&cases, &l);
    let (mut xl, _lib) = translate(&built, "edge-ea", true, &|_| {});
    for (state, mem) in inputs(&l) {
        let (out, after) = xl.run(built[0].start, &state, &mem);
        assert_eq!(out.gpr[0], u64_at(&mem, 0x100), "the load");
        assert_eq!(u64_at(&after, 0x140), state.gpr[1], "the store");
        assert_eq!(out.gpr[8], u64_at(&mem, 0x108), "base + index");
        let lea = 0x8_0000_0000 + l.data + 0x108; // exit-kind-lint: ok (an address)
        assert_eq!(out.gpr[9], lea, "lea");
        let w = u16::from_le_bytes(mem.data[0x200..0x202].try_into().unwrap());
        assert_eq!(out.gpr[10], w as u64, "a carry out of the low half");
        // Nothing else was written.
        let mut expect = mem.clone();
        expect.data[0x140..0x148].copy_from_slice(&state.gpr[1].to_le_bytes());
        assert_eq!(after.data, expect.data);
    }
}

/// gs: is the TEB: `Regs64::gs_base` is added (the harness puts it at data + 0x800).
#[test]
fn gs_addresses_the_teb() {
    let l = lay();
    let cases = vec![case("gs", |a, _| {
        a.mov(rax, qword_ptr(0x30).gs())?;
        a.mov(qword_ptr(0x48).gs(), rcx)?;
        a.mov(edx, 0x10)?;
        a.mov(r8d, dword_ptr(rdx + 4).gs())?;
        a.add(byte_ptr(rdx + rdx * 2).gs(), 1)?;
        a.ret()
    })];
    let built = assemble(&cases, &l);
    let (mut xl, _lib) = translate(&built, "edge-gs", true, &|_| {});
    for (state, mem) in inputs(&l) {
        let (out, after) = xl.run(built[0].start, &state, &mem);
        assert_eq!(out.gpr[0], u64_at(&mem, 0x830));
        assert_eq!(u64_at(&after, 0x848), state.gpr[1]);
        assert_eq!(out.gpr[8], u64_at(&mem, 0x814) as u32 as u64);
        assert_eq!(after.data[0x830], mem.data[0x830].wrapping_add(1));
    }
}

// ---- Refusals.

#[test]
fn what_the_front_end_refuses() {
    let l = lay();
    type F = fn(&mut CodeAssembler) -> Result<(), IcedError>;
    let mut list: Vec<(&str, Mnemonic, F)> = Vec::new();
    let mut r = |why, m, f: F| list.push((why, m, f));
    r("lock prefix", Mnemonic::Adc, |a| {
        a.lock().adc(qword_ptr(rsi), rax)
    });
    r("lock prefix", Mnemonic::Sbb, |a| {
        a.lock().sbb(dword_ptr(rsi), eax)
    });
    r("fs segment", Mnemonic::Mov, |a| {
        a.mov(rax, qword_ptr(0x30).fs())
    });
    // No program here has these.
    r("no test", Mnemonic::Fbld, |a| {
        a.fbld(tbyte_ptr(rsi))?;
        a.fstp(st0)
    });
    r("no test", Mnemonic::Fcomi, |a| a.fcomi(st0, st1));
    r("no test", Mnemonic::Cvtpi2ps, |a| a.cvtpi2ps(xmm0, mm1));
    // An x87 stack whose depth isn't the function's own business.
    r("x87 stack over- or underflow", Mnemonic::Fstp, |a| {
        a.fstp(qword_ptr(rsi))
    });
    r("x87 stack over- or underflow", Mnemonic::Fadd, |a| {
        a.fld1()?;
        a.fadd_2(st0, st1)?;
        a.fstp(st0)
    });
    r("x87 stack over- or underflow", Mnemonic::Fldz, |a| {
        for _ in 0..8 {
            a.fld1()?;
        }
        a.fldz()
    });
    r(
        "values on the x87 stack where it leaves",
        Mnemonic::Ret,
        |a| a.fld(dword_ptr(rsi)),
    );
    r(
        "values on the x87 stack where it leaves",
        Mnemonic::Call,
        |a| {
            a.fld1()?;
            a.call(rax)?;
            a.fstp(st0)
        },
    );
    r("x87 stack depths differ", Mnemonic::Fldz, |a| {
        let mut l = a.create_label();
        a.fld1()?;
        a.test(eax, eax)?;
        a.je(l)?;
        a.fld1()?;
        a.set_label(&mut l)?;
        a.fldz()?;
        a.fcompp()
    });
    r("no test", Mnemonic::Rdtsc, |a| a.rdtsc());
    // 16-bit pushes and pops move the stack by 2: no compiler here emits them.
    r("operand size", Mnemonic::Push, |a| a.push(ax));
    r("operand size", Mnemonic::Pop, |a| a.pop(cx));
    let cases: Vec<Case> = list
        .iter()
        .map(|&(why, m, f)| {
            case(format!("{why}: {m:?}"), move |a, _| {
                a.nop()?;
                f(a)?;
                a.ret()
            })
        })
        .collect();
    let built = assemble(&cases, &l);
    let mut wrong = Vec::new();
    for (b, (why, m, _)) in built.iter().zip(&list) {
        match lower(b) {
            Ok(_) => wrong.push(format!("{}: lowered", b.name)),
            Err(r) => {
                if (r.why, r.mnemonic, r.at) != (*why, *m, at(b, *m)) {
                    wrong.push(format!("{}: refused as {r:x?}", b.name));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// ---- Builtin calls.

thread_local! {
    /// Where the test builtin redirects to (0: nowhere), and the stack pointer it leaves.
    static REDIRECT: Cell<(u32, u64)> = const { Cell::new((0, 0)) };
    /// How often it ran, and the return address it was called from.
    static CALLS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// A builtin, as winapi's are: called with the runtime's return marker pushed, which it
/// pops; arguments in rcx and rdx, the result in rax.
fn builtin(ctx: &mut Context) -> Cont {
    assert_eq!(ctx.pop64(), runtime::RETURN_FROM_X86_ADDR32 as u64);
    let r = &mut ctx.cpu64.regs;
    r.rax = r.rcx.wrapping_mul(3).wrapping_add(r.rdx);
    CALLS.set((CALLS.get().0 + 1, ctx.cpu.regs.eip_context));
    let (to, stack) = REDIRECT.get();
    if to != 0 {
        // What an exception's handler or a longjmp does.
        ctx.redirect = to;
        ctx.cpu64.regs.rsp = stack;
    }
    Cont(Context::return_from_x86, 0)
}

/// The C entry tc writes for a builtin of a module without a layout.
extern "C-unwind" fn tcb_edge(st: *mut u8, next: u32) -> u32 {
    unsafe { tcir_long::builtin_shim(st, next, builtin) }
}

const BUILTIN_AT: u32 = 0x7ff0_1000;

/// Lowered with every `call` through memory hinted as the builtin at `BUILTIN_AT`, direct
/// calls of the case's `int3` (an import thunk's stand-in) as the builtin by symbol, and
/// other direct calls as calls of the case's own function.
fn lower_with_builtins(b: &Built) -> Func {
    let own: HashSet<u32> = b.blocks.iter().map(|(pc, _)| *pc).collect();
    let thunk = b
        .instrs
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Int3)
        .map(|i| i.ip32());
    let hinted: HashSet<u32> = b
        .instrs
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Call && i.op0_kind() == iced_x86::OpKind::Memory)
        .map(|i| i.ip32())
        .collect();
    let direct = |t: u32| {
        if Some(t) == thunk {
            Target::Builtin(Callee::Builtin("tcb_edge".into()))
        } else if own.contains(&t) {
            Target::Func {
                owner: b.start,
                pc: t,
            }
        } else {
            Target::Dispatch
        }
    };
    let env = Env {
        direct: &direct,
        hinted: &|ip| {
            hinted
                .contains(&ip)
                .then_some(Callee::BuiltinAt(BUILTIN_AT))
        },
        siblings: &HashSet::new(),
        spins: &HashMap::new(),
        barriers: &HashSet::new(),
        coverage: None,
    };
    lower_env(b, &env).unwrap_or_else(|r| panic!("{}: refused: {r:?}", b.name))
}

fn builtin_cases() -> Vec<Case> {
    vec![
        // A builtin called in the middle of a block, twice: the block goes on after each.
        case("hinted builtin calls", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(ecx, 5)?;
            a.mov(edx, 7)?;
            a.call(qword_ptr(rsi))?;
            a.mov(rbx, rax)?;
            a.mov(ecx, 100)?;
            a.call(qword_ptr(rsi + 8))?;
            a.add(rax, rbx)?;
            a.ret()
        }),
        // The builtin by symbol, behind a direct call.
        case("a builtin by symbol", |a, _| {
            let mut thunk = a.create_label();
            a.mov(ecx, 11)?;
            a.mov(edx, 1)?;
            a.call(thunk)?;
            a.add(rax, 1000)?;
            a.ret()?;
            a.set_label(&mut thunk)?;
            a.int3()
        }),
        // A builtin two calls down that may redirect to the last block here.
        case("a redirect from a builtin", |a, l| {
            let (mut g, mut h) = (a.create_label(), a.create_label());
            a.mov(rsi, l.data + 0x100)?;
            a.mov(ecx, 2)?;
            a.mov(edx, 1)?;
            a.call(g)?;
            a.add(rax, 1)?;
            a.ret()?;
            a.set_label(&mut g)?;
            a.call(h)?;
            a.add(rax, 0x10)?;
            a.ret()?;
            a.set_label(&mut h)?;
            a.call(qword_ptr(rsi))?;
            a.add(rax, 0x100)?;
            a.ret()?;
            // The handler.
            a.mov(ebx, 77)?;
            a.ret()
        }),
    ]
}

#[test]
fn builtin_calls_and_redirects() {
    let l = lay();
    let built = assemble(&builtin_cases(), &l);
    let mut built = built;
    // The first case as one block, as when tc doesn't end a block at a builtin's call: the
    // block goes on after the call, in a further part of itself.
    built[0] = Built {
        name: built[0].name.clone(),
        start: built[0].start,
        whole: built[0].whole,
        bytes: built[0].bytes.clone(),
        instrs: built[0].instrs.clone(),
        blocks: vec![(built[0].start, built[0].instrs.clone())],
        undef: built[0].undef,
        x87: built[0].x87,
    };
    let funcs: Vec<Func> = built.iter().map(lower_with_builtins).collect();
    // A builtin call is a call that may leave the function (EXIT_UNWIND) with what the
    // builtin redirected to.
    assert!(leaves(&funcs[0]).contains(&ir::EXIT_UNWIND));
    assert_eq!(
        funcs[0]
            .blocks
            .iter()
            .map(|b| (b.label.pc, b.label.part))
            .collect::<Vec<_>>(),
        [
            (built[0].start, 0),
            (built[0].start, 1),
            (built[0].start, 2)
        ]
    );
    let refs: Vec<&Built> = built.iter().collect();
    let (mut xl, _lib) = load(
        &refs,
        &funcs,
        "edge-builtin",
        &[("tcb_edge", tcb_edge as *const () as usize)],
    );
    xl.ctx.blocks = runtime::CodeMap::made(&[(BUILTIN_AT, builtin as runtime::ContFn)]);
    let (state, mem) = inputs(&l).swap_remove(0);
    let top = l.top;

    // Twice in one block: 3*5+7 = 22, then 3*100+7 = 307; the stack is level after each.
    REDIRECT.set((0, 0));
    CALLS.set((0, 0));
    let (out, after) = xl.run(built[0].start, &state, &mem);
    assert_eq!((out.gpr[0], out.gpr[3]), (22 + 307, 22));
    assert_eq!(out.gpr[4], top + 8);
    let second = built[0]
        .instrs
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Call)
        .nth(1)
        .unwrap();
    assert_eq!(
        CALLS.get(),
        (2, second.next_ip32()),
        "calls, and the last one's return address"
    );
    // The return marker was written below the stack pointer and nothing else.
    assert_eq!(after.data, mem.data);

    // By symbol: 3*11+1 = 34.
    CALLS.set((0, 0));
    let (out, _) = xl.run(built[1].start, &state, &mem);
    assert_eq!(out.gpr[0], 34 + 1000);
    assert_eq!(out.gpr[4], top + 8);
    assert_eq!(CALLS.get().0, 1);

    // Without a redirect the calls return in turn: 3*2+1 = 7.
    let (out, _) = xl.run(built[2].start, &state, &mem);
    assert_eq!(out.gpr[0], 7 + 0x100 + 0x10 + 1);
    assert_eq!((out.gpr[3], out.gpr[4]), (state.gpr[3], top + 8));

    // With one, every caller is left at once and the handler runs with the stack the
    // builtin set.
    let handler = built[2].blocks.last().unwrap().0;
    REDIRECT.set((handler, top));
    let (out, _) = xl.run(built[2].start, &state, &mem);
    REDIRECT.set((0, 0));
    assert_eq!(out.gpr[0], 7, "nothing after the calls ran");
    assert_eq!((out.gpr[3], out.gpr[4]), (77, top + 8));
    assert_eq!(xl.ctx.depth, 0);
    assert_eq!(xl.ctx.redirect, 0);

    // The same from the symbol's entry: the redirect is where the run goes on.
    let handler = built[2].blocks.last().unwrap().0;
    REDIRECT.set((handler, top));
    let (out, _) = xl.run(built[1].start, &state, &mem);
    REDIRECT.set((0, 0));
    assert_eq!((out.gpr[0], out.gpr[3]), (34, 77));
}

/// A call of this function's own blocks goes through its C entry; the module names it.
#[test]
fn a_module_lists_the_c_entries_it_calls() {
    let l = lay();
    let built = assemble(&builtin_cases()[2..], &l);
    let f = lower_with_builtins(&built[0]);
    let (ll, owners) = llvm_long::module(&[f], true);
    assert_eq!(owners.into_iter().collect::<Vec<_>>(), [built[0].start]);
    let entry = format!("declare i32 @tcc_{:x}(ptr, i32)", built[0].start);
    assert!(ll.contains(&entry), "{ll}");
    assert!(ll.contains("declare i32 @tcir_long_builtin_at(ptr, i32, i32)"));
    assert!(ll.contains("@tcir_xmm_off = external global i64"));
    assert!(ll.contains("@tcir_long_regs_off = external global i64"));
    assert!(ll.contains(&format!(
        "define i64 @t_{:x}(ptr %st, ptr %mem, i32 %entry)",
        built[0].start
    )));
}

// ---- Split functions.

/// `b` as two chunks: its blocks before block `n`, and from it.
fn split(b: &Built, n: usize) -> (Built, Built) {
    let cut = b.blocks[n].0;
    let part = |name: &str, start: u32, blocks: &[(u32, Vec<Instruction>)]| Built {
        name: format!("{} ({name})", b.name),
        start,
        whole: b.start,
        bytes: b.bytes[(start - b.start) as usize..].to_vec(),
        instrs: blocks.iter().flat_map(|(_, is)| is.clone()).collect(),
        blocks: blocks.to_vec(),
        undef: b.undef,
        x87: b.x87,
    };
    (
        part("first chunk", b.start, &b.blocks[..n]),
        part("second chunk", cut, &b.blocks[n..]),
    )
}

/// A function tc split in two (TC_MAX_FUNC_BLOCKS): jumps between the chunks leave with the
/// address as a return does, calls go through the other chunk's C entry. The result is the
/// unsplit function's on the processor.
#[test]
fn a_split_function_runs_as_the_whole_one() {
    let l = lay();
    let cases = vec![case("split", |a, _| {
        let (mut b1, mut m, mut f) = (a.create_label(), a.create_label(), a.create_label());
        a.add(rax, 1)?;
        a.lea(rdx, qword_ptr(m))?;
        // An indirect jump into the other chunk.
        a.jmp(rdx)?;
        a.set_label(&mut b1)?;
        a.add(rax, 0x10)?;
        // A call into the other chunk.
        a.call(f)?;
        a.add(rax, 0x100)?;
        a.ret()?;
        // The second chunk.
        a.set_label(&mut m)?;
        a.add(rax, 2)?;
        // A direct jump back into the first.
        a.jmp(b1)?;
        a.set_label(&mut f)?;
        a.add(rax, 0x1000)?;
        a.ret()
    })];
    let built = assemble(&cases, &l);
    let whole = &built[0];
    assert_eq!(whole.blocks.len(), 5, "{:x?}", whole.blocks);
    let (one, two) = split(whole, 3);
    let pcs = |b: &Built| b.blocks.iter().map(|(pc, _)| *pc).collect::<HashSet<u32>>();
    let lower_chunk = |me: &Built, other: &Built| {
        let (mine, theirs) = (pcs(me), pcs(other));
        let direct = |t: u32| {
            if mine.contains(&t) {
                Target::Func {
                    owner: me.start,
                    pc: t,
                }
            } else if theirs.contains(&t) {
                Target::Func {
                    owner: other.start,
                    pc: t,
                }
            } else {
                Target::Dispatch
            }
        };
        let env = Env {
            direct: &direct,
            hinted: &|_| None,
            siblings: &theirs,
            spins: &HashMap::new(),
            barriers: &HashSet::new(),
            coverage: None,
        };
        lower_env(me, &env).unwrap_or_else(|r| panic!("{}: refused: {r:?}", me.name))
    };
    let funcs = [lower_chunk(&one, &two), lower_chunk(&two, &one)];
    assert_eq!(funcs[0].siblings.len(), 2);
    // The second chunk's jump to the first's block leaves as a return to it does.
    let jump = &funcs[1].blocks[0].term;
    assert_eq!(
        *jump,
        Term::Jump(ir_long::To::Out(ir::EXIT_RET, one.blocks[1].0)),
    );
    let (ll, owners) = llvm_long::module(&funcs, true);
    assert_eq!(owners.into_iter().collect::<Vec<_>>(), [two.start]);
    let lib = compile(&ll, "edge-split", &[]);
    let with = [(&one, lib.sym(one.start)), (&two, lib.sym(two.start))];
    let mut xl = Xl::new(&l, &with);
    let ins = inputs(&l);
    let host = host_runs(&built, &ins);
    for ((state, mem), want) in ins.iter().zip(&host[0]) {
        let got = xl.run(whole.start, state, mem);
        assert_eq!(got.0.gpr, want.0.gpr);
        assert_eq!(got.0.flags & !whole.undef, want.0.flags & !whole.undef);
        assert_eq!(got.1, want.1);
        assert_eq!(got.0.gpr[0], state.gpr[0].wrapping_add(0x1113));
    }
}

// ---- Spin checks.

thread_local! {
    /// How often the test's `tcir_spin` ran.
    static SPUN: Cell<u32> = const { Cell::new(0) };
}

extern "C" fn spin_stub() {
    SPUN.set(SPUN.get() + 1);
}

/// rax = the sum of 1..=n, in a loop; then of 1..=m in a second one, added.
fn two_loops(n: u32, m: u32) -> Case {
    case(format!("loops of {n} and {m}"), move |a, _| {
        let (mut first, mut second) = (a.create_label(), a.create_label());
        a.xor(eax, eax)?;
        a.mov(ecx, n)?;
        a.set_label(&mut first)?;
        a.add(rax, rcx)?;
        a.dec(ecx)?;
        a.jne(first)?;
        a.mov(ecx, m)?;
        a.set_label(&mut second)?;
        a.add(rax, rcx)?;
        a.dec(ecx)?;
        a.jne(second)?;
        a.ret()
    })
}

/// `b` lowered with a spin check at each loop head (the targets of its `jne`s).
fn lower_with_spins(b: &Built, every: bool) -> Func {
    let spins: HashMap<u32, bool> = b
        .instrs
        .iter()
        .filter(|i| i.mnemonic() == Mnemonic::Jne)
        .map(|i| (i.near_branch_target() as u32, every))
        .collect();
    assert_eq!(spins.len(), 2);
    assert!(spins.keys().all(|h| b.blocks.iter().any(|(pc, _)| pc == h)));
    let env = Env {
        direct: &|_| Target::Dispatch,
        hinted: &|_| None,
        siblings: &HashSet::new(),
        spins: &spins,
        barriers: &HashSet::new(),
        coverage: None,
    };
    lower_env(b, &env).unwrap_or_else(|r| panic!("{}: refused: {r:?}", b.name))
}

#[test]
fn spin_checks_run_where_rust_mode_has_them() {
    let l = lay();
    let sum = |n: u64| n * (n + 1) / 2;
    // (first loop, second loop, every time round, the calls of spin_wait): every time is one
    // call a time round; otherwise the function's loops share one count, and every 4096th
    // time round calls it (Rust mode's `spins & 0xfff == 0`).
    for (k, (n, m, every, calls)) in [
        (5u32, 3u32, true, 8u32),
        (5, 3, false, 0),
        (3000, 3000, false, 1),
        (4095, 1, false, 1),
        (4095, 0x1_0000 - 4096, false, 15),
        (10000, 2288, false, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let built = assemble(&[two_loops(n, m)], &l);
        let func = lower_with_spins(&built[0], every);
        assert_eq!(
            func.blocks
                .iter()
                .filter(|b| b.ops.first() == Some(&Op::Spin(every)))
                .count(),
            2
        );
        let (mut xl, _lib) = load(
            &[&built[0]],
            std::slice::from_ref(&func),
            &format!("edge-spin-{k}"),
            &[("tcir_spin", spin_stub as *const () as usize)],
        );
        let (state, mem) = inputs(&l).swap_remove(0);
        SPUN.set(0);
        let (out, _) = xl.run(built[0].start, &state, &mem);
        assert_eq!(out.gpr[0], sum(n as u64) + sum(m as u64), "{n} {m}");
        assert_eq!(SPUN.get(), calls, "{n} {m} {every}");
    }
    // Without a check in the map, none: the same function lowers to no call at all.
    let built = assemble(&[two_loops(5, 3)], &l);
    let plain = lower(&built[0]).unwrap();
    let (ll, _) = llvm_long::module(std::slice::from_ref(&plain), true);
    assert!(!ll.contains("tcir_spin"));
}

/// A loop barrier's safepoint is called each time round while a thread is asked to stop (the
/// harness's request word is 1), and never written where there is no barrier.
#[test]
fn a_barrier_calls_the_safepoint_each_time_round() {
    let l = lay();
    let built = assemble(&[two_loops(5, 3)], &l);
    let b = &built[0];
    let first = b.instrs.iter().find(|i| i.mnemonic() == Mnemonic::Jne);
    let head = first.unwrap().near_branch_target() as u32;
    let env = Env {
        direct: &|_| Target::Dispatch,
        hinted: &|_| None,
        siblings: &HashSet::new(),
        spins: &HashMap::new(),
        barriers: &HashSet::from([head]),
        coverage: None,
    };
    let func = lower_env(b, &env).unwrap();
    let (mut xl, _lib) = load(
        &[b],
        std::slice::from_ref(&func),
        "edge-barrier",
        &[("tcir_safepoint", spin_stub as *const () as usize)],
    );
    let (state, mem) = inputs(&l).swap_remove(0);
    SPUN.set(0);
    let (out, _) = xl.run(b.start, &state, &mem);
    assert_eq!((out.gpr[0], SPUN.get()), (15 + 6, 5));
    let (ll, _) = llvm_long::module(&[lower(b).unwrap()], true);
    assert!(!ll.contains("safepoint"));
}

// ---- cpuid.

/// cpuid is the runtime's (`Context::cpuid64`, which Rust mode calls): the same registers.
#[test]
fn cpuid_is_the_runtimes() {
    let l = lay();
    let cases: Vec<Case> = [0u32, 1, 7, 0x8000_0000, 0x8000_0001]
        .into_iter()
        .map(|leaf| {
            case(format!("cpuid {leaf:#x}"), move |a, _| {
                a.mov(eax, leaf)?;
                a.xor(ecx, ecx)?;
                a.cpuid()?;
                a.ret()
            })
        })
        .collect();
    let built = assemble(&cases, &l);
    let (mut xl, _lib) = translate(&built, "edge-cpuid", true, &|_| {});
    let (state, mem) = inputs(&l).swap_remove(0);
    for (b, leaf) in built.iter().zip([0u32, 1, 7, 0x8000_0000, 0x8000_0001]) {
        let (out, _) = xl.run(b.start, &state, &mem);
        let r = &mut xl.ctx.cpu64.regs;
        (r.rax, r.rcx) = (leaf as u64, 0);
        xl.ctx.cpuid64();
        let r = &xl.ctx.cpu64.regs;
        assert_eq!(
            [out.gpr[0], out.gpr[3], out.gpr[1], out.gpr[2]],
            [r.rax, r.rbx, r.rcx, r.rdx],
            "{}",
            b.name
        );
    }
    // Leaf 0 is "GenuineIntel", as the runtime says it.
    let (out, _) = xl.run(built[0].start, &state, &mem);
    assert_eq!(
        [out.gpr[3], out.gpr[2], out.gpr[1]],
        [0x756e_6547, 0x4965_6e69, 0x6c65_746e]
    );
}

// ---- The mutation sample.

/// Instructions computed in vectors of 256 bits with a constant in every lane: a build without
/// overflow checks made such constants zeros (issue 3126).
#[test]
fn constants_in_vectors_over_128_bits() {
    let cases = vec![
        case("rounded averages", |a, _| {
            a.pavgb(xmm0, xmm1)?;
            a.pavgw(xmm2, xmm3)?;
            a.ret()
        }),
        case("saturating packs", |a, _| {
            a.packsswb(xmm4, xmm5)?;
            a.packssdw(xmm6, xmm7)?;
            a.packuswb(xmm8, xmm9)?;
            a.ret()
        }),
    ];
    check(cases, "edge-wide-constants");
}

/// Cases the mutants below each change the result of.
fn sample() -> Vec<Case> {
    vec![
        case("integer arithmetic", |a, _| {
            a.add(rax, rcx)?;
            a.sub(rdx, r8)?;
            a.and(r9, r10)?;
            a.xor(r11, rbx)?;
            a.or(rsi, rdi)?;
            a.ret()
        }),
        case("flags of an add", |a, _| {
            a.add(r14, r15)?;
            a.ret()
        }),
        case("flags of a subtraction", |a, _| {
            a.sub(r14d, r15d)?;
            a.ret()
        }),
        case("a carry chain", |a, _| {
            a.add(rax, rcx)?;
            a.adc(rdx, r8)?;
            a.sbb(r9, r10)?;
            a.ret()
        }),
        case("shifts", |a, _| {
            a.shl(rax, 3)?;
            a.shr(rcx, 5)?;
            a.sar(rdx, 7)?;
            a.rol(r8, 9)?;
            a.ret()
        }),
        case("compare, set and move", |a, _| {
            a.cmp(r14, r15)?;
            a.setb(al)?;
            a.setl(cl)?;
            a.sete(dl)?;
            a.cmovg(r8, r9)?;
            a.cmovbe(r10, r11)?;
            a.ret()
        }),
        case("extensions", |a, _| {
            a.movsx(rax, cl)?;
            a.movsxd(rdx, r8d)?;
            a.movzx(r9d, r10w)?;
            a.cdqe()?;
            a.ret()
        }),
        case("stores and loads", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(qword_ptr(rsi + 0x10), rax)?;
            a.add(dword_ptr(rsi + 0x18), ecx)?;
            a.mov(rdx, qword_ptr(rsi + 0x20))?;
            a.mov(byte_ptr(rsi + 0x29), bl)?;
            a.ret()
        }),
        case("a branch", |a, _| {
            let mut l = a.create_label();
            a.cmp(r14, r15)?;
            a.jb(l)?;
            a.mov(eax, 1)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.mov(eax, 2)?;
            a.ret()
        }),
        case("packed integers", |a, _| {
            a.paddb(xmm0, xmm1)?;
            a.psubw(xmm2, xmm3)?;
            a.pcmpeqd(xmm4, xmm5)?;
            a.pand(xmm6, xmm7)?;
            a.pxor(xmm8, xmm9)?;
            a.pavgb(xmm10, xmm11)?;
            a.ret()
        }),
        case("packed integers on mm registers", |a, _| {
            a.paddusb(mm0, mm1)?;
            a.punpcklbw(mm2, mm3)?;
            a.ret()
        }),
        case("x87 arithmetic", |a, l| {
            a.fild(word_ptr(l.data + 0x100))?;
            a.fild(word_ptr(l.data + 0x108))?;
            a.fmul_2(st0, st1)?;
            a.fsubrp(st1, st0)?;
            a.fstp(qword_ptr(l.data + 0x110))?;
            a.ret()
        }),
        // xmm0 with xmm7 and xmm3 with xmm4 are two different NaNs in some inputs.
        case("floats", |a, _| {
            a.addss(xmm0, xmm7)?;
            a.mulsd(xmm3, xmm4)?;
            a.minps(xmm5, xmm6)?;
            a.sqrtsd(xmm8, xmm9)?;
            a.ucomiss(xmm10, xmm11)?;
            a.cvttss2si(eax, xmm12)?;
            a.ret()
        }),
    ]
}

/// Deliberately wrong lowerings: each changes ops of one kind.
fn mutants() -> Vec<(&'static str, fn(&mut Op) -> bool)> {
    let mut list: Vec<(&'static str, fn(&mut Op) -> bool)> = Vec::new();
    let mut m = |name, f: fn(&mut Op) -> bool| list.push((name, f));
    fn bin(op: &mut Op, from: Bin, to: Bin) -> bool {
        match op {
            Op::Bin(b, ..) if *b == from => {
                *b = to;
                true
            }
            _ => false,
        }
    }
    fn drop_flag(op: &mut Op, f: Flag) -> bool {
        match op {
            Op::SetFlag(g, _) if *g == f => {
                *op = Op::Const(ir_long::Ty::I1, 0);
                true
            }
            _ => false,
        }
    }
    m("add as sub", |op| bin(op, Bin::Add, Bin::Sub));
    m("sub as add", |op| bin(op, Bin::Sub, Bin::Add));
    m("and as or", |op| bin(op, Bin::And, Bin::Or));
    m("xor as or", |op| bin(op, Bin::Xor, Bin::Or));
    m("shl as lshr", |op| bin(op, Bin::Shl, Bin::Lshr));
    // (sar shifts its operand sign-extended to 128 bits, where an arithmetic and a logical
    // shift give the same low half: the sign extension is the mutant for it.)
    m("x87 multiply as add", |op| bin(op, Bin::FMul, Bin::FAdd));
    m("a saturating sum as a plain one", |op| {
        bin(op, Bin::AddSatU, Bin::Add)
    });
    m("a plain difference as a saturating one", |op| {
        bin(op, Bin::Sub, Bin::SubSatS)
    });
    m("SSE multiply as add", |op| match op {
        Op::Sse(o @ SseOp::Mul, ..) => {
            *o = SseOp::Add;
            true
        }
        _ => false,
    });
    m("min as max", |op| match op {
        Op::Cmp(c @ Cc::FOlt, ..) => {
            *c = Cc::FOgt;
            true
        }
        _ => false,
    });
    m("equal as greater", |op| match op {
        Op::Cmp(c @ Cc::Eq, ..) => {
            *c = Cc::Sgt;
            true
        }
        _ => false,
    });
    m("a truncating conversion as a rounding one", |op| match op {
        Op::ToInt(r @ false, ..) => {
            *r = true;
            true
        }
        _ => false,
    });
    m("lanes picked one off", |op| match op {
        Op::Shuffle(_, _, l) => {
            l.rotate_left(1);
            true
        }
        _ => false,
    });
    m("st(0) and st(1) confused", |op| match op {
        Op::St(n) => {
            *n ^= 1;
            true
        }
        _ => false,
    });
    m("mm1 read as mm2", |op| match op {
        Op::Mm(n @ 1) => {
            *n = 2;
            true
        }
        _ => false,
    });
    m("equal as not equal", |op| match op {
        Op::Cmp(c @ Cc::Eq, ..) => {
            *c = Cc::Ne;
            true
        }
        _ => false,
    });
    m("sign extension as zero extension", |op| match op {
        Op::Cast(c @ Cast::Sext, ..) => {
            *c = Cast::Zext;
            true
        }
        _ => false,
    });
    m("a vector constant as zeros", |op| match op {
        Op::Const(ir_long::Ty::V(..), v) if *v != 0 => {
            *v = 0;
            true
        }
        _ => false,
    });
    m("a store dropped", |op| match op {
        Op::Store(..) => {
            *op = Op::Const(ir_long::Ty::I1, 0);
            true
        }
        _ => false,
    });
    m("the overflow flag not set", |op| drop_flag(op, Flag::OF));
    m("the carry flag not set", |op| drop_flag(op, Flag::CF));
    m("the zero flag not set", |op| drop_flag(op, Flag::ZF));
    m("the sign flag not set", |op| drop_flag(op, Flag::SF));
    m("the parity flag not set", |op| drop_flag(op, Flag::PF));
    m("parity always even", |op| match op {
        Op::Parity(v) => {
            *op = Op::Cmp(Cc::Eq, *v, *v);
            true
        }
        _ => false,
    });
    m("a select's arms exchanged", |op| match op {
        Op::Select(_, a, b) => {
            std::mem::swap(a, b);
            true
        }
        _ => false,
    });
    m("rcx read as rdx", |op| match op {
        Op::Reg(n @ 1) => {
            *n = 2;
            true
        }
        _ => false,
    });
    m("rdx written as rbx", |op| match op {
        Op::SetReg(n @ 2, _) => {
            *n = 3;
            true
        }
        _ => false,
    });
    m("xmm1 read as xmm2", |op| match op {
        Op::Xmm(n @ 1) => {
            *n = 2;
            true
        }
        _ => false,
    });
    m("a NaN's operands exchanged", |op| match op {
        Op::Sse(SseOp::Add | SseOp::Mul, a, b) if a != b => {
            std::mem::swap(a, b);
            true
        }
        _ => false,
    });
    list
}

/// The sample agrees with the processor, and no mutant does: a wrong lowering of any of
/// these kinds fails the hardware tests.
#[test]
fn wrong_lowerings_are_seen() {
    check(sample(), "edge-sample");
    let mut unseen = Vec::new();
    for (k, (name, change)) in mutants().into_iter().enumerate() {
        let hits = Cell::new(0);
        let d = differences(&sample(), &format!("edge-mutant{k}"), &[true], &|f| {
            for b in &mut f.blocks {
                for op in &mut b.ops {
                    if change(op) {
                        hits.set(hits.get() + 1);
                    }
                }
            }
        });
        if hits.get() == 0 {
            unseen.push(format!("{name}: the sample has no such op"));
        } else if d.is_empty() {
            unseen.push(format!("{name}: {} ops changed, no difference", hits.get()));
        }
    }
    // A branch's arms exchanged.
    let hits = Cell::new(0);
    let d = differences(&sample(), "edge-mutant-br", &[true], &|f| {
        for b in &mut f.blocks {
            if let Term::Br(_, t, e) = &mut b.term {
                std::mem::swap(t, e);
                hits.set(hits.get() + 1);
            }
        }
    });
    if hits.get() == 0 || d.is_empty() {
        unseen.push(format!("a branch's arms exchanged: {} changed", hits.get()));
    }
    assert!(unseen.is_empty(), "{}", unseen.join("\n"));
}

/// The inputs the cases run from have what the checks above rely on.
#[test]
fn the_inputs_cover_the_edges() {
    let ins: Vec<(State, Mem)> = inputs(&lay());
    let nan32 = |x: u128, lane: u32| {
        let v = (x >> (32 * lane)) as u32;
        v & 0x7f80_0000 == 0x7f80_0000 && v & 0x007f_ffff != 0
    };
    let nan64 = |x: u128, lane: u32| {
        let v = (x >> (64 * lane)) as u64;
        v & 0x7ff0_0000_0000_0000 == 0x7ff0_0000_0000_0000 && v & 0x000f_ffff_ffff_ffff != 0
    };
    // Two different NaNs meet in xmm0/xmm7 (single) and xmm3/xmm4 (double) in some input.
    assert!(ins.iter().any(|(s, _)| nan32(s.xmm[0], 0)
        && nan32(s.xmm[7], 0)
        && s.xmm[0] as u32 != s.xmm[7] as u32));
    assert!(ins.iter().any(|(s, _)| nan64(s.xmm[3], 0)
        && nan64(s.xmm[4], 0)
        && s.xmm[3] as u64 != s.xmm[4] as u64));
    // The flag-setting compare's operands: equal, below, above, and overflowing.
    let pair = |f: fn(u64, u64) -> bool| ins.iter().any(|(s, _)| f(s.gpr[14], s.gpr[15]));
    assert!(pair(|a, b| a == b));
    assert!(pair(|a, b| a < b));
    assert!(pair(|a, b| a > b && (a as i64) < (b as i64)));
    assert!(pair(|a, b| (a as i64).checked_sub(b as i64).is_none()));
    // Every input starts at the stack's top with the flags clear.
    assert!(
        ins.iter()
            .all(|(s, _)| s.gpr[4] == lay().top && s.flags == 0)
    );
}

/// H475 (d): two separate 64-bit functions bouncing via indirect `jmp r10` / `jmp r11` (which
/// exit via `EXIT_JUMP` -> `tcir::finish` rather than an intra-function switch):
/// 1. 90 hops (> 64, old cap) complete in a single `dispatch()` with 0 `host_stack_floor`
///    refusals and `!ctx.unwinding`.
/// 2. 4000 hops under a tight 32 KiB `host_stack_floor` unwind periodically without overflowing
///    the host stack and still compute the exact result.
#[test]
fn h475_two_function_64bit_indirect_jump_chain_bounded_by_host_stack_floor() {
    let _serial = crate::tests_exec::serial();
    let l = lay();
    let cases = vec![
        case("h475_long_a", |a, _| {
            let mut done = a.create_label();
            a.test(ecx, ecx)?;
            a.jz(done)?;
            a.dec(ecx)?;
            a.inc(eax)?;
            a.jmp(r10)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
        case("h475_long_b", |a, _| {
            a.inc(eax)?;
            a.jmp(r11)
        }),
    ];
    let built = assemble(&cases, &l);
    let f_a = lower(&built[0]).unwrap();
    let f_b = lower(&built[1]).unwrap();
    let (ll, _) = llvm_long::module(&[f_a.clone(), f_b.clone()], true);
    // Neither function owns the other's blocks, so both `jmp r10` and `jmp r11` must exit with
    // `EXIT_JUMP` rather than lowering to an intra-function switch.
    assert!(
        ll.contains(&format!(
            ", {}",
            (runtime::exit_kind::EXIT_JUMP as u64) << 32
        )),
        "H475(d): expected EXIT_JUMP in 2-function 64-bit module:\n{ll}"
    );
    let (mut xl, _lib) = load(&[&built[0], &built[1]], &[f_a, f_b], "h475-long-chain", &[]);

    // 1. 45 round-trips = 90 indirect jumps (> 64) must complete in ONE dispatch with 0 refusals.
    xl.ctx.memory.write::<u64>(l.top as u32, l.done);
    xl.ctx.cpu64.regs.rax = 0;
    xl.ctx.cpu64.regs.rcx = 45;
    xl.ctx.cpu64.regs.rsp = l.top;
    xl.ctx.cpu64.regs.r10 = built[1].start as u64;
    xl.ctx.cpu64.regs.r11 = built[0].start as u64;
    xl.ctx.unwinding = false;
    xl.ctx.depth = 0;
    xl.ctx.host_stack_floor = 0;
    let refusals_before = runtime::host_stack_floor_refusals();
    let ret = xl.ctx.dispatch(built[0].start);
    assert_eq!(
        ret, l.done as u32,
        "H475(d): 90 indirect jumps across two 64-bit functions must complete in one dispatch"
    );
    assert!(!xl.ctx.unwinding, "H475(d): must not unwind on 90 hops");
    assert_eq!(xl.ctx.cpu64.regs.rax, 90);
    assert_eq!(xl.ctx.cpu64.regs.rcx, 0);
    assert_eq!(
        runtime::host_stack_floor_refusals(),
        refusals_before,
        "H475(d): 90 indirect jumps across two 64-bit functions must produce 0 floor refusals"
    );

    // 2. 2000 round-trips = 4000 hops under a tight 32 KiB floor must refuse/unwind periodically
    //    and finish cleanly.
    xl.ctx.memory.write::<u64>(l.top as u32, l.done);
    xl.ctx.cpu64.regs.rax = 0;
    xl.ctx.cpu64.regs.rcx = 2000;
    xl.ctx.cpu64.regs.rsp = l.top;
    xl.ctx.cpu64.regs.r10 = built[1].start as u64;
    xl.ctx.cpu64.regs.r11 = built[0].start as u64;
    xl.ctx.unwinding = false;
    xl.ctx.depth = 0;
    xl.ctx.host_stack_floor = runtime::host_sp().saturating_sub(32 * 1024) as u64;
    let refusals_before_tight = runtime::host_stack_floor_refusals();
    let mut pc = built[0].start;
    let mut dispatches = 0u32;
    while pc != l.done as u32 {
        pc = xl.ctx.dispatch(pc);
        xl.ctx.unwinding = false;
        dispatches += 1;
        assert!(
            dispatches < 500,
            "H475(d): too many dispatches ({dispatches})"
        );
    }
    assert!(
        dispatches >= 2,
        "H475(d): 4000 hops under 32 KiB floor must unwind periodically (got {dispatches})"
    );
    assert!(
        runtime::host_stack_floor_refusals() > refusals_before_tight,
        "H475(d): tight 32 KiB floor must record refusals"
    );
    assert_eq!(xl.ctx.cpu64.regs.rax, 4000);
    assert_eq!(xl.ctx.cpu64.regs.rcx, 0);
}
