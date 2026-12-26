//! `Op::Ext`: a direct call to an import thunk (`jmp [iat]`) runs inline, and the thunk's jump
//! to a builtin runs in place (lib.rs `ext`) instead of leaving the region from the inline
//! frame. Each case checks the state and the exit against what the interpreter does for the
//! same code (a call, the thunk's jump dispatching the builtin, the caller going on where the
//! builtin returned to), by hand: the difftest can't replay a builtin, so under THESEUS_JIT=2
//! `ext` declines and these paths are covered here and by the frame comparison against t0.

use iced_x86::code_asm::*;
use runtime::interp_api::{add_code_range, set_enabled};
use runtime::{CPU, Cont, ContFn, Context, Memory};
use std::sync::atomic::Ordering::Relaxed;

use crate::{
    EXT_LOOKUPS, EXT_NOWRITE_BAD, EXT_RUNS, EXT_SKIPS, EXT_STALE, EXT_VERIFY, Ent, Jit, flow_key,
    set_no_write,
};

/// flow_key's kinds.
const JUMP: u32 = 1;
const RET: u32 = 4;

const CODE: u32 = 0x1000;
const THUNK: u32 = 0x1080;
const GUEST: u32 = 0x10c0;
const IAT: u32 = 0xC_0000;
const STACK: u32 = 0xF_0000;
const DONE: u32 = 0xE_E000;
/// Builtins: ebx = 77; ebx = 88; returns to REDIRECT (a longjmp); patches the caller's code.
const B77: u32 = 0x7000_0000;
const B88: u32 = 0x7000_0010;
const BREDIR: u32 = 0x7000_0020;
const BPATCH: u32 = 0x7000_0030;
const BYPATCH: u32 = 0x7000_0040;
const BCALLS: u32 = 0x7000_0050;
const BCPATCH: u32 = 0x7000_0060;
const BREGION: u32 = 0x7000_0070;
const REDIRECT: u32 = 0x1234_5678;

fn b77(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    ctx.cpu.regs.ebx = 77;
    Cont(Context::return_from_x86, 0)
}
fn b88(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    ctx.cpu.regs.ebx = 88;
    Cont(Context::return_from_x86, 0)
}
fn bredir(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    ctx.redirect = REDIRECT;
    Cont(Context::return_from_x86, 0)
}
/// `add eax, 1` (05 01 00 00 00) after the call becomes `add eax, 2`.
fn bpatch(ctx: &mut Context) -> Cont {
    ctx.pop32(); // call_builtin's marker return address
    ctx.memory.write::<u8>(CODE + 6, 2);
    Cont(Context::return_from_x86, 0)
}
/// `bpatch` after letting other guest threads run (gil: runtime::note_yield).
fn bypatch(ctx: &mut Context) -> Cont {
    runtime::note_yield();
    bpatch(ctx)
}
/// ebx = 99, having run guest code (the busy hook declined it, as when a builtin calls back).
fn bcalls(ctx: &mut Context) -> Cont {
    crate::BUSY.fetch_add(1, Relaxed);
    b77(ctx);
    ctx.cpu.regs.ebx = 99;
    Cont(Context::return_from_x86, 0)
}
/// `bpatch` having run guest code (`bcalls`).
fn bcpatch(ctx: &mut Context) -> Cont {
    crate::BUSY.fetch_add(1, Relaxed);
    bpatch(ctx)
}
/// ebx = 77, noting the compiled region the crash report would name while it runs.
static REGION_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
fn bregion(ctx: &mut Context) -> Cont {
    REGION_SEEN.store(runtime::jit_region::get(), Relaxed);
    b77(ctx)
}
static BLOCKS: &[(u32, ContFn)] = &[
    (B77, b77),
    (B88, b88),
    (BREDIR, bredir),
    (BPATCH, bpatch),
    (BYPATCH, bypatch),
    (BCALLS, bcalls),
    (BCPATCH, bcpatch),
    (BREGION, bregion),
];

/// `set_no_write(addrs)` and THESEUS_JIT_EXT_VERIFY = `verify` until dropped.
struct NoWrite;
impl NoWrite {
    fn set(addrs: &[u32], verify: bool) -> NoWrite {
        set_no_write(addrs.to_vec());
        EXT_VERIFY.store(u32::from(verify), Relaxed);
        NoWrite
    }
}
impl Drop for NoWrite {
    fn drop(&mut self) {
        set_no_write(Vec::new());
        EXT_VERIFY.store(0, Relaxed);
    }
}

