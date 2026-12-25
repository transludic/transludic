//! The JIT compiles a region's x87 ops that round by the control word (arithmetic, fsqrt, fst
//! m32) for the control word its head was entered with (ir::X87Mode; deusex-web issue 2620),
//! and checks it wherever it may change, so the next op rounds by the new one, on both engines,
//! as the host's x87 does under it (tests_x87pc hw_arith):
//! - fldcw inside the region (front.rs mode_guard before the next such op: the region leaves
//!   there, front::EXIT_MODE, and the interpreter carries on);
//! - a callee: a call to an import thunk whose builtin (_controlfp's kind) changes the control
//!   word, run in place (`Op::Ext`: its continuation goes back into the region only under the
//!   region's mode);
//! - an instruction the interpreter runs in place (`Op::Fallback`: fldenv);
//! - a fault handler that changes the context's control word and resumes after the faulting
//!   instruction (idiv by zero, which the fallback runs), and a region entered under a control
//!   word not of its mode (wasm.rs mode_entry: it leaves at its entry).
//!
//! Each runs with one multiply on each side of the change, and with two, from each kind of
//! control word to each other. A region that left for its mode is dropped and its head
//! compiled again (tests_x87mode).
#![cfg(target_arch = "x86_64")]

use iced_x86::code_asm::*;
use runtime::interp_api::{BlockExit, Flow, add_code_range, resume, set_enabled};
use runtime::{CPU, Cont, ContFn, Context, Flags, Memory};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU16, AtomicUsize};

use crate::ir::X87Mode;
use crate::tests_exec::{CODE, DATA, DONE, STACK, canon_engine, serial};
use crate::tests_x87pc::{AOp, hw_arith};
use crate::{EXT_RUNS, Ent, Jit, front};

/// The operands multiplied: -0.1 * 0.2 rounds differently under each control word below.
const X: u64 = 0xbfb9_9999_9999_999a;
const Y: u64 = 0x3fc9_9999_9999_999a;
/// 53 bits, nearest (plain); 24 bits, nearest; 53 bits, toward zero.
const PLAIN: u16 = 0x027f;
const PC24: u16 = 0x007f;
const CHOP: u16 = 0x0e7f;
/// The control words a run starts under and changes to: plain to each other (a stale "plain"
/// would round as nearest/53 bits), and back.
const CHANGES: [(u16, u16); 4] = [(PLAIN, PC24), (PLAIN, CHOP), (PC24, PLAIN), (CHOP, PC24)];

const THUNK: u32 = CODE + 0x80;
const IAT: u32 = DATA + 0x100;
const BSET: u32 = 0x7000_0100;
/// The control word builtin `bset` sets.
static NEW_CW: AtomicU16 = AtomicU16::new(0);

fn bset(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    ctx.cpu.fpu.set_control(NEW_CW.load(Relaxed));
    Cont(Context::return_from_x86, 0)
}
static BLOCKS: &[(u32, ContFn)] = &[(BSET, bset)];

pub(crate) type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;

/// The multiplies `mul` does, 1 or 2.
static MULS: AtomicUsize = AtomicUsize::new(1);

/// fld [esi]; fmul [esi + 8] (MULS times); fstp [esi + `to`].
pub(crate) fn mul(a: &mut CodeAssembler, to: i32) -> Result<(), IcedError> {
    a.fld(qword_ptr(esi))?;
    for _ in 0..MULS.load(Relaxed) {
        a.fmul(qword_ptr(esi + 8))?;
    }
    a.fstp(qword_ptr(esi + to))
}

/// The host's product of `mul` under `cw`.
fn product(cw: u16) -> u64 {
    (0..MULS.load(Relaxed)).fold(X, |p, _| hw_arith(cw, AOp::Mul, p, Y))
}

/// Each count of multiplies in turn (MULS).
fn each_muls(mut f: impl FnMut()) {
    for muls in [1, 2] {
        MULS.store(muls, Relaxed);
        f();
    }
    MULS.store(1, Relaxed);
}

/// A context with `body` at CODE and `jmp [IAT]` at THUNK.
fn setup(body: Body) -> Context {
    set_enabled(true);
    add_code_range(CODE, CODE + 0x100, true);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::made(BLOCKS),
        runtime::CodeMap::EMPTY,
    );
    for (at, f) in [
        (CODE, body),
        (THUNK, |a: &mut CodeAssembler| a.jmp(dword_ptr(IAT))),
    ] {
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap();
        for (o, b) in a.assemble(at as u64).unwrap().iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *b);
        }
    }
    ctx
}

