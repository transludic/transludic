//! The code epoch: a count that moves on wherever guest memory may have been written by
//! anything other than a store of JIT code the JIT checks itself (deusex-web issue 2419). The
//! JIT (pe-interp jit) compares a region's code with guest memory when the region is entered;
//! a region compared at the current epoch needn't be compared again, as nothing has written
//! guest memory since but code that the JIT watches (its own stores, its fallbacks).
//!
//! What moves it (each a `Site`, counted when stats are on):
//! - an interpreted block (interp.rs `body_from`), before it runs;
//! - a builtin (`Context::call_builtin`), once it has returned (or unwound);
//! - host code entering the guest (`Context::cpu_loop`, `call_x64`): a loader's or a builtin's
//!   writes before a callback, an entry point or a thread's start;
//! - the interrupt and turn hooks (interrupt.rs: `serve`, `spin_wait`, `quantum_end`, the
//!   safepoint), after they run: another thread ran meanwhile;
//! - the JIT's own sites (lib.rs): a fallback that wrote memory, a JIT store into a code page,
//!   a return address pushed onto a code page.
//!
//! Another guest thread's writes move it on that thread's sites, and in turn mode it runs only
//! at the hand-overs above. A host thread's write the guest learns of through a builtin (a
//! wait) is covered by that builtin's return. A host thread that wrote code the guest then ran
//! with no builtin between would be missed; none does (winapi, December 2026): file I/O, with
//! an OVERLAPPED too, completes inside the call (kernel32 apc.rs); the dsound mixer only reads
//! the buffers; d3d9's command-stream thread writes guest memory only for read-backs the calling
//! builtin waits for (d3d9 cs.rs `call`); a child process's xproc reader only maps and unmaps
//! memory (VM_ALLOC, VM_FREE) for its parent's VirtualAllocEx/VirtualFreeEx. With translated
//! code (whose stores move nothing) the JIT doesn't use it.
//!
//! With threads in parallel (THESEUS_THREADS=parallel, `interrupt::atomic_locked`) the JIT
//! doesn't use it either, and it doesn't move: nothing reads it, and an atomic add per
//! interpreted block on the one cache line every thread writes would bounce that line between
//! the cores. atomic_locked is set once, at load (winapi gil.rs `install`, from `start` before
//! the entry point, so before any guest code and any JIT), and never cleared, but tests turn it
//! on and off: so a change of it moves the epoch (`moved`), and the JIT checks every entry while
//! it is on (theseus-jit `entry_code_ok`), with nothing recorded that a suppressed bump could
//! leave matching.
//!
//! Until something reads it (`get`) it doesn't move either: a program of translated code only,
//! which has no JIT, would pay a locked add at every builtin's return for a count nobody
//! compares (nor is such a bump counted: `counts` are of the moves since the first `get`). Why
//! no reader misses a change it saw before:
//! - A reader records an epoch only after a `get`, and the first `get` turns the bumps on
//!   before it loads the count, so no recorded value is older than a bump that was left out.
//! - Every bump is made by a guest thread (the list above; no host thread bumps). With turns, a
//!   guest thread that is between a write and its bump while another thread reads for the first
//!   time has handed the turn over inside its builtin (a wait). The hand-over orders the two
//!   threads both ways: the reader's comparison of the code, which follows its `get`
//!   (theseus-jit `entry_code_ok`: "the epoch first"), sees the write; and the writer, back
//!   with the turn, sees the bumps turned on and moves the epoch at its builtin's return, so
//!   the reader compares once more, as it did before.
//! - In parallel the epoch isn't used (above), and a change of mode always moves it.
//!
//! What this would not cover is a writer running beside the first reader with no hand-over
//! between them (its check of "has anyone read" could pass its own buffered write): a host
//! thread writing code, which nothing above covers either. So with turns, a bump must come
//! from the thread that holds the guest turn: a bump made beside the very first `get` by any
//! other thread (a builtin, `cpu_loop` or a turn hook called without the turn) would be
//! missed for good. Before the bumps waited for a reader that was safe; no test can show it.
//!
//! The JIT reads the epoch only where it skips work by it: at an entry check with `elide`
//! on, and for a store with chain helpers (theseus-jit `exec_chain`, `stop_chain`, `prepare`).
//! A JIT beside translated functions, under the difftest or with THESEUS_JIT_CODE_EPOCH=0
//! reads nothing, and the bumps stay off.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};