/// `call THUNK; add eax, 1; ret` at CODE, `jmp [IAT]` at THUNK, `ret` at GUEST; region formed
/// at CODE and compiled.
fn setup() -> (Context, Jit, usize) {
    setup_with(1, false)
}

/// `setup` with `add eax, add`, and with `mov esp, edx` before the thunk's jump if `esp_edx`.
fn setup_with(add: i32, esp_edx: bool) -> (Context, Jit, usize) {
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
    let mut put = |at: u32, f: &dyn Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError>| {
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap();
        for (o, b) in a.assemble(at as u64).unwrap().iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *b);
        }
    };
    put(CODE, &|a| {
        a.call(THUNK as u64)?;
        a.add(eax, add)?;
        a.ret()
    });
    put(THUNK, &|a| {
        if esp_edx {
            a.mov(esp, edx)?;
        }
        a.jmp(dword_ptr(IAT))
    });
    put(GUEST, &|a| a.ret());
    assert_eq!(ctx.memory.read::<[u8; 2]>(CODE + 5), [0x05, add as u8]);
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    j.collect(true);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled");
    };
    (ctx, j, i)
}

/// Run the region with the IAT holding `iat`: the exit (flow_key), its frame, eax, ebx and the
/// instructions run.
fn run(ctx: &mut Context, j: &mut Jit, i: usize, iat: u32) -> ((u32, u32), u32, u32, u32, u32) {
    ctx.memory.write::<u32>(IAT, iat);
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.esp) = (10, 0, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    let (x, frame) = j.exec(ctx, i);
    let r = &ctx.cpu.regs;
    (flow_key(0, &x.flow), frame, r.eax, r.ebx, x.instrs)
}

#[test]
fn ext_runs_builtins_in_place() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let runs = EXT_RUNS.load(Relaxed);
    // The builtin runs, returns to the call's continuation, and the region goes on to its ret:
    // call, jmp, add, ret.
    let (flow, frame, va, vb, n) = run(&mut ctx, &mut j, i, B77);
    assert_eq!((flow, frame, va, vb, n), ((RET, DONE), 0, 11, 77, 4));
    assert_eq!(ctx.cpu.regs.esp, STACK + 4);
    // The IAT slot is read at run time.
    let (flow, frame, va, vb, _) = run(&mut ctx, &mut j, i, B88);
    assert_eq!((flow, frame, va, vb), ((RET, DONE), 0, 11, 88));
    assert_eq!(EXT_RUNS.load(Relaxed), runs + 2);
}

#[test]
fn ext_declines_guest_code() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let runs = EXT_RUNS.load(Relaxed);
    // Guest code at the IAT's target: the jump leaves from the inline frame, as before.
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, GUEST);
    assert_eq!((flow, frame, va, n), ((JUMP, GUEST), 1, 10, 2));
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(EXT_RUNS.load(Relaxed), runs);
}

#[test]
fn ext_returns_elsewhere() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    // The builtin returned to another address (runtime run_builtin's redirect): the inline
    // call's frame returns there, as `finish` completes it.
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BREDIR);
    assert_eq!((flow, frame, va, n), ((RET, REDIRECT), 1, 10, 2));
}

#[test]
fn ext_stale_code_leaves() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let stale = EXT_STALE.load(Relaxed);
    // The builtin rewrote the caller's code: the region leaves at the continuation, where the
    // interpreter runs the new `add eax, 2`.
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BPATCH);
    assert_eq!((flow, frame, va, n), ((RET, CODE + 5), 1, 10, 2));
    assert_eq!(EXT_STALE.load(Relaxed), stale + 1);
}

#[test]
fn ext_caches_its_lookup() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let lookups = EXT_LOOKUPS.load(Relaxed);
    run(&mut ctx, &mut j, i, B77);
    run(&mut ctx, &mut j, i, B77);
    assert_eq!(EXT_LOOKUPS.load(Relaxed), lookups + 1);
    let (flow, _, va, vb, _) = run(&mut ctx, &mut j, i, B88);
    assert_eq!((flow, va, vb), ((RET, DONE), 11, 88));
    assert_eq!(EXT_LOOKUPS.load(Relaxed), lookups + 2);
}