/// The fallbacks in the region formed at `at`.
fn fallbacks(ctx: &Context, at: u32) -> u32 {
    let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
    let plain = |a: u32| (CODE..CODE + 0x100).contains(&a);
    let fm = front::form(at, &read, &plain).expect("region");
    front::lower(&fm).1.fallbacks as u32
}

/// The region at `head`, compiled on the canonical engine if `canon`, for control word `cw`
/// (as if entered under it: Jit::pend_cw), or for any (ir::X87Mode::Generic) if None.
pub(crate) fn compile_for(ctx: &Context, canon: bool, head: u32, cw: Option<u16>) -> (Jit, usize) {
    let mut j = if canon {
        Jit::new_in(ctx, canon_engine())
    } else {
        Jit::new(ctx)
    }
    .expect("a state slot");
    j.sync = true;
    j.pending = vec![head];
    match cw {
        Some(cw) => {
            j.pend_cw.insert(head, cw);
        }
        None => {
            j.flips.insert(head, crate::FLIPS);
        }
    }
    while !j.pending.is_empty() {
        j.compile_batch(ctx);
        j.collect(true);
    }
    match j.map.get(&head) {
        Some(&Ent::Done(i)) => (j, i),
        _ => panic!("{head:#x} not compiled"),
    }
}

/// The x87 mode the region at `head` is compiled in for `cw` (ir::X87Mode::of).
pub(crate) fn mode_at(ctx: &Context, head: u32, cw: u16) -> X87Mode {
    let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
    let plain = |a: u32| (head..head + 0x100).contains(&a);
    let fm = front::form(head, &read, &plain).expect("region");
    let x = front::X87Cfg {
        cw: Some(cw),
        unnoted: 0,
    };
    front::lower_cfg(&fm, x).0.x87
}

/// A copy of exit `x` (BlockExit isn't Clone).
pub(crate) fn copy_exit(x: &BlockExit) -> BlockExit {
    BlockExit {
        at: x.at,
        next: x.next,
        flow: match x.flow {
            Flow::Next => Flow::Next,
            Flow::Jump(t) => Flow::Jump(t),
            Flow::Fault(t) => Flow::Fault(t),
            Flow::Call(t) => Flow::Call(t),
            Flow::Call16(t) => Flow::Call16(t),
            Flow::Ret(t) => Flow::Ret(t),
        },
        instrs: x.instrs,
    }
}

/// Region `i` on ctx, then the interpreter from its exit to the guest function's return (to
/// DONE), as `hook` and the interpreter's body carry on from an exit: the region's exit.
pub(crate) fn exec_to_done(ctx: &mut Context, j: &mut Jit, i: usize) -> BlockExit {
    let (x, frame) = j.exec(ctx, i);
    let frames = if frame == 0 {
        Vec::new()
    } else {
        j.regions
            .get(i)
            .and_then(Option::as_ref)
            .and_then(|r| r.frames.get(frame as usize).cloned())
            .map_or_else(Vec::new, |f| f.to_vec())
    };
    for k in std::mem::take(&mut j.doomed) {
        j.retire(k);
    }
    let y = if frames.is_empty() {
        copy_exit(&x)
    } else {
        crate::finish(ctx, copy_exit(&x), &frames)
    };
    let to = match y.flow {
        Flow::Ret(t) => t,
        _ => resume(ctx, y),
    };
    assert_eq!(to, DONE, "returned");
    x
}

/// Run region `i` under control word `cw` with the operands at DATA and the results at DATA +
/// 16 and DATA + 32 cleared; `divisor` is idiv's (ebp; edx:eax = 1). The region's exit.
fn run(ctx: &mut Context, j: &mut Jit, i: usize, cw: u16, divisor: u32) -> BlockExit {
    let r = &mut ctx.cpu.regs;
    (r.esi, r.esp, r.eax, r.edx, r.ebp) = (DATA, STACK, 1, 0, divisor);
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.cpu.fpu = Default::default();
    ctx.cpu.fpu.set_control(cw);
    ctx.memory.write::<u64>(DATA + 16, 0);
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.memory.write::<u64>(DATA, X);
    ctx.memory.write::<u64>(DATA + 8, Y);
    ctx.memory.write::<u64>(DATA + 32, 0);
    ctx.memory.write::<u32>(IAT, BSET);
    exec_to_done(ctx, j, i)
}

/// Whether a region compiled for `cw0` leaves for its mode once the control word is `cw1`.
fn leaves(ctx: &Context, cw0: u16, cw1: u16) -> bool {
    let m = mode_at(ctx, CODE, cw0);
    assert_eq!(m, X87Mode::of(cw0, true), "{cw0:#06x}: the region's mode");
    !m.fits(cw1)
}