static EPOCH: AtomicU64 = AtomicU64::new(1);
static COUNT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Something has read the epoch (`get`): from then on the bumps move it. Never cleared.
static READ: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What moved the epoch (`counts`).
#[derive(Clone, Copy, Debug)]
#[repr(usize)]
pub enum Site {
    Interp,
    Builtin,
    Enter,
    Turn,
    JitFallback,
    JitStore,
    JitPush,
}

impl Site {
    /// Every site, in `SITES`' order.
    pub const ALL: [Site; SITES.len()] = [
        Site::Interp,
        Site::Builtin,
        Site::Enter,
        Site::Turn,
        Site::JitFallback,
        Site::JitStore,
        Site::JitPush,
    ];
}

const _: () = {
    let mut i = 0;
    while i < Site::ALL.len() {
        assert!(Site::ALL[i] as usize == i);
        i += 1;
    }
};

pub const SITES: [&str; 7] = [
    "interp",
    "builtin",
    "enter",
    "turn",
    "jit_fallback",
    "jit_store",
    "jit_push",
];

static BY: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The current epoch. The first call turns the bumps on (the module's note).
#[inline(always)]
pub fn get() -> u64 {
    if !READ.load(Relaxed) {
        first_read();
    }
    EPOCH.load(Acquire)
}

#[cold]
#[inline(never)]
fn first_read() {
    READ.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether the bumps move the epoch yet (tests).
#[cfg(all(test, feature = "interp"))]
pub(crate) fn read() -> bool {
    READ.load(Relaxed)
}

/// The count itself, without turning the bumps on (tests).
#[cfg(all(test, feature = "interp"))]
pub(crate) fn raw() -> u64 {
    EPOCH.load(Acquire)
}

/// Guest memory may have changed (`site`). An atomic add (Release, `get` Acquire): bumps on
/// two threads at once (test threads, and guest threads around a change of the parallel mode;
/// with turns one guest thread runs at a time, and no host thread bumps: the module's note)
/// neither lose one nor move the epoch back to a value a region recorded, and a check that
/// reads the bumped epoch sees the writes made before the bump. Nothing moves, and nothing is
/// counted, before the first `get`.
#[inline(always)]
pub fn bump(site: Site) {
    if !READ.load(Relaxed) || crate::interrupt::atomic_locked() {
        return;
    }
    EPOCH.fetch_add(1, Release);
    if COUNT.load(Relaxed) {
        BY[site as usize].fetch_add(1, Relaxed);
    }
}

/// Move the epoch whatever the threads do: `interrupt::set_atomic_locked`, at a change.
pub(crate) fn moved() {
    EPOCH.fetch_add(1, Release);
}

/// Count the bumps that move the epoch, by site, from now on (the JIT's stats).
pub fn count(on: bool) {
    COUNT.store(on, Relaxed);
}

/// The bumps that moved the epoch, by site (`SITES`), while counted: none before the first
/// `get`, which a JIT that skips code checks by the epoch makes at its first entry check.
pub fn counts() -> [u64; 7] {
    std::array::from_fn(|i| BY[i].load(Relaxed))
}

/// Moves the epoch when it drops (also on an unwind).
pub struct BumpOnDrop(pub Site);

impl Drop for BumpOnDrop {
    #[inline(always)]
    fn drop(&mut self) {
        bump(self.0);
    }
}