#[test]
fn ext_no_write_skips_the_check() {
    let _serial = crate::tests_exec::serial();
    let _nw = NoWrite::set(&[B77], false);
    let (mut ctx, mut j, i) = setup();
    let (skips, runs) = (EXT_SKIPS.load(Relaxed), EXT_RUNS.load(Relaxed));
    let (flow, frame, va, vb, n) = run(&mut ctx, &mut j, i, B77);
    assert_eq!((flow, frame, va, vb, n), ((RET, DONE), 0, 11, 77, 4));
    assert_eq!(EXT_SKIPS.load(Relaxed), skips + 1);
    // Not listed: checked.
    run(&mut ctx, &mut j, i, B88);
    assert_eq!(EXT_SKIPS.load(Relaxed), skips + 1);
    assert_eq!(EXT_RUNS.load(Relaxed), runs + 2);
}

/// A builtin listed as writing no guest memory that does write the region's code: the verify
/// switch catches it (counted), and the region leaves for the interpreter to run the new code.
#[test]
fn ext_no_write_that_writes_is_caught() {
    let _serial = crate::tests_exec::serial();
    let _nw = NoWrite::set(&[BPATCH], true);
    let (mut ctx, mut j, i) = setup();
    let bad = EXT_NOWRITE_BAD.load(Relaxed);
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BPATCH);
    assert_eq!((flow, frame, va, n), ((RET, CODE + 5), 1, 10, 2));
    assert_eq!(EXT_NOWRITE_BAD.load(Relaxed), bad + 1);
}

/// A listed builtin that let other guest threads run (which may write code): checked.
#[test]
fn ext_no_write_checks_after_a_yield() {
    let _serial = crate::tests_exec::serial();
    let _nw = NoWrite::set(&[BYPATCH], false);
    let (mut ctx, mut j, i) = setup();
    let (stale, skips) = (EXT_STALE.load(Relaxed), EXT_SKIPS.load(Relaxed));
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BYPATCH);
    assert_eq!((flow, frame, va, n), ((RET, CODE + 5), 1, 10, 2));
    assert_eq!(EXT_STALE.load(Relaxed), stale + 1);
    assert_eq!(EXT_SKIPS.load(Relaxed), skips);
}

/// A listed builtin that ran guest code (which may write code) and patched the caller: checked
/// (reviewer's mutant r1: the skip without `!ran_guest`).
#[test]
fn ext_no_write_checks_after_guest_code() {
    let _serial = crate::tests_exec::serial();
    let _nw = NoWrite::set(&[BCPATCH], false);
    let (mut ctx, mut j, i) = setup();
    let (stale, skips) = (EXT_STALE.load(Relaxed), EXT_SKIPS.load(Relaxed));
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BCPATCH);
    assert_eq!((flow, frame, va, n), ((RET, CODE + 5), 1, 10, 2));
    assert_eq!(EXT_STALE.load(Relaxed), stale + 1);
    assert_eq!(EXT_SKIPS.load(Relaxed), skips);
}

/// A listed builtin whose return slot is in the region's code: the builtin's call writes its
/// marker there, so the code changed and it is checked (reviewer's mutant r2: the skip without
/// the return-slot condition). The region's own push into its code leaves before the push
/// (front.rs, inline calls), so the thunk moves esp there: `mov esp, edx` with edx = CODE + 6,
/// whose bytes (`add eax, CODE + 5`'s immediate) already hold the return address CODE + 5, so
/// the builtin returns into the region as from its call.
#[test]
fn ext_no_write_checks_a_return_slot_in_the_code() {
    let _serial = crate::tests_exec::serial();
    let _nw = NoWrite::set(&[B77], false);
    let (mut ctx, mut j, i) = setup_with((CODE + 5) as i32, true);
    assert_eq!(ctx.memory.read::<u32>(CODE + 6), CODE + 5);
    let (stale, skips) = (EXT_STALE.load(Relaxed), EXT_SKIPS.load(Relaxed));
    ctx.memory.write::<u32>(IAT, B77);
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.esp, r.edx) = (10, 0, STACK, CODE + 6);
    ctx.memory.write::<u32>(STACK, DONE);
    let (x, _) = j.exec(&mut ctx, i);
    assert_ne!(
        ctx.memory.read::<u32>(CODE + 6),
        CODE + 5,
        "the marker is in the code"
    );
    assert_eq!(EXT_STALE.load(Relaxed), stale + 1);
    assert_eq!(EXT_SKIPS.load(Relaxed), skips);
    assert_eq!(
        (flow_key(0, &x.flow), ctx.cpu.regs.eax, ctx.cpu.regs.esp),
        ((RET, CODE + 5), 10, CODE + 10)
    );
}

