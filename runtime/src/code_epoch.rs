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
//! at the hand-overs above. Host threads that write guest memory by themselves (I/O
//! completion, audio) write data the guest learns of through a builtin, which moves it once it
//! returns. With threads in parallel (THESEUS_THREADS=parallel, `interrupt::atomic_locked`), or
//! with translated code (whose stores move nothing), the JIT doesn't use it.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;

static EPOCH: AtomicU64 = AtomicU64::new(1);
static COUNT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// The current epoch.
#[inline(always)]
pub fn get() -> u64 {
    EPOCH.load(Relaxed)
}

/// Guest memory may have changed (`site`). Not an atomic add: in turn mode one guest thread
/// runs at a time, and the hand-over orders the threads' accesses.
#[inline(always)]
pub fn bump(site: Site) {
    EPOCH.store(EPOCH.load(Relaxed).wrapping_add(1), Relaxed);
    if COUNT.load(Relaxed) {
        BY[site as usize].fetch_add(1, Relaxed);
    }
}

/// Count the bumps by site from now on (the JIT's stats).
pub fn count(on: bool) {
    COUNT.store(on, Relaxed);
}

/// The bumps by site (`SITES`) while counted.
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