/// The products stored at DATA + 16 and DATA + 32 against the host's under `cw0` and `cw1`.
fn check(ctx: &Context, what: &str, cw0: u16, cw1: u16, bad: &mut Vec<String>) {
    let want = (product(cw0), product(cw1));
    assert_ne!(want.0, want.1, "{cw0:#06x} and {cw1:#06x} round alike");
    let got = (
        ctx.memory.read::<u64>(DATA + 16),
        ctx.memory.read::<u64>(DATA + 32),
    );
    if got != want {
        bad.push(format!(
            "{what} {cw0:#06x} -> {cw1:#06x}: got {:#018x} {:#018x}, hw {:#018x} {:#018x}",
            got.0, got.1, want.0, want.1
        ));
    }
}

/// `body` (a change of the control word between two multiplies: to the one at DATA + 24, in
/// the environment at DATA + 0x40 (status word 0, so top 0; tag word all empty), or NEW_CW's)
/// run in one region on each engine from each of CHANGES; the region falls back if `fallback`.
pub(crate) fn changed_inside(name: &str, body: Body, fallback: bool) {
    let _serial = serial();
    each_muls(|| changed_inside_once(name, body, fallback));
}

fn changed_inside_once(name: &str, body: Body, fallback: bool) {
    // The notices given (runtime::note_control), as an earlier test or run may have: a fldcw
    // then leaves for the mode, not for a notice (front::EXIT_NOTE), whatever ran before.
    for (_, cw) in CHANGES {
        runtime::note_control(cw);
    }
    let mut ctx = setup(body);
    assert_eq!(fallbacks(&ctx, CODE) > 0, fallback, "{name}: fallbacks");
    let mut bad = Vec::new();
    for canon in [false, true] {
        for (cw0, cw1) in CHANGES {
            // Compiled for the control word it is entered with, then for any.
            for generic in [false, true] {
                let (mut j, i) = compile_for(&ctx, canon, CODE, (!generic).then_some(cw0));
                ctx.memory.write::<u16>(DATA + 24, cw1);
                ctx.memory
                    .write::<[u32; 7]>(DATA + 0x40, [cw1 as u32, 0, 0xffff, 0, 0, 0, 0]);
                NEW_CW.store(cw1, Relaxed);
                let runs = EXT_RUNS.load(Relaxed);
                let x = run(&mut ctx, &mut j, i, cw0, 1);
                if name == "callee" {
                    assert_eq!(EXT_RUNS.load(Relaxed), runs + 1, "the builtin ran in place");
                }
                assert_eq!(ctx.cpu.fpu.control, cw1, "{name}");
                let what = format!("{name} canon {canon} generic {generic}");
                check(&ctx, &what, cw0, cw1, &mut bad);
                // The region left for its mode (dropped: `Jit::cw_exit`) exactly when the new
                // control word isn't of it; a callee's change leaves by the continuation.
                let left = !generic && leaves(&ctx, cw0, cw1);
                let mode_exit = left && name != "callee";
                assert!(x.instrs > 0, "{what}: ran nothing");
                assert_eq!(
                    j.flips.get(&CODE).copied().unwrap_or(0),
                    if generic {
                        crate::FLIPS
                    } else {
                        mode_exit as u8
                    },
                    "{what} {cw0:#06x} -> {cw1:#06x}: mode exits"
                );
                assert_eq!(
                    matches!(j.map.get(&CODE), Some(Ent::Done(_))),
                    !mode_exit,
                    "{what} {cw0:#06x} -> {cw1:#06x}: the region kept"
                );
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

#[test]
fn fldcw_is_seen_by_the_next_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    changed_inside(
        "fldcw",
        |a| {
            mul(a, 16)?;
            a.fldcw(word_ptr(esi + 24))?;
            mul(a, 32)?;
            a.ret()
        },
        false,
    );
}

#[test]
fn a_callee_control_word_change_is_seen_by_the_next_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    changed_inside(
        "callee",
        |a| {
            mul(a, 16)?;
            a.call(THUNK as u64)?;
            mul(a, 32)?;
            a.ret()
        },
        false,
    );
}

#[test]
fn a_fallback_control_word_change_is_seen_by_the_next_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    changed_inside(
        "fldenv",
        |a| {
            mul(a, 16)?;
            a.fldenv(ptr(esi + 0x40))?;
            mul(a, 32)?;
            a.ret()
        },
        true,
    );
}

/// While nonzero, `handler` takes a divide error: it loads this control word into the context
/// and resumes after the faulting instruction, as an SEH handler that changes the CONTEXT's
/// control word and continues past the idiv does (kernel32 seh_divide_error, runtime fault.rs);
/// while zero there is no handler (runtime default_divide_error), as for the other tests.
static HANDLER_CW: AtomicU16 = AtomicU16::new(0);

pub(crate) fn handler(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    match HANDLER_CW.load(Relaxed) {
        0 => runtime::default_divide_error(ctx, ip, next, zero),
        cw => {
            ctx.cpu.fpu.set_control(cw);
            Some(next)
        }
    }
}

/// HANDLER_CW = 0 when dropped, so a failure leaves no handler behind.
struct NoHandler;
impl Drop for NoHandler {
    fn drop(&mut self) {
        HANDLER_CW.store(0, Relaxed);
    }
}

#[test]
fn a_handler_resume_control_word_change_is_seen_by_the_next_op() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let _reset = NoHandler;
    // The process's one test hook (tests_tcexec div_hook), which runs `handler` outside
    // with_div_mode.
    crate::tests_tcexec::install_div_hook();
    each_muls(resumed);
}

