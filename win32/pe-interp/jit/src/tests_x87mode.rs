//! The JIT's x87 modes (ir::X87Mode; deusex-web issue 2620) through `hook`, as the interpreter
//! enters regions: a region is compiled for the control word its head was entered with, leaves
//! at its entry under one not of its mode (front::EXIT_MODE) and is dropped (Jit::cw_exit), and
//! a head that has left so FLIPS times is compiled for any control word. Results are the
//! interpreter's (the same code run without the JIT) and, for the vectors that name one, the
//! value the x87 gives under PC = 24 bits (Intel SDM vol. 1 4.8.4: the significand rounded to
//! 24 bits).
//! - A head entered under 53 and 24 bits in turn settles to one region for any control word,
//!   which then runs every vector under both through that one head.
//! - A dropped region is never entered again: not through the map, nor its fast slot, whose
//!   index a later region takes (no region chaining: lookup is the only way in).
//! - A mode exit from a call the region runs inline drops the region only once `hook` has its
//!   frames (Jit::doomed), and the guest returns through the call as it would.
//! - x87 host operations (wasm.rs x87_host, through the ext import) don't write the control
//!   word: a region of fdiv and fsqrt has no mode exit past its entry and, entered again and
//!   again under 24 bits or rounding up, stays one region with no exits.
//! - The 24-bit arm (wasm.rs pc24): a tie of the double that is not one of the exact result
//!   (1 + 2^-23 + (2^-24 - 2^-60): the double rounds onto the tie, the exact result is below it),
//!   a subnormal and the largest double take the host's; 1 + (2^-24 + 2^-60) rounds up to
//!   1 + 2^-23.
#![cfg(target_arch = "x86_64")]

use iced_x86::code_asm::*;
use runtime::interp_api::{BlockExit, Flow, resume};
use runtime::{Context, Flags};
use std::sync::atomic::Ordering::Relaxed;

use crate::front::EXIT_MODE;
use crate::ir::X87Mode;
use crate::tests_exec::{CODE, DATA, DONE, STACK, case, put, serial, test_ctx};
use crate::tests_x87p::copy_exit;
use crate::{Ent, FLIPS, FORCE_GENERIC, HOT, JIT, Jit, fast_slot, hook, install_jit};

/// fld [esi]; fadd, fmul, fdiv [esi + 8] into [esi + 16], [esi + 24], [esi + 32]; ret.
pub(crate) const A: u32 = CODE;
/// fld [esi]; fsub [esi + 8] into [esi + 16]; ret: another head (its region may take A's index).
const B: u32 = CODE + 0x60;
/// call F; mov dword [esi + 48], 1; ret, where F loads [esi + 40] into the control word and
/// multiplies: a mode exit inside the inline call.
pub(crate) const C: u32 = CODE + 0x90;
const F: u32 = CODE + 0xc0;
/// fld [esi]; fdiv [esi + 8]; fsqrt into [esi + 16]; fld [esi]; fsqrt; fdiv [esi + 8] into
/// [esi + 24]; ret: x87 host operations (wasm.rs x87_host) with no control word write.
const H: u32 = CODE + 0xe0;

const PLAIN: u16 = 0x027f;
pub(crate) const PC24: u16 = 0x007f;
const CHOP: u16 = 0x0e7f;
/// PC 24 bits, RC up.
const UP24: u16 = 0x087f;

/// Operand pairs for A (and B).
const VECS: [(u64, u64); 6] = [
    // 1 + (2^-24 + 2^-60): above the tie, 1 + 2^-23 under 24 bits.
    (0x3ff0_0000_0000_0000, 0x3e70_0000_0001_0000),
    // (1 + 2^-23) + (2^-24 - 2^-60): the double is the tie 1 + 2^-23 + 2^-24, the exact sum
    // below it: 1 + 2^-23 under 24 bits (the tie's even neighbour would be 1 + 2^-22).
    (0x3ff0_0000_2000_0000, 0x3e6f_ffff_fffe_0000),
    // A subnormal (times 1, over 1).
    (0x0000_0000_1000_0001, 0x3ff0_0000_0000_0000),
    // The largest double.
    (0x7fef_ffff_ffff_ffff, 0x3ff0_0000_0000_0000),
    // -0.1, 0.2.
    (0xbfb9_9999_9999_999a, 0x3fc9_9999_9999_999a),
    (0x4009_21fb_5444_2d18, 0x3fe6_a09e_667f_3bcd),
];

