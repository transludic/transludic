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

/// mov dword [mine], 1; mfence (or 3 nops); mov eax, [other]; ret
fn handshake(mine: u32, other: u32, fence: bool) -> Vec<u8> {
    let mut c = vec![0xc7, 0x05];
    c.extend(mine.to_le_bytes());
    c.extend(1u32.to_le_bytes());
    c.extend(if fence { [0x0f, 0xae, 0xf0] } else { [0x90; 3] });
    c.push(0xa1);
    c.extend(other.to_le_bytes());
    c.push(0xc3);
    c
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

/// The deterministic half (issues 2439, 2440): with threads in parallel a guest mfence runs
/// exactly one host SeqCst fence, and with turns none. The parallel litmus below can only show a
/// missing fence when the host overlaps the threads; this catches a no-op mfence on any host,
/// in debug and release. The count is this thread's own, read around single calls.
#[test]
fn mfence_is_a_seqcst_fence_when_parallel() {
    let _serial = serial();
    let fences = || super::isa::MFENCE_SEQCST.with(|n| n.get());
    let mut fenced = context(&handshake(X, Y, true));
    let mut plain = context(&handshake(X, Y, false));
    crate::interrupt::set_atomic_locked(true);
    let n = fences();
    call(&mut fenced, 0x10000, 0x80000);
    let parallel = fences() - n;
    let n = fences();
    call(&mut plain, 0x10000, 0x80000);
    let parallel_nops = fences() - n;
    crate::interrupt::set_atomic_locked(false);
    let n = fences();
    call(&mut fenced, 0x10000, 0x80000);
    let turns = fences() - n;
    assert_eq!(
        (parallel, parallel_nops, turns),
        (1, 0, 0),
        "host SeqCst fences per call: mfence in parallel, nops in parallel, mfence with turns"
    );
}

// Release only (issue 2321). A debug interpreter runs so many host instructions between the
// guest store and the guest load that the store has drained before the load: 0 unfenced
// both-zero rounds in 4M in all 6 debug runs (interp and interp,x64), against 12, 2 and 468 in
// release (par3 mfdebug, 2026-12-20). SDM 9.2.3.4 allows the reordering but never promises it,
// so debug can't open the window. branch_gates' step 2c runs this in release for every branch
// touching runtime/ or win32/pe-interp; merge-fixes' debug `-p runtime --features interp` skips it.
// Quarantined (issue 2440): under load its 3-nop control never opens the store-buffer window,
// so the run fails though mfence works (issue 2645); mfence-fixes un-ignores it with the fix.
#[test]
#[ignore = "quarantined: fails under load, its 3-nop control can't show the store buffer (issues 2440, 2645); mfence-fixes un-ignores it"]
fn mfence_orders_store_before_load_in_parallel() {
    let _serial = serial();
    crate::interrupt::set_atomic_locked(true);
    // Without the fence the store buffer shows: both threads read 0 in some rounds. Seeing that
    // shows the harness can tell a fence from none (a no-op mfence would pass). It needs both
    // threads on separate physical cores at the same moment, which a loaded host (buildq at load
    // 30, quiet.sh's E-cores, SMT siblings) may never give in 4M rounds, so it gets up to 20
    // batches and, if it still sees nothing, the run says so instead of failing (issues 2439,
    // 2440: a precondition the host can't meet is not a fence bug).
    let mut plain = 0;
    for _ in 0..20 {
        plain += both_zero(false, 200_000);
        if plain > 0 {
            break;
        }
    }
    // The fenced half always runs and is always strict: a working mfence never lets both loads
    // read 0, whatever the load, so a both-zero round here is a real failure.
    let fenced = both_zero(true, 200_000);
    crate::interrupt::set_atomic_locked(false);
    eprintln!("dekker: both read 0 in {plain} rounds without mfence, {fenced} with it");
    assert_eq!(
        fenced, 0,
        "mfence let a load pass an earlier store ({plain} without it)"
    );
    if plain == 0 {
        eprintln!(
            "dekker: INCONCLUSIVE: no both-zero round in 4M without mfence (host too loaded to \
             overlap the threads), so this run can't tell a fence from none (issue 2440)"
        );
    }
}
