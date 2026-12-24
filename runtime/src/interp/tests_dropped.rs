//! Translated blocks tc kept no entry for (interp::dropped, tc codegen/kept.rs): their rows in
//! the code map run them here until the next entry the translation has. And what a builtin
//! does at the bound on nested calls.

use super::tests::{context, serial};
use super::*;
use crate::{CPU, Context, Memory};
use std::sync::Mutex;

const CODE: u32 = 0x10000;
const HEAD: u32 = CODE + 5;
const KEPT: u32 = 0x20100;
const DONE: u32 = 0xdead_0000;

/// mov ecx, 5; l: add eax, ecx; dec ecx; jnz l; jmp KEPT
const LOOP: &[u8] = &[
    0xb9, 0x05, 0x00, 0x00, 0x00, 0x01, 0xc8, 0x49, 0x75, 0xfb, 0xe9, 0xf1, 0x00, 0x01, 0x00,
];
/// mov edx, 9; ret
const TAIL: &[u8] = &[0xba, 0x09, 0x00, 0x00, 0x00, 0xc3];

/// TAIL's translation (edx tells it from the interpreted bytes).
fn kept(ctx: &mut Context, entry: u32) -> u32 {
    assert_eq!(entry, KEPT);
    ctx.cpu.regs.edx = 90;
    ctx.pop32()
}

/// Two blocks without an entry and one with.
static ROWS: &[(u32, FuncFn)] = &[(CODE, dropped), (HEAD, dropped), (KEPT, kept)];

fn sparse() -> Context {
    let mut memory = Memory::leak_new(1 << 20);
    memory[CODE..][..LOOP.len()].copy_from_slice(LOOP);
    memory[KEPT..][..TAIL.len()].copy_from_slice(TAIL);
    let mut ctx = Context::new(CPU::default(), 0, 0, memory, &[], ROWS);
    ctx.cpu.regs.esp = 0x80000;
    ctx.push32(DONE);
    ctx
}

static SEEN_REGIONS: Mutex<Vec<(u32, &'static str)>> = Mutex::new(Vec::new());
fn note(pc: u32, region: &'static str) {
    SEEN_REGIONS.lock().unwrap().push((pc, region));
}

/// A pc without an entry runs interpreted, its loop at one level of the host's stack, and goes
/// over to the translation at the first entry: with the interpreter's own rule (`accepts`)
/// refusing every pc, since there is nothing else to run the block.
#[test]
fn runs_to_the_next_entry() {
    let _serial = serial();
    set_report(note);
    for enabled in [true, false] {
        set_enabled(enabled);
        for (at, sum) in [(CODE, 15), (HEAD, 6)] {
            let mut ctx = sparse();
            ctx.cpu.regs.ecx = 3;
            let before = dropped_entries();
            let r = ctx.dispatch(at);
            let entries = dropped_entries() - before;
            assert_eq!(r, DONE);
            assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.edx), (sum, 90));
            assert_eq!(entries, 1, "the loop went through dispatch");
            assert_eq!(ctx.depth, 0);
        }
    }
    set_enabled(true);
    REPORT.store(std::ptr::null_mut(), Ordering::Relaxed);
    let seen = std::mem::take(&mut *SEEN_REGIONS.lock().unwrap());
    // Each address once, under a name of its own: not a module's code tc missed ("image").
    assert!(seen.iter().all(|(_, r)| *r == "dropped"), "{seen:x?}");
}

/// A row without an entry isn't a translation: the interpreter doesn't stop at one.
#[test]
fn is_no_translation() {
    let _serial = serial();
    let ctx = sparse();
    assert!(!translated_at(&ctx, CODE) && !translated_at(&ctx, HEAD));
    assert!(translated_at(&ctx, KEPT));
    assert_eq!(exit_at(&ctx, HEAD), EXIT_NONE);
    assert_eq!(exit_at(&ctx, KEPT), EXIT_OK);
}

/// An interpreted loop passes the safepoint at every backward jump, not only at a spin wait's.
#[test]
fn back_edges_are_safepoints() {
    use crate::interrupt::SAFEPOINT_REQUESTS;
    static STOPS: AtomicU64 = AtomicU64::new(0);
    fn stop() {
        STOPS.fetch_add(1, Ordering::Relaxed);
        SAFEPOINT_REQUESTS.store(0, Ordering::Relaxed);
    }
    let _serial = serial();
    crate::interrupt::set_safepoint_hook(stop);
    let mut ctx = sparse();
    SAFEPOINT_REQUESTS.store(1, Ordering::Relaxed);
    assert_eq!(ctx.dispatch(CODE), DONE);
    assert_eq!(STOPS.load(Ordering::Relaxed), 1);
}

/// A builtin reached by dispatch at the bound on nested calls runs there, and a pending
/// interrupt is served first: the caller's frames aren't unwound for it.
#[test]
fn builtin_at_the_bound() {
    use crate::interrupt;
    let _serial = serial();
    let mut ctx = context(&[]);
    for requested in [false, true] {
        ctx.cpu.regs.ebx = 0;
        ctx.push32(DONE);
        ctx.depth = 7;
        let before = interrupt::max_depth();
        if requested {
            interrupt::request();
        } else {
            interrupt::set_max_depth(7);
        }
        let r = ctx.dispatch(0xfafb_fc00);
        let after = interrupt::max_depth();
        interrupt::set_max_depth(u32::MAX);
        assert_eq!(r, DONE);
        assert_eq!((ctx.cpu.regs.ebx, ctx.depth), (77, 7));
        assert_eq!(after, if requested { before } else { 7 });
    }
}