pub(crate) fn setup() -> Context {
    let mut ctx = test_ctx(1);
    let (n, f) = case("fadd fmul fdiv", |a| {
        for (k, op) in [0u32, 1, 2].into_iter().enumerate() {
            a.fld(qword_ptr(esi))?;
            match op {
                0 => a.fadd(qword_ptr(esi + 8))?,
                1 => a.fmul(qword_ptr(esi + 8))?,
                _ => a.fdiv(qword_ptr(esi + 8))?,
            }
            a.fstp(qword_ptr(esi + 16 + 8 * k as i32))?;
        }
        a.ret()
    });
    put(&mut ctx, A, &n, &f);
    let (n, f) = case("fsub", |a| {
        a.fld(qword_ptr(esi))?;
        a.fsub(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(esi + 16))?;
        a.ret()
    });
    put(&mut ctx, B, &n, &f);
    let (n, f) = case("call F; mov; ret", |a| {
        a.call(F as u64)?;
        a.mov(dword_ptr(esi + 48), 1)?;
        a.ret()
    });
    put(&mut ctx, C, &n, &f);
    let (n, f) = case("F: fldcw; fld; fmul; fstp; ret", |a| {
        a.fldcw(word_ptr(esi + 40))?;
        a.fld(qword_ptr(esi))?;
        a.fmul(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(esi + 24))?;
        a.ret()
    });
    put(&mut ctx, F, &n, &f);
    let (n, f) = case("fdiv fsqrt; fsqrt fdiv", |a| {
        a.fld(qword_ptr(esi))?;
        a.fdiv(qword_ptr(esi + 8))?;
        a.fsqrt()?;
        a.fstp(qword_ptr(esi + 16))?;
        a.fld(qword_ptr(esi))?;
        a.fsqrt()?;
        a.fdiv(qword_ptr(esi + 8))?;
        a.fstp(qword_ptr(esi + 24))?;
        a.ret()
    });
    put(&mut ctx, H, &n, &f);
    ctx
}

/// This thread's Jit, compiling in place; dropped (its regions retired, its slot given back)
/// with the returned guard.
pub(crate) struct ThreadJit;
impl ThreadJit {
    pub(crate) fn new(ctx: &Context) -> Self {
        JIT.with(|j| {
            let mut n = Jit::new(ctx).expect("a state slot");
            n.sync = true;
            install_jit(&mut j.borrow_mut(), n);
        });
        ThreadJit
    }
    pub(crate) fn with<R>(&self, f: impl FnOnce(&Jit) -> R) -> R {
        JIT.with(|j| f(j.borrow().as_ref().expect("a Jit")))
    }
    pub(crate) fn done(&self, pc: u32) -> Option<usize> {
        self.with(|j| match j.map.get(&pc) {
            Some(&Ent::Done(i)) => Some(i),
            _ => None,
        })
    }
    pub(crate) fn flips(&self, pc: u32) -> u8 {
        self.with(|j| j.flips.get(&pc).copied().unwrap_or(0))
    }
}
impl Drop for ThreadJit {
    fn drop(&mut self) {
        JIT.with(|j| j.borrow_mut().take());
        crate::SLOT.set(None);
        FORCE_GENERIC.set(false);
    }
}

/// The state for a run of `head` under `cw` on (`a`, `b`); the control word at [esi + 40].
fn prime(ctx: &mut Context, cw: u16, a: u64, b: u64, inner: u16) {
    let r = &mut ctx.cpu.regs;
    (r.esi, r.esp) = (DATA, STACK);
    ctx.cpu.flags = Flags::from_bits_retain(0x2);
    ctx.cpu.fpu = Default::default();
    ctx.cpu.fpu.control = cw;
    ctx.memory.write::<u32>(STACK, DONE);
    ctx.memory.write::<u64>(DATA, a);
    ctx.memory.write::<u64>(DATA + 8, b);
    for o in [16, 24, 32, 48] {
        ctx.memory.write::<u64>(DATA + o, 0);
    }
    ctx.memory.write::<u16>(DATA + 40, inner);
}

/// The results A, B, C leave: [esi + 16], [esi + 24], [esi + 32], [esi + 48]; the control
/// word.
fn results(ctx: &Context) -> ([u64; 4], u16) {
    let m = |o: u32| ctx.memory.read::<u64>(DATA + o);
    ([m(16), m(24), m(32), m(48)], ctx.cpu.fpu.control)
}