/// A builtin that ran guest code runs in place once, then its jumps leave the region (cached).
#[test]
fn ext_declines_a_builtin_that_called_back() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let runs = EXT_RUNS.load(Relaxed);
    let (flow, _, _, vb, _) = run(&mut ctx, &mut j, i, BCALLS);
    assert_eq!((flow, vb), ((RET, DONE), 99));
    let (flow, frame, va, _, n) = run(&mut ctx, &mut j, i, BCALLS);
    assert_eq!((flow, frame, va, n), ((JUMP, BCALLS), 1, 10, 2));
    assert_eq!(EXT_RUNS.load(Relaxed), runs + 1);
}

#[test]
fn ext_declines_under_the_difftest() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    let runs = EXT_RUNS.load(Relaxed);
    /// MODE back to what it was, also when an assert fails.
    struct Mode(u32);
    impl Drop for Mode {
        fn drop(&mut self) {
            crate::MODE.store(self.0, Relaxed);
        }
    }
    let _mode = Mode(crate::MODE.swap(2, Relaxed));
    // THESEUS_JIT=2 replays a region in the interpreter and can't undo a builtin: the thunk's
    // jump leaves from the inline frame, as for guest code, and the builtin doesn't run.
    let (flow, frame, va, vb, n) = run(&mut ctx, &mut j, i, B77);
    assert_eq!((flow, frame, va, vb, n), ((JUMP, B77), 1, 10, 0, 2));
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(EXT_RUNS.load(Relaxed), runs);
}

/// A builtin run in place isn't the region: a FAIL it raises (crash.rs) mustn't be tagged with
/// the region and its entry registers. The region is 0 while the builtin runs, and after the run.
#[test]
fn ext_builtin_is_not_the_region() {
    let _serial = crate::tests_exec::serial();
    let (mut ctx, mut j, i) = setup();
    REGION_SEEN.store(u32::MAX, Relaxed);
    let (flow, _, va, vb, _) = run(&mut ctx, &mut j, i, BREGION);
    assert_eq!((flow, va, vb), ((RET, DONE), 11, 77));
    assert_eq!(REGION_SEEN.load(Relaxed), 0);
    assert_eq!(runtime::jit_region::get(), 0);
}

/// `jit_region::enter` sets the region until dropped, then puts back the one before it, also
/// when unwinding.
#[test]
fn jit_region_guard_restores() {
    assert_eq!(runtime::jit_region::get(), 0);
    {
        let _r = runtime::jit_region::enter(0x1000);
        assert_eq!(runtime::jit_region::get(), 0x1000);
        {
            let _h = runtime::jit_region::enter(0);
            assert_eq!(runtime::jit_region::get(), 0);
        }
        assert_eq!(runtime::jit_region::get(), 0x1000);
        let r = std::panic::catch_unwind(|| {
            let _r = runtime::jit_region::enter(0x2000);
            panic!("unwind");
        });
        assert!(r.is_err());
        assert_eq!(runtime::jit_region::get(), 0x1000);
    }
    assert_eq!(runtime::jit_region::get(), 0);
}

/// A fallback that fails (here a divide by zero with no handler, which panics) isn't the
/// region either: the panic hook (where crash.rs writes the FAIL) sees no region, and the
/// region is 0 after the unwind out of `exec`.
#[test]
fn fallback_failure_is_not_the_region() {
    let _serial = crate::tests_exec::serial();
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
    let mut a = CodeAssembler::new(32).unwrap();
    a.xor(edx, edx).unwrap();
    a.div(ecx).unwrap();
    a.add(eax, 1).unwrap();
    a.ret().unwrap();
    for (o, b) in a.assemble(CODE as u64).unwrap().iter().enumerate() {
        ctx.memory.write::<u8>(CODE + o as u32, *b);
    }
    let mut j = Jit::new(&ctx).expect("a state slot");
    j.sync = true;
    j.pending = vec![CODE];
    j.compile_batch(&ctx);
    j.collect(true);
    let Some(&Ent::Done(i)) = j.map.get(&CODE) else {
        panic!("not compiled");
    };
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.esp) = (10, 0, STACK);
    ctx.memory.write::<u32>(STACK, DONE);
    thread_local! {
        static AT_PANIC: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {
        AT_PANIC.with(|c| c.set(Some(runtime::jit_region::get())));
    }));
    let calls = crate::FALLBACK_CALLS.load(Relaxed);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.exec(&mut ctx, i)));
    std::panic::set_hook(prev);
    assert!(r.is_err(), "the divide by zero didn't fail");
    assert!(
        crate::FALLBACK_CALLS.load(Relaxed) > calls,
        "div wasn't a fallback"
    );
    assert_eq!(AT_PANIC.with(|c| c.get()), Some(0));
    assert_eq!(runtime::jit_region::get(), 0);
}
