//! Interrupts: running something on the program's thread between two of its instructions, as a
//! thread of its own would (timer callbacks while the program busy-waits on what they update).
//!
//! The bound on nested translated calls doubles as the request. Every translated function
//! compares the depth with `max_depth()` on entry (see Context::depth and tc's gen_wrapper);
//! `request` sets the bound to 0 from outside the program's thread (natively a host thread, on
//! the web the page through shared memory), so the program's next call unwinds to the
//! trampoline, which restores the bound and runs the handler before continuing. Code that makes
//! no calls isn't interrupted.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::Context;

/// The current bound on nested translated calls: the configured one (`LIMIT`), or 0 while an
/// interrupt is requested.
pub static MAX_DEPTH: AtomicU32 = AtomicU32::new(u32::MAX);
static LIMIT: AtomicU32 = AtomicU32::new(u32::MAX);
static HANDLER: OnceLock<fn(&mut Context)> = OnceLock::new();

/// The bound translated calls compare their depth with (read at every call).
#[inline(always)]
pub fn max_depth() -> u32 {
    // On the web the page writes it: a plain load of shared memory (an atomic load is a
    // stronger, costlier instruction on some engines, and nothing else is synchronized by it).
    #[cfg(target_family = "wasm")]
    return unsafe { MAX_DEPTH.as_ptr().read_volatile() };
    #[cfg(not(target_family = "wasm"))]
    MAX_DEPTH.load(Ordering::Relaxed)
}

pub fn set_max_depth(limit: u32) {
    LIMIT.store(limit, Ordering::Relaxed);
    MAX_DEPTH.store(limit, Ordering::Relaxed);
}

/// What runs on an interrupt (winapi: due timer callbacks).
pub fn set_handler(f: fn(&mut Context)) {
    let _ = HANDLER.set(f);
}

/// Request an interrupt (from any thread).
pub fn request() {
    MAX_DEPTH.store(0, Ordering::Relaxed);
}

/// At the trampoline: serve a pending interrupt.
#[inline]
pub fn serve(ctx: &mut Context) {
    if max_depth() != 0 {
        return;
    }
    MAX_DEPTH.store(LIMIT.load(Ordering::Relaxed), Ordering::Relaxed);
    if let Some(f) = HANDLER.get() {
        f(ctx);
    }
}

static SPIN_HOOK: OnceLock<fn()> = OnceLock::new();

/// What a spin-wait runs each time round (winapi: hand the turn to a thread waiting for it).
pub fn set_spin_hook(f: fn()) {
    let _ = SPIN_HOOK.set(f);
}

/// Called by translated spin-wait loops (tc: a loop that only reads, waiting for another thread
/// to change what it reads), as a CPU's PAUSE.
#[inline]
pub fn spin_wait() {
    if let Some(f) = SPIN_HOOK.get() {
        f();
    }
}