/// Interpret from `x` to the guest function's return (DONE).
fn to_done(ctx: &mut Context, x: BlockExit) {
    let to = match x.flow {
        Flow::Ret(t) => t,
        _ => resume(ctx, x),
    };
    assert_eq!(to, DONE, "returned");
}

/// Enter `head` through `hook` as the interpreter would, then interpret to the return: the
/// region's exit if one ran (instrs 0: it left at its entry), and the results.
pub(crate) fn enter(
    ctx: &mut Context,
    head: u32,
    cw: u16,
    (a, b): (u64, u64),
    inner: u16,
) -> (Option<BlockExit>, ([u64; 4], u16)) {
    prime(ctx, cw, a, b, inner);
    let x = hook(ctx, head);
    let at = BlockExit {
        at: head,
        next: head,
        flow: Flow::Next,
        instrs: 0,
    };
    to_done(ctx, x.as_ref().map_or(at, copy_exit));
    (x, results(ctx))
}

/// The same run interpreted only.
pub(crate) fn interp(
    ctx: &mut Context,
    head: u32,
    cw: u16,
    (a, b): (u64, u64),
    inner: u16,
) -> ([u64; 4], u16) {
    prime(ctx, cw, a, b, inner);
    let at = BlockExit {
        at: head,
        next: head,
        flow: Flow::Next,
        instrs: 0,
    };
    to_done(ctx, at);
    results(ctx)
}

/// Enter `head` under `cw` until a region runs it (not only leaves at its entry), each run
/// against the interpreter's: the region's exit.
pub(crate) fn until_ran(ctx: &mut Context, head: u32, cw: u16, bad: &mut Vec<String>) -> BlockExit {
    let hot = HOT.load(Relaxed);
    for n in 0..3 * hot as usize + 3 {
        let v = VECS[n % VECS.len()];
        let (x, got) = enter(ctx, head, cw, v, cw);
        let want = interp(ctx, head, cw, v, cw);
        if got != want {
            bad.push(format!(
                "{head:#x} {cw:#06x} {v:#x?}: {got:#x?}, interp {want:#x?}"
            ));
        }
        if let Some(x) = x
            && x.instrs > 0
        {
            return x;
        }
    }
    panic!("{head:#x} under {cw:#06x}: no region ran");
}

#[test]
fn modes_of_control_words() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    for (cw, arith, m) in [
        (0x027f, true, X87Mode::Plain),
        (0x037f, true, X87Mode::Plain),
        (0x017f, true, X87Mode::Plain),
        (0x007f, true, X87Mode::Pc24),
        (0x0e7f, true, X87Mode::Generic),
        (0x047f, true, X87Mode::Generic),
        (0x0c7f, false, X87Mode::Generic),
        (0x007f, false, X87Mode::Near),
        (0x027f, false, X87Mode::Near),
    ] {
        assert_eq!(X87Mode::of(cw, arith), m, "{cw:#06x} arith {arith}");
    }
    for (m, fits) in [
        (X87Mode::Generic, [true; 6]),
        (X87Mode::Plain, [true, true, true, false, false, false]),
        (X87Mode::Pc24, [false, false, false, true, false, false]),
        (X87Mode::Near, [true, true, true, true, false, false]),
    ] {
        for (cw, f) in [0x027f, 0x037f, 0x017f, 0x007f, 0x0e7f, 0x047f]
            .into_iter()
            .zip(fits)
        {
            assert_eq!(m.fits(cw), f, "{m:?} {cw:#06x}");
        }
    }
}