fn resumed() {
    // idiv ebp by zero, run by the fallback: the handler resumes after it, inside the region.
    let mut ctx = setup(|a| {
        mul(a, 16)?;
        a.idiv(ebp)?;
        mul(a, 32)?;
        a.ret()
    });
    assert!(fallbacks(&ctx, CODE) > 0, "idiv falls back");
    let mut bad = Vec::new();
    for canon in [false, true] {
        for (cw0, cw1) in CHANGES {
            let left = leaves(&ctx, cw0, cw1);
            let (mut j, i) = compile_for(&ctx, canon, CODE, Some(cw0));
            HANDLER_CW.store(cw1, Relaxed);
            run(&mut ctx, &mut j, i, cw0, 0);
            assert_eq!(ctx.cpu.fpu.control, cw1, "the handler ran");
            check(&ctx, &format!("resume canon {canon}"), cw0, cw1, &mut bad);
            assert_eq!(
                j.flips.get(&CODE).copied().unwrap_or(0),
                left as u8,
                "resume canon {canon} {cw0:#06x} -> {cw1:#06x}: mode exits"
            );
            // A handler that resumes elsewhere leaves the region; its continuation enters it
            // again under the control word the handler left: a region of another mode leaves
            // at its entry, having run nothing, and the interpreter runs it all.
            HANDLER_CW.store(0, Relaxed);
            let (mut j, i) = compile_for(&ctx, canon, CODE, Some(cw0));
            let x = run(&mut ctx, &mut j, i, cw1, 1);
            assert_eq!(
                x.instrs == 0,
                left,
                "entry canon {canon} {cw0:#06x} under {cw1:#06x}"
            );
            let p = product(cw1);
            let got = (
                ctx.memory.read::<u64>(DATA + 16),
                ctx.memory.read::<u64>(DATA + 32),
            );
            if got != (p, p) {
                bad.push(format!(
                    "entry canon {canon} {cw0:#06x} under {cw1:#06x}: {got:#018x?}, hw {p:#018x}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A loop whose block has two multiplies with a store between them (its code-write test is a
/// side exit, `Op::BrIf`) and ends in the loop's branch back, run under each kind of control
/// word in a region compiled for it and in one compiled for any, the stored product against
/// the host's: the region runs to its end (no mode exit).
#[test]
fn a_loop_rounds_by_each_control_word() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    const TIMES: u32 = 3;
    let _serial = serial();
    let mut ctx = setup(|a| {
        a.mov(ecx, TIMES)?;
        a.fld(qword_ptr(esi))?;
        let mut top = a.create_label();
        a.set_label(&mut top)?;
        a.fmul(qword_ptr(esi + 8))?;
        a.fst(qword_ptr(esi + 32))?;
        a.fmul(qword_ptr(esi + 8))?;
        a.dec(ecx)?;
        a.jnz(top)?;
        a.fstp(qword_ptr(esi + 16))?;
        a.ret()
    });
    let mut bad = Vec::new();
    for canon in [false, true] {
        for cw in [PLAIN, PC24, CHOP] {
            for generic in [false, true] {
                let (mut j, i) = compile_for(&ctx, canon, CODE, (!generic).then_some(cw));
                let x = run(&mut ctx, &mut j, i, cw, 1);
                assert!(
                    matches!(x.flow, Flow::Ret(DONE)),
                    "canon {canon} {cw:#06x} generic {generic}: left at {:#x}",
                    x.next
                );
                let want = (0..2 * TIMES).fold(X, |p, _| hw_arith(cw, AOp::Mul, p, Y));
                let got = ctx.memory.read::<u64>(DATA + 16);
                if got != want {
                    bad.push(format!(
                        "canon {canon} {cw:#06x} generic {generic}: got {got:#018x}, hw {want:#018x}"
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}
