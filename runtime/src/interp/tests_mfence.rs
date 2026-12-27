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

/// How long a thread waits in meet for the other before the test fails (issue 2669): a partner
/// that panicked or stopped never arrives, and an unbounded spin then ran on to gate 2c's
/// 1800 s timeout. Two minutes is far past any one round, even descheduled at load 56. It and
/// the litmus's limits are wall-clock (issue 2675), so a run frozen for longer than that (a
/// cgroup freeze of its slice, not a move to E-cores) fails here or ends its batch early;
/// gate 2c's dxbulk jobs aren't frozen by quiet.sh, which freezes only other dxsmoke units.
const MEET_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Both threads arrive, then go on together: the later arrival's add lets both out, so they
/// start a round within about one cache-line transfer of each other. The clock is read once
/// every 64k spins, so a normal meet never reads it.
fn meet(at: &AtomicU32, r: u32) {
    at.fetch_add(1, Ordering::AcqRel);
    let mut spins = 0u32;
    let mut since = None;
    while at.load(Ordering::Acquire) < 2 * r {
        std::hint::spin_loop();
        spins = spins.wrapping_add(1);
        if spins & 0xffff == 0 {
            let since = *since.get_or_insert_with(std::time::Instant::now);
            assert!(
                since.elapsed() < MEET_LIMIT,
                "the other handshake thread didn't reach round {r} in {MEET_LIMIT:?}"
            );
        }
    }
}

/// Rounds of the handshake on two host threads sharing guest memory: how many rounds both
/// threads read 0. Each thread clears the other's flag before a round, so its own store has to
/// fetch the line from the other core and waits in the store buffer while its load goes ahead
/// (with the line it cleared itself, a store would drain at once). The two start together
/// (meet) and both finish a round before either clears for the next. After `limit` the batch
/// ends early (issue 2669: one slow batch at load 56, pinned, took over 150 s): the main thread
/// checks the clock every 1024 rounds, after its call so the store-load window is untouched,
/// and raises `stop` before its end meet, which the other thread reads after the same meet,
/// so both leave after the same round.
fn both_zero(fence: bool, rounds: u32, limit: std::time::Duration) -> u32 {
    let began = std::time::Instant::now();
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
        crate::CodeMap::made(super::tests::BLOCKS),
        crate::CodeMap::made(super::tests::FUNCS),
    );
    let start = AtomicU32::new(0);
    let end = AtomicU32::new(0);
    let read_b = AtomicU32::new(0);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut both = 0;
    std::thread::scope(|s| {
        s.spawn(|| {
            for r in 1..=rounds {
                ctx_b.memory.write::<u32>(X, 0);
                meet(&start, r);
                read_b.store(call(&mut ctx_b, b_at, 0x70000), Ordering::Relaxed);
                meet(&end, r);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
        });
        for r in 1..=rounds {
            ctx.memory.write::<u32>(Y, 0);
            meet(&start, r);
            let a = call(&mut ctx, a_at, 0x80000);
            let last = r % 1024 == 0 && began.elapsed() >= limit;
            if last {
                stop.store(true, Ordering::Relaxed);
            }
            meet(&end, r);
            if a == 0 && read_b.load(Ordering::Relaxed) == 0 {
                both += 1;
            }
            if last {
                break;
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
/// isn't. The orderings are noted by interp_isa's host_fence, which runs the fence too, so an
/// arm that drops the fence or weakens its ordering fails here on any host, in debug and
/// release. Mutants inside host_fence that note a fence without running it (deleted, a
/// compiler-only fence, a weaker ordering) pass here and fail only the release litmus below;
/// a delay in its place (compiler fence plus PAUSE) fails the litmus in most runs, not all
/// (issues 2669, 2675). The record is this thread's own, switched on around single calls.
#[test]
fn mfence_is_a_seqcst_fence_when_parallel() {
    use std::sync::atomic::Ordering::SeqCst;
    let _serial = serial();
    let fences = |ctx: &mut Context| {
        super::isa::HOST_FENCES.with(|f| *f.borrow_mut() = Some(Vec::new()));
        call(ctx, 0x10000, 0x80000);
        super::isa::HOST_FENCES
            .with(|f| f.take())
            .unwrap_or_default()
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
    // While time and MAX_BATCHES allow, the run goes on to CONTROL_FLOOR control rounds (issue
    // 2669): broken fences that still cost something showed 1-9 both-zero rounds against 4-230
    // for the control, so a run stopping at the first control hit could pass one. The floor only
    // buys power; the run needs one control round, so a quiet host (1-914 a batch) that reaches
    // a cap still passes on what it saw, and the dekker line says the floor wasn't reached
    // (issue 2675). MAX_BATCHES is 200, not 40: a loaded pair takes about 0.1-0.15 s, and 40
    // ended low-rate runs after 5.5 s with 65 control rounds. Each batch stops at BATCH_LIMIT (issue 2669: one
    // batch at load 56, pinned, ran past 150 s), so the whole run is bounded at about 2 minutes.
    const CONTROL_FLOOR: u32 = 100;
    const RUN_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
    const BATCH_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
    const MAX_BATCHES: u32 = 200;
    let started = std::time::Instant::now();
    let (mut plain, mut fenced, mut batches) = (0, 0, 0);
    let mut slowest = std::time::Duration::ZERO;
    while plain < CONTROL_FLOOR && batches < MAX_BATCHES && started.elapsed() < RUN_LIMIT {
        let batch = std::time::Instant::now();
        plain += both_zero(false, 200_000, BATCH_LIMIT);
        fenced += both_zero(true, 200_000, BATCH_LIMIT);
        slowest = slowest.max(batch.elapsed());
        batches += 1;
    }
    let floor = if plain < CONTROL_FLOOR {
        format!(", control floor {CONTROL_FLOOR} not reached")
    } else {
        String::new()
    };
    eprintln!(
        "dekker: both read 0 in {plain} rounds with lfence, {fenced} with mfence ({batches} \
         batches of up to 200k each, slowest pair {slowest:.1?}, {:.1?} in all{floor})",
        started.elapsed()
    );
    assert_eq!(
        fenced, 0,
        "mfence let a load pass an earlier store ({plain} with lfence)"
    );
    assert!(
        plain > 0,
        "lfence never let a load pass an earlier store in {batches} batches of up to 200k rounds, \
         so this run can't tell a fence from none"
    );
}
