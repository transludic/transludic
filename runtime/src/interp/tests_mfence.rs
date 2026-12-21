//! mfence with guest threads in parallel (issue 2011). x86 keeps a store in the store buffer
//! while later loads of other addresses go ahead (Intel SDM vol. 3A 9.2.3.4), so in Dekker's
//! handshake (each thread stores its own flag, then reads the other's) both can read 0; mfence
//! between the store and the load rules that out (9.2.3.4's example 9-3 with a fence, and
//! 9.2.2: loads and stores are not reordered with locked instructions or mfence). The
//! interpreter's guest stores are plain host stores, so with parallel threads (atomic_locked)
//! its mfence is a SeqCst fence, as tc's is.

use super::run;
use super::tests::{context, serial};
use crate::Context;
use std::sync::atomic::{AtomicU32, Ordering};

// The flags on cache lines of their own (128 bytes apart, past the adjacent-line prefetch): in
// one line, a thread's store finds the line already local and drains at once, so the
// reordering never shows (0 both-zero rounds in 4M at b00268886).
const X: u32 = 0x30000;
const Y: u32 = 0x30080;
const OUT: u32 = 0xdead_0000;

/// mov dword [mine], 1; mfence (or lfence); mov eax, [other]; ret. The control is lfence, not
/// nops (issue 2645): one interpreter dispatch, as mfence is, so the store gets no more time to
/// drain before the load than it does under a broken mfence (3 nops, three dispatches, gave 0
/// both-zero rounds in 4M in 8 of 8 loaded release runs, where lfence gave 267-2481 in 200k).
/// LFENCE doesn't order an earlier store with a later load: Intel SDM vol. 3A 9.2.2 keeps reads
/// from passing an earlier LFENCE but has no rule keeping LFENCE behind earlier writes, which
/// only locked instructions, MFENCE and serializing instructions get.
fn handshake(mine: u32, other: u32, fence: bool) -> Vec<u8> {
    let mut c = vec![0xc7, 0x05];
    c.extend(mine.to_le_bytes());
    c.extend(1u32.to_le_bytes());
    c.extend([0x0f, 0xae, if fence { 0xf0 } else { 0xe8 }]);
    c.push(0xa1);
    c.extend(other.to_le_bytes());
    c.push(0xc3);
    c
}

/// Guest threads in parallel (atomic_locked) until dropped, so a test that panics part way
/// doesn't leave it set for the tests after it (issue 2647).
struct Parallel;

impl Parallel {
    fn on() -> Parallel {
        crate::interrupt::set_atomic_locked(true);
        Parallel
    }
}

impl Drop for Parallel {
    fn drop(&mut self) {
        crate::interrupt::set_atomic_locked(false);
    }
}

fn call(ctx: &mut Context, at: u32, esp: u32) -> u32 {
    ctx.cpu.regs.esp = esp;
    ctx.push32(OUT);
    assert_eq!(run(ctx, at), OUT);
    ctx.cpu.regs.eax
}

/// Both threads arrive, then go on together: the later arrival's add lets both out, so they
/// start a round within about one cache-line transfer of each other.
fn meet(at: &AtomicU32, r: u32) {
    at.fetch_add(1, Ordering::AcqRel);
    while at.load(Ordering::Acquire) < 2 * r {
        std::hint::spin_loop();
    }
}

/// Rounds of the handshake on two host threads sharing guest memory: how many rounds both
/// threads read 0. Each thread clears the other's flag before a round, so its own store has to
/// fetch the line from the other core and waits in the store buffer while its load goes ahead
/// (with the line it cleared itself, a store would drain at once). The two start together
/// (meet) and both finish a round before either clears for the next.
fn both_zero(fence: bool, rounds: u32) -> u32 {
    let a_at = 0x10000u32;
    let b_at = 0x10040u32;
    let mut ctx = context(&handshake(X, Y, fence));
    let b_code = handshake(Y, X, fence);
    ctx.memory[b_at..][..b_code.len()].copy_from_slice(&b_code);
    let mut ctx_b = Context::new(
        crate::CPU::default(),
        0,
        0,
        ctx.memory.unsafe_clone(),
        super::tests::BLOCKS,
        super::tests::FUNCS,
    );
    let start = AtomicU32::new(0);
    let end = AtomicU32::new(0);
    let read_b = AtomicU32::new(0);
    let mut both = 0;
    std::thread::scope(|s| {
        s.spawn(|| {
            for r in 1..=rounds {
                ctx_b.memory.write::<u32>(X, 0);
                meet(&start, r);
                read_b.store(call(&mut ctx_b, b_at, 0x70000), Ordering::Relaxed);
                meet(&end, r);
            }
        });
        for r in 1..=rounds {
            ctx.memory.write::<u32>(Y, 0);
            meet(&start, r);
            let a = call(&mut ctx, a_at, 0x80000);
            meet(&end, r);
            if a == 0 && read_b.load(Ordering::Relaxed) == 0 {
                both += 1;
            }
        }
    });
    both
}

