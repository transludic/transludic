//! The two symbols tc's IR names at a loop barrier (jit ir::Op::Barrier; deusex-web issue 2734):
//! `tcir_safepoint_requests`, the word kernel32 counts its suspended threads in, and
//! `tcir_safepoint`, which does what Rust mode's `loop_barrier()` does while the word isn't 0.

use std::sync::atomic::{AtomicU32, Ordering};

unsafe extern "C" {
    /// As the IR declares it (`@tcir_safepoint_requests = external hidden global i32`).
    static tcir_safepoint_requests: AtomicU32;
}

static CALLS: AtomicU32 = AtomicU32::new(0);

/// The hook is process-wide and set once (winapi's gil::install): this test is its only setter
/// in this crate's tests.
#[test]
fn the_ir_barrier_reads_kernel32s_word_and_runs_its_hook() {
    // One word: a request kernel32 raises is the one the IR's load sees.
    assert!(std::ptr::eq(
        unsafe { &tcir_safepoint_requests },
        &crate::interrupt::SAFEPOINT_REQUESTS
    ));
    assert_eq!(std::mem::size_of::<AtomicU32>(), 4);
    // No hook yet (turn mode never installs one): the call returns.
    crate::tcir::tcir_safepoint();
    assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    crate::interrupt::set_safepoint_hook(|| {
        CALLS.fetch_add(1, Ordering::SeqCst);
    });
    // Rust mode's barrier and the IR's call reach the same hook, once each; with no request
    // pending Rust mode's doesn't (the IR's test of the word is in its own text).
    crate::tcir::tcir_safepoint();
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    crate::interrupt::loop_barrier();
    assert_eq!(CALLS.load(Ordering::SeqCst), 1);
}
