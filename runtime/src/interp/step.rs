//! tc IR's step (deusex-web issue 2958): one instruction run by the interpreter for compiled
//! code. A compiled function ends the block before an instruction tc IR doesn't lower, writes
//! its state back as at any exit and calls `tcir_trap` (tcir.rs), which comes here; the result
//! says where the compiled code goes on. The program's own traps arrive the same way, as they
//! did before steps (jit front.rs `is_trap`).
//!
//! Only the forms `can_step` lists are run (steppable.rs: each is checked against the
//! processor); any other is refused with the interpreter's `interp-unimplemented` report and
//! panic, so a form nobody has checked never runs unnoticed.
//!
//! **Going on.** After the instruction the compiled code goes on as from any of its exits
//! (`TrapGo::Jump`: the function's `finish` dispatches the address, and a compiled function
//! entered anywhere but at its own entry keeps the Context's flags: tcir.rs `enter`). The one
//! thing that entry doesn't keep is DF, which it clears. A compiled exit rarely meets that,
//! but every step is such an entry, so with DF set the interpreter carries on from the
//! address under its own hand-over rule (`body`: back to compiled code at the first block
//! head with DF clear and the flags dead), and where its run returns to is where the compiled
//! function returned to (`TrapGo::Ret`), as a translation gap's run is.

use iced_x86::{Instruction, Mnemonic, OpKind};

use super::isa::{self, Flow};
use crate::Context;
use crate::tcir::TrapGo;

/// What the instruction at `pc` did.
pub(super) enum Did {
    /// It ran, and the code goes on at this address.
    On(u32),
    /// The compiled function leaves, as `TrapGo` says.
    Left(TrapGo),
}

/// `tcir_trap`'s work: the step at `pc`, and where the compiled code goes on (the module
/// comment).
pub(crate) fn step_at(ctx: &mut Context, pc: u32) -> TrapGo {
    let go = if crate::dos::installed() {
        dos_trap(ctx, pc)
    } else {
        step_win(ctx, pc)
    };
    ctx.cpu.fpu.to_plain();
    go
}

/// `step_at` in a Windows program. Each step counts as a back edge so a spin loop containing
/// an interpreter-stepped instruction (e.g. `lock bts dword [esi], 0; jb`) hands the turn over
/// and reaches safepoints without adding anything to compiled loops (P22).
pub(super) fn step_win(ctx: &mut Context, pc: u32) -> TrapGo {
    super::back_edge();
    match step_one(ctx, pc) {
        Did::On(t) => go_on(ctx, t),
        Did::Left(go) => go,
    }
}

/// A trap in a flat DOS program, as before steps: int n is left for a translation gap to run;
/// int3, int1, ud2 and hlt get the interpreter's report and panic; any other instruction is
/// run, whatever its form (the DOS front end's trap list is its own), and counted as a helper's
/// (ircount).
pub(super) fn dos_trap(ctx: &mut Context, pc: u32) -> TrapGo {
    let (i, _) = super::decode_at(ctx, pc);
    if i.is_invalid() {
        isa::unimplemented(ctx, &i, "");
    }
    let next = i.next_ip32();
    match i.mnemonic() {
        Mnemonic::Int => TrapGo::Gap,
        Mnemonic::Int3 | Mnemonic::Int1 | Mnemonic::Ud0 | Mnemonic::Ud2 | Mnemonic::Hlt => {
            isa::unimplemented(ctx, &i, "")
        }
        _ => match {
            crate::ircount::add(crate::ircount::HELPER, 1);
            isa::step(ctx, &i)
        } {
            Flow::Next => {
                pop_of_fincstp(ctx, &i);
                TrapGo::Jump(next)
            }
            Flow::Jump(t) => TrapGo::Jump(t),
            Flow::Fault(t) => TrapGo::Unwind(t),
            Flow::Call(t) => {
                ctx.push32(next);
                ctx.cpu.fpu.to_plain();
                let r = ctx.dispatch(t);
                if super::came_back(ctx, r, next) {
                    TrapGo::Jump(next)
                } else {
                    TrapGo::Unwind(r)
                }
            }
            Flow::Call16(t) => {
                ctx.push16_flat(next as u16);
                ctx.cpu.fpu.to_plain();
                let r = ctx.dispatch(t);
                if super::came_back(ctx, r, next) {
                    TrapGo::Jump(next)
                } else {
                    TrapGo::Unwind(r)
                }
            }
            Flow::Ret(t) => TrapGo::Ret(t),
        },
    }
}

/// Compiled code has no tags: it counts a `fincstp` as the pop it is in every program that uses it
/// (`ffree st(0); fincstp`, or one alone). The interpreter's leaves the register it goes past full,
/// and handing the stack back (`to_plain`) would keep its value, one more than the code counts.
fn pop_of_fincstp(ctx: &mut Context, i: &Instruction) {
    if i.mnemonic() == Mnemonic::Fincstp {
        ctx.cpu.fpu.free(7); // st(0) before the step: TOP - 1
    }
}