/// The 24-bit vectors' values (above), and rounding up (RC = 10, a region for any control
/// word): the JIT's must be these, as the interpreter's are.
#[test]
fn pc24_vectors_round_to_24_bits() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let mut bad = Vec::new();
    // 1 + 2^-23; 1 + 2^-22.
    let (one23, one22) = (0x3ff0_0000_2000_0000u64, 0x3ff0_0000_4000_0000u64);
    for (cw, sums) in [(PC24, [one23, one23]), (UP24, [one23, one22])] {
        for canon in [false, true] {
            for generic in [false, true] {
                let (mut j, i) =
                    crate::tests_x87p::compile_for(&ctx, canon, A, (!generic).then_some(cw));
                let how = format!("{cw:#06x} canon {canon} generic {generic}");
                for (n, v) in VECS.into_iter().enumerate() {
                    prime(&mut ctx, cw, v.0, v.1, cw);
                    let x = crate::tests_x87p::exec_to_done(&mut ctx, &mut j, i);
                    assert!(matches!(x.flow, Flow::Ret(DONE)), "{how}: a mode exit");
                    let got = results(&ctx).0;
                    let want = interp(&mut ctx, A, cw, v, cw).0;
                    let sum = sums.get(n).copied();
                    if got != want || sum.is_some_and(|s| got[0] != s) {
                        bad.push(format!(
                            "{how} {v:#x?}: {got:#x?}, sum {sum:#x?}, interp {want:#x?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A head entered under 53 bits, then 24, then 53 again leaves its region twice (FLIPS) and is
/// compiled for any control word: that one region then runs every vector under each control
/// word in turn, with no more exits.
#[test]
fn a_head_entered_under_both_modes_settles_to_generic() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let jit = ThreadJit::new(&ctx);
    let mut bad = Vec::new();
    for (flips, cw) in [(0, PLAIN), (1, PC24), (2, PLAIN)] {
        let x = until_ran(&mut ctx, A, cw, &mut bad);
        assert!(matches!(x.flow, Flow::Ret(DONE)), "{cw:#06x}: left");
        assert_eq!(jit.flips(A), flips, "{cw:#06x}: mode exits");
    }
    let i = jit.done(A).expect("compiled");
    for n in 0..4 * VECS.len() {
        let cw = [PLAIN, PC24, CHOP, PC24][n % 4];
        let v = VECS[n / 4 % VECS.len()];
        let (x, got) = enter(&mut ctx, A, cw, v, cw);
        let want = interp(&mut ctx, A, cw, v, cw);
        if got != want {
            bad.push(format!("{cw:#06x} {v:#x?}: {got:#x?}, interp {want:#x?}"));
        }
        assert!(
            x.is_some_and(|x| matches!(x.flow, Flow::Ret(DONE))),
            "{cw:#06x}: the region didn't run to its end"
        );
        assert_eq!(jit.done(A), Some(i), "{cw:#06x}: another region");
    }
    assert_eq!(jit.flips(A), FLIPS);
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A region that left at its entry is dropped: out of the map, its fast slot cleared and its
/// index free. B's region, compiled next, takes that index; A entered again is interpreted
/// (counting toward a new region), never B's region.
#[test]
fn a_dropped_region_is_never_entered_again() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let jit = ThreadJit::new(&ctx);
    let mut bad = Vec::new();
    until_ran(&mut ctx, A, PLAIN, &mut bad);
    let ia = jit.done(A).expect("compiled");
    let (x, _) = enter(&mut ctx, A, PC24, VECS[0], PC24);
    assert_eq!(
        x.map(|x| x.instrs),
        Some(0),
        "A under 24 bits: left at its entry"
    );
    jit.with(|j| {
        assert!(
            j.regions.get(ia).is_some_and(Option::is_none),
            "not dropped"
        );
        assert!(j.free.contains(&ia), "index not free");
        assert!(matches!(j.map.get(&A), Some(Ent::Count(0))), "still mapped");
        assert_ne!(
            j.fast.get(fast_slot(A)).copied(),
            Some((A, ia as u32 + 1)),
            "fast slot kept"
        );
    });
    until_ran(&mut ctx, B, PLAIN, &mut bad);
    assert_eq!(jit.done(B), Some(ia), "B's region didn't take A's index");
    for v in VECS {
        let (x, got) = enter(&mut ctx, A, PLAIN, v, PLAIN);
        let want = interp(&mut ctx, A, PLAIN, v, PLAIN);
        assert!(x.is_none(), "A entered a region");
        if got != want {
            bad.push(format!("A {v:#x?}: {got:#x?}, interp {want:#x?}"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// F, inlined into C's region, loads a control word not of the region's mode and multiplies:
/// the region leaves before the multiply from F's inline frame. `hook` returns through the
/// call (its frames), so C's store after the call runs, and only then drops the region.
#[test]
fn a_mode_exit_inside_an_inline_call_returns_through_it() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let jit = ThreadJit::new(&ctx);
    let mut bad = Vec::new();
    // The notices given before C is compiled: F's fldcw then leaves for the mode, not for a
    // notice (front::EXIT_NOTE).
    runtime::note_control(PC24);
    runtime::note_control(0x037f);
    until_ran(&mut ctx, C, PLAIN, &mut bad);
    let i = jit.done(C).expect("compiled");
    for (k, v) in VECS.into_iter().enumerate() {
        let (x, got) = enter(&mut ctx, C, PLAIN, v, PC24);
        let want = interp(&mut ctx, C, PLAIN, v, PC24);
        if got != want || got.0[3] != 1 {
            bad.push(format!("C {v:#x?}: {got:#x?}, interp {want:#x?}"));
        }
        if k == 0 {
            let x = x.expect("the region ran");
            assert!(x.instrs > 0, "left at the entry");
            jit.with(|j| {
                assert!(j.doomed.is_empty(), "not dropped");
                assert!(j.regions.get(i).is_some_and(Option::is_none), "not dropped");
            });
            assert_eq!(jit.flips(C), 1);
        }
    }
    runtime::x87_notice_reset();
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// THESEUS_JIT_X87_GENERIC (FORCE_GENERIC): regions compiled for any control word.
#[test]
fn forced_generic_regions_run_under_any_control_word() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let jit = ThreadJit::new(&ctx);
    FORCE_GENERIC.set(true);
    let mut bad = Vec::new();
    until_ran(&mut ctx, A, PLAIN, &mut bad);
    let i = jit.done(A).expect("compiled");
    for cw in [PC24, CHOP, PLAIN] {
        let (x, got) = enter(&mut ctx, A, cw, VECS[0], cw);
        let want = interp(&mut ctx, A, cw, VECS[0], cw);
        assert!(x.is_some_and(|x| x.instrs > 0), "{cw:#06x}: left");
        if got != want {
            bad.push(format!("{cw:#06x}: {got:#x?}, interp {want:#x?}"));
        }
    }
    assert_eq!(jit.done(A), Some(i));
    assert_eq!(jit.flips(A), 0);
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// The mode exits (front::EXIT_MODE) in `r` past its entry's check: guards after a control word
/// write (front.rs mode_guard).
fn mode_exits(r: &crate::ir::Region) -> usize {
    use crate::ir::{Op, Target};
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter(|o| match o {
            Op::BrIf(_, Target::Out(x)) | Op::Br(Target::Out(x)) => x.kind == EXIT_MODE,
            _ => false,
        })
        .count()
}

/// H's divides and square roots under 24 bits (some take the host's) or rounding up (all do):
/// lowered with no fallback and no mode exit past the entry, and run through `hook` until
/// compiled, then every vector twice more: each run the region's to its end (no exit inside
/// it), one region, no flips (no exit at its entry), the interpreter's results.
#[test]
fn host_operations_leave_no_mode_exit() {
    // PC = 24 is opt-in (THESEUS_X87_PC=1; runtime fpu_pc.rs).
    let _pc = crate::tests_exec::pc_scope(true);
    let _serial = serial();
    let mut ctx = setup();
    let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
    let plain = |a: u32| (H..H + 0x20).contains(&a);
    let fm = crate::front::form(H, &read, &plain).expect("region");
    for (cw, m) in [(PC24, X87Mode::Pc24), (UP24, X87Mode::Generic)] {
        let x = crate::front::X87Cfg {
            cw: Some(cw),
            unnoted: 0,
        };
        let (r, st) = crate::front::lower_cfg(&fm, x);
        assert_eq!(r.x87, m, "{cw:#06x}");
        assert_eq!(st.fallbacks, 0, "{cw:#06x}: fallbacks");
        assert_eq!(mode_exits(&r), 0, "{cw:#06x}: mode exits past the entry");
    }
    let mut bad = Vec::new();
    for cw in [PC24, UP24] {
        let jit = ThreadJit::new(&ctx);
        until_ran(&mut ctx, H, cw, &mut bad);
        let i = jit.done(H).expect("compiled");
        for v in VECS.into_iter().chain(VECS) {
            let (x, got) = enter(&mut ctx, H, cw, v, cw);
            let want = interp(&mut ctx, H, cw, v, cw);
            if got != want {
                bad.push(format!("{cw:#06x} {v:#x?}: {got:#x?}, interp {want:#x?}"));
            }
            assert!(
                x.is_some_and(|x| matches!(x.flow, Flow::Ret(DONE))),
                "{cw:#06x} {v:#x?}: the region didn't run to its end"
            );
        }
        assert_eq!(jit.done(H), Some(i), "{cw:#06x}: another region");
        assert_eq!(jit.flips(H), 0, "{cw:#06x}: flips");
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}
