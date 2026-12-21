//! The JIT's x87 arithmetic tests a per-region local, whether the control word isn't plain
//! (wasm.rs set_np; deusex-web issue 2620), instead of loading S_FCW at each op. The local is
//! set at the region's entry and after each op that may change the control word, so the next
//! op rounds by the new one, on both engines, as the host's x87 does under it (tests_x87pc
//! hw_arith):
//! - fldcw inside the region (its store to S_FCW);
//! - a callee: a call to an import thunk whose builtin (_controlfp's kind) changes the control
//!   word, run in place (`Op::Ext`);
//! - an instruction the interpreter runs in place (`Op::Fallback`: fldenv);
//! - a fault handler that changes the context's control word and resumes after the faulting
//!   instruction (idiv by zero, which the fallback runs: the region goes on), and a region
//!   entered again under a changed control word (every exit's continuation, a handler's
//!   elsewhere included).
//!
//! Each runs with one multiply on each side of the change, and with two: a segment of two
//! x87 ops tests the local once and has a version for each kind of control word (wasm.rs
//! Fx::block).
#![cfg(target_arch = "x86_64")]

use iced_x86::code_asm::*;
use runtime::interp_api::{add_code_range, set_enabled};
use runtime::{CPU, Cont, ContFn, Context, Flags, Memory};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU16, AtomicUsize};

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

type Body = fn(&mut CodeAssembler) -> Result<(), IcedError>;

/// The multiplies `mul` does, 1 or 2.
static MULS: AtomicUsize = AtomicUsize::new(1);

/// fld [esi]; fmul [esi + 8] (MULS times); fstp [esi + `to`].
fn mul(a: &mut CodeAssembler, to: i32) -> Result<(), IcedError> {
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

/// Each count of multiplies in turn (MULS); with two, the regions compiled meanwhile version
/// their segments (wasm.rs VERSIONED: at least one each side of the change).
fn each_muls(mut f: impl FnMut()) {
    for muls in [1, 2] {
        MULS.store(muls, Relaxed);
        let versioned = crate::wasm::VERSIONED.load(Relaxed);
        f();
        if muls == 2 {
            assert!(
                crate::wasm::VERSIONED.load(Relaxed) >= versioned + 2,
                "no segment versioned"
            );
        }
    }
    MULS.store(1, Relaxed);
}

/// A context with `body` at CODE and `jmp [IAT]` at THUNK.
fn setup(body: Body) -> Context {
    set_enabled(true);
    add_code_range(CODE, CODE + 0x100, true);
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), BLOCKS, &[]);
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

/// The regions at `heads`, compiled on the canonical engine if `canon`.
fn compile(ctx: &Context, canon: bool, heads: &[u32]) -> (Jit, Vec<usize>) {
    let mut j = if canon {
        Jit::new_in(ctx, canon_engine())
    } else {
        Jit::new(ctx)
    }
    .expect("a state slot");
    j.sync = true;
    j.pending = heads.to_vec();
    while !j.pending.is_empty() {
        j.compile_batch(ctx);
        j.collect(true);
    }
    let regions = heads
        .iter()
        .map(|h| match j.map.get(h) {
            Some(&Ent::Done(i)) => i,
            _ => panic!("{h:#x} not compiled"),
        })
        .collect();
    (j, regions)
}

/// Run region `i` under control word `cw` with the operands at DATA and the results at DATA +
/// 16 and DATA + 32 cleared; `divisor` is idiv's (ebp; edx:eax = 1).
fn run(ctx: &mut Context, j: &mut Jit, i: usize, cw: u16, divisor: u32) {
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
    let _ = j.exec(ctx, i);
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
fn changed_inside(name: &str, body: Body, fallback: bool) {
    let _serial = serial();
    each_muls(|| changed_inside_once(name, body, fallback));
}

fn changed_inside_once(name: &str, body: Body, fallback: bool) {
    let mut ctx = setup(body);
    assert_eq!(fallbacks(&ctx, CODE) > 0, fallback, "{name}: fallbacks");
    let mut bad = Vec::new();
    for canon in [false, true] {
        let (mut j, regions) = compile(&ctx, canon, &[CODE]);
        for (cw0, cw1) in CHANGES {
            ctx.memory.write::<u16>(DATA + 24, cw1);
            ctx.memory
                .write::<[u32; 7]>(DATA + 0x40, [cw1 as u32, 0, 0xffff, 0, 0, 0, 0]);
            NEW_CW.store(cw1, Relaxed);
            let runs = EXT_RUNS.load(Relaxed);
            run(&mut ctx, &mut j, regions[0], cw0, 1);
            if name == "callee" {
                assert_eq!(EXT_RUNS.load(Relaxed), runs + 1, "the builtin ran in place");
            }
            assert_eq!(ctx.cpu.fpu.control, cw1, "{name}");
            check(&ctx, &format!("{name} canon {canon}"), cw0, cw1, &mut bad);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

#[test]
fn fldcw_is_seen_by_the_next_op() {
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

fn handler(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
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
    let _serial = serial();
    let _reset = NoHandler;
    runtime::set_divide_error_hook(handler);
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
        let (mut j, regions) = compile(&ctx, canon, &[CODE]);
        for (cw0, cw1) in CHANGES {
            HANDLER_CW.store(cw1, Relaxed);
            run(&mut ctx, &mut j, regions[0], cw0, 0);
            assert_eq!(ctx.cpu.fpu.control, cw1, "the handler ran");
            check(&ctx, &format!("resume canon {canon}"), cw0, cw1, &mut bad);
            // A handler that resumes elsewhere leaves the region; its continuation enters one
            // again, under the control word the handler left: the entry's.
            HANDLER_CW.store(0, Relaxed);
            run(&mut ctx, &mut j, regions[0], cw1, 1);
            let p = product(cw1);
            let got = (
                ctx.memory.read::<u64>(DATA + 16),
                ctx.memory.read::<u64>(DATA + 32),
            );
            if got != (p, p) {
                bad.push(format!(
                    "entry canon {canon} {cw1:#06x}: {got:#018x?}, hw {p:#018x}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A loop whose block has two multiplies with a store between them (its code-write test is a
/// side exit, `Op::BrIf`) and ends in the loop's branch back: one segment, versioned once per
/// block (wasm.rs ends_segment), run under each kind of control word, the stored product
/// against the host's.
#[test]
fn a_segment_runs_across_a_side_exit_and_the_loop_branch() {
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
        let versioned = crate::wasm::VERSIONED.load(Relaxed);
        let (mut j, regions) = compile(&ctx, canon, &[CODE]);
        assert!(
            crate::wasm::VERSIONED.load(Relaxed) > versioned,
            "the loop's block isn't one versioned segment"
        );
        for cw in [PLAIN, PC24, CHOP] {
            run(&mut ctx, &mut j, regions[0], cw, 1);
            let want = (0..2 * TIMES).fold(X, |p, _| hw_arith(cw, AOp::Mul, p, Y));
            let got = ctx.memory.read::<u64>(DATA + 16);
            if got != want {
                bad.push(format!(
                    "canon {canon} {cw:#06x}: got {got:#018x}, hw {want:#018x}"
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}