/// The deterministic half (issues 2439, 2440, 2646): the host fences a call runs, by ordering.
/// With threads in parallel a guest mfence runs one SeqCst fence, lfence none, and with turns
/// (nothing runs between a thread's store and its load) mfence runs none. Those counts are this
/// implementation's design; the SDM asks only that mfence be a full store-load barrier, which
/// one SeqCst fence is and the absence of one, with parallel threads and plain host stores,
/// isn't. The orderings are recorded as the fence's own argument (interp_isa's
/// host_fence_order), so a weaker ordering fails here on any host, in debug and release; a
/// deleted fence call or a compiler-only fence that keeps the recorded SeqCst fails only the
/// release litmus below. The record is this thread's own, read around single calls.
#[test]
fn mfence_is_a_seqcst_fence_when_parallel() {
    use std::sync::atomic::Ordering::SeqCst;
    let _serial = serial();
    let fences = |ctx: &mut Context| {
        super::isa::HOST_FENCES.with(|f| f.borrow_mut().clear());
        call(ctx, 0x10000, 0x80000);
        super::isa::HOST_FENCES.with(|f| f.take())
    };
    let mut mfence = context(&handshake(X, Y, true));
    let mut lfence = context(&handshake(X, Y, false));
    let parallel = Parallel::on();
    let in_parallel = (fences(&mut mfence), fences(&mut lfence));
    drop(parallel);
    let with_turns = fences(&mut mfence);
    assert_eq!(
        (in_parallel, with_turns),
        ((vec![SeqCst], vec![]), vec![]),
        "host fence orderings per call: (mfence, lfence) in parallel, mfence with turns"
    );
}

// Release only (issue 2321). A debug interpreter runs so many host instructions between the
// guest store and the guest load that the store has drained before the load: 0 unfenced
// both-zero rounds in 4M in all 6 debug runs (interp and interp,x64), against 12, 2 and 468 in
// release (par3 mfdebug, 2026-12-20). SDM 9.2.3.4 allows the reordering but never promises it,
// so debug can't open the window. branch_gates' step 2c runs this in release for every branch
// touching runtime/ or win32/pe-interp; merge-fixes' debug `-p runtime --features interp` skips it.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "debug interp too slow to open the store-buffer window; release gate 2c runs it (issue 2321)"
)]
fn mfence_orders_store_before_load_in_parallel() {
    let _serial = serial();
    let _parallel = Parallel::on();
    // Batches of the handshake with lfence (the control) and with mfence, taken in turns so both
    // see the same host, until the control shows the store buffer: both threads read 0 in some
    // rounds. That shows the harness can tell a fence from none (a no-op mfence would pass), so
    // the run needs it and fails without it (issue 2645). One batch usually does it: 267-2481
    // both-zero rounds in the first 200k at load 51, 81 for a no-op mfence at load 28-35.
    let started = std::time::Instant::now();
    let (mut plain, mut fenced, mut batches) = (0, 0, 0);
    while plain == 0 && batches < 40 && started.elapsed() < std::time::Duration::from_secs(60) {
        plain += both_zero(false, 200_000);
        fenced += both_zero(true, 200_000);
        batches += 1;
    }
    eprintln!(
        "dekker: both read 0 in {plain} rounds with lfence, {fenced} with mfence ({batches} batches of 200k each)"
    );
    assert_eq!(
        fenced, 0,
        "mfence let a load pass an earlier store ({plain} with lfence)"
    );
    assert!(
        plain > 0,
        "lfence never let a load pass an earlier store in {batches} batches of 200k rounds, so \
         this run can't tell a fence from none"
    );
}