/// The instruction at `pc` in a Windows program, decoded through the interpreter's block cache
/// (per thread, keyed by `pc`, checked against the bytes in memory at each use).
pub(super) fn step_one(ctx: &mut Context, pc: u32) -> Did {
    use Mnemonic::*;
    // P16: If the instruction at `pc` was overwritten in guest memory since the image loaded
    // (e.g. an `int3` or stepped instruction patched to `nop` or `and eax, 1`), hand off to
    // the interpreter instead of refusing an unlisted form or tripping the original trap.
    if super::origin::step_bytes_changed(ctx, pc) {
        return Did::Left(TrapGo::Gap);
    }
    let blk = super::block(ctx, pc);
    let Some(d) = blk.ins.first() else {
        return Did::Left(TrapGo::Gap);
    };
    let i = &d.instr;
    let next = i.next_ip32();
    // #UD: to the program's handler, the state as the instruction was reached in.
    if let Some(why) = isa::raises_ud(i) {
        return Did::Left(TrapGo::Unwind(isa::illegal(ctx, i, why)));
    }
    match i.mnemonic() {
        // The program's other traps, which nothing delivers yet (issues 2684, 2822): the
        // interpreter's report and panic, as before steps.
        Int | Int3 | Int1 | Hlt => isa::unimplemented(ctx, i, ""),
        // The front end's other trap forms (jit front.rs `is_trap`) and a retf to another code
        // segment: the interpreter's own step, as before steps (its report and panic where it
        // has no arm), counted as a helper's instruction.
        Insb | Insw | Insd | Outsb | Outsw | Outsd | Bound | Into | Retf => {
            crate::ircount::add(crate::ircount::HELPER, 1);
            return match isa::step(ctx, i) {
                Flow::Next => Did::On(next),
                Flow::Jump(t) | Flow::Call(t) | Flow::Call16(t) => Did::On(t),
                Flow::Fault(t) => Did::Left(TrapGo::Unwind(t)),
                Flow::Ret(t) => Did::Left(TrapGo::Ret(t)),
            };
        }
        _ => {}
    }
    // Where the processor shown has no SSE, an invalid opcode.
    if super::steppable::is_sse(i) && !crate::exe::has_sse() {
        let why = "SSE in a program translated without tc --sse, whose cpuid shows none";
        return Did::Left(TrapGo::Unwind(isa::illegal(ctx, i, why)));
    }
    if !super::can_step(i) {
        isa::unimplemented(
            ctx,
            i,
            "tc IR may not step this form (interp/steppable.rs has no row for it)",
        );
    }
    let dec = isa::Dec {
        instr: i,
        pre: &d.pre,
    };
    // With guest threads in parallel a locked instruction (and xchg with memory) must take the
    // atomic path. `step` tries it and runs the instruction unlocked where that path declines;
    // here a decline is refused instead, since it would lose another thread's update silently.
    let locked = (i.has_lock_prefix() || i.mnemonic() == Xchg)
        && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory)
        && crate::interrupt::atomic_locked();
    let flow = if locked {
        crate::ircount::step(Some(pc));
        if !isa::locked_step(ctx, &dec) {
            isa::unimplemented(ctx, i, "the atomic path doesn't take this locked form");
        }
        Flow::Next
    } else {
        isa::step_hinted(ctx, &dec, &d.class)
    };
    match flow {
        Flow::Next => {
            pop_of_fincstp(ctx, i);
            Did::On(next)
        }
        Flow::Fault(t) => Did::Left(TrapGo::Unwind(t)),
        // A divide error whose handler resumes elsewhere (isa `divide`, `bcd`): out to it, as
        // compiled code's own divide error leaves (tcir.rs tcir_divide_error).
        Flow::Jump(t) if is_divide(i) => Did::Left(TrapGo::Unwind(t)),
        Flow::Jump(t) => Did::On(t),
        // As the interpreter's own calls: the return address pushed, the callee dispatched. One
        // that doesn't come back (an exception unwinding, a longjmp, an entry refused at the
        // depth bound) takes the compiled function out with it.
        Flow::Call(t) => {
            ctx.push32(next);
            ctx.cpu.fpu.to_plain();
            let r = ctx.dispatch(t);
            if super::came_back(ctx, r, next) {
                Did::On(next)
            } else {
                Did::Left(TrapGo::Unwind(r))
            }
        }
        Flow::Call16(t) => {
            ctx.push16_flat(next as u16);
            ctx.cpu.fpu.to_plain();
            let r = ctx.dispatch(t);
            if super::came_back(ctx, r, next) {
                Did::On(next)
            } else {
                Did::Left(TrapGo::Unwind(r))
            }
        }
        Flow::Ret(t) => Did::Left(TrapGo::Ret(t)),
    }
}

/// The instructions whose `Flow::Jump` is a divide error's handler, not a jump of their own.
fn is_divide(i: &Instruction) -> bool {
    matches!(i.mnemonic(), Mnemonic::Div | Mnemonic::Idiv | Mnemonic::Aam)
}

/// Where compiled code goes on at `t` after a step (the module comment). An address the
/// interpreter can't run (a builtin's) is dispatched as it is.
fn go_on(ctx: &mut Context, t: u32) -> TrapGo {
    if super::df_set(ctx) && super::accepts(ctx, t) {
        return TrapGo::Ret(super::body(ctx, t));
    }
    TrapGo::Jump(t)
}
