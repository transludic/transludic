//! Where a JIT region hands the turn over (deusex-web issue 2209). The interpreter runs the spin
//! hook (a turn hand-over) at the back edge that brings the thread's count to a multiple of
//! SPIN_EVERY (runtime interp.rs back_edge). A region counts the back edges it took when it
//! exits (back_edges), so unless its poll countdown ends on that edge, the hand-over came at the
//! region's exit instead: up to POLL - 1 iterations late, by an amount that depends on where
//! the count stood when the region was entered, i.e. on which code was compiled when (Abe's
//! frames under THESEUS_JIT_THREADS=1 differed from the interpreter's).
//!
//! The loop adds the dword at DATA to ebx each iteration, and "the other thread" (tests_spin's
//! hook) adds BUMP to that dword at each hand-over, so ebx records where each one came. Expected
//! values: the interpreter's run, checked against the hand-over rule above and ADD/DEC/JNZ
//! (Intel SDM vol. 2).

use std::cell::RefCell;
use std::sync::atomic::Ordering::Relaxed;

use iced_x86::code_asm::*;
use runtime::Context;
use runtime::Flags;
use runtime::interp_api::{BlockExit, Flow, back_edges, resume, set_block_hook};

use crate::tests_exec::{CODE, DATA, DONE, STACK, case, put, test_ctx};
use crate::tests_spin::{ARMED, BASE, BUMP, SPINS, other_thread};
use crate::{Ent, Jit};

/// runtime interp.rs SPIN_EVERY.
const SPIN_EVERY: u32 = 4096;
/// Loop iterations: ITERS - 1 back edges, more than SPIN_EVERY.
const ITERS: u32 = SPIN_EVERY + 300;

thread_local! {
    /// The compiled loop and its region, on the thread running it under the JIT.
    static RUN: RefCell<Option<(Jit, usize)>> = const { RefCell::new(None) };
}

/// The block hook: the loop's region at its head, on a thread that set RUN; interpret elsewhere.
fn region_hook(ctx: &mut Context, pc: u32) -> Option<BlockExit> {
    RUN.with(|r| {
        let mut r = r.try_borrow_mut().ok()?;
        let (j, i) = r.as_mut()?;
        (pc == CODE).then(|| j.exec(ctx, *i).0)
    })
}

/// `l: add ebx, [esi]; dec ecx; jnz l; ret`, run from CODE on a new thread (its back-edge count
/// starts at 0) after counting `pre` back edges, under the JIT or interpreted. Returns ebx and
/// the hand-overs.
fn run(jit: bool, pre: u32) -> (u32, u32) {
    std::thread::spawn(move || {
        let name = "l: add ebx, [esi]; dec ecx; jnz l; ret";
        let (_, f) = case(name, |a| {
            let mut l = a.create_label();
            a.set_label(&mut l)?;
            a.add(ebx, dword_ptr(esi))?;
            a.dec(ecx)?;
            a.jnz(l)?;
            a.ret()
        });
        let mut ctx = test_ctx(1);
        put(&mut ctx, CODE, name, &f);
        if jit {
            let mut j = Jit::new(&ctx).expect("a state slot");
            j.sync = true;
            j.pending = vec![CODE];
            while !j.pending.is_empty() {
                j.compile_batch(&ctx);
                j.collect(true);
            }
            let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
                panic!("not compiled");
            };
            RUN.with(|r| *r.borrow_mut() = Some((j, i)));
        }
        BASE.store(ctx.memory.as_ptr() as usize, Relaxed);
        let r = &mut ctx.cpu.regs;
        (r.ebx, r.ecx, r.esi, r.esp) = (0, ITERS, DATA, STACK);
        ctx.cpu.flags = Flags::from_bits_retain(0x2);
        ctx.memory.write::<u32>(STACK, DONE);
        ctx.memory.write::<u32>(DATA, 0);
        back_edges(pre);
        SPINS.store(0, Relaxed);
        ARMED.store(true, Relaxed);
        let at = resume(
            &mut ctx,
            BlockExit {
                at: CODE,
                next: CODE,
                flow: Flow::Next,
                instrs: 0,
            },
        );
        ARMED.store(false, Relaxed);
        let spins = SPINS.load(Relaxed);
        RUN.with(|r| r.borrow_mut().take());
        assert_eq!(at, DONE, "jit {jit} pre {pre}: returned");
        assert_eq!(ctx.cpu.regs.ecx, 0, "jit {jit} pre {pre}: ecx");
        (ctx.cpu.regs.ebx, spins)
    })
    .join()
    .expect("the run's thread")
}

/// The hand-over rule: one at back edge k (after iteration k) when pre + k is a multiple of
/// SPIN_EVERY; each adds BUMP to the ITERS - k iterations after it.
fn expected(pre: u32) -> (u32, u32) {
    let (mut sum, mut spins) = (0u32, 0u32);
    for k in 1..ITERS {
        if (pre + k) % SPIN_EVERY == 0 {
            spins += 1;
            sum = sum.wrapping_add(BUMP * (ITERS - k));
        }
    }
    (sum, spins)
}

/// Under the JIT the hand-overs come at the interpreter's back edges, wherever the thread's count
/// stood when the region was entered (0: POLL divides SPIN_EVERY, so the region's polls land on
/// it; the others don't).
#[test]
fn hand_over_at_the_interpreters_edge() {
    let _serial = crate::tests_exec::serial();
    runtime::interrupt::set_spin_hook(other_thread);
    set_block_hook(region_hook);
    for pre in [0, 1, 37, 100, SPIN_EVERY - 1] {
        let want = expected(pre);
        assert_eq!(run(false, pre), want, "pre {pre}: interpreter");
        assert_eq!(run(true, pre), want, "pre {pre}: JIT");
    }
}
