//! Interrupts: running something on the program's thread between two of its instructions, as a
//! thread of its own would (timer callbacks while the program busy-waits on what they update).
//!
//! The bound on nested translated calls doubles as the request. Every translated function
//! compares the depth with `max_depth()` on entry (see Context::depth and tc's gen_wrapper);
//! `request` sets the bound to 0 from outside the program's thread (natively a host thread, on
//! the web the page through shared memory), so the program's next call unwinds to the
//! trampoline, which restores the bound and runs the handler before continuing. A builtin called
//! through a pointer (Context::run_builtin) runs the handler itself and unwinds nothing. Code
//! that makes no calls isn't interrupted.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::Context;

/// The value of a word another thread may write, for code that reads it all the time (a call, a
/// loop head, an x87 operation): a relaxed load.
///
/// On wasm a plain load, which reads an aligned word whole there too: wasm has no relaxed atomic,
/// and Safari compiles its atomic load as an atomic add of 0. Nothing else is synchronized by any
/// of these words. Volatile, so that LLVM keeps the load where it is written; but Safari may still
/// move a plain load out of a loop that neither stores nor calls, so each use says why that does
/// no harm or can't happen. tc's IR reads them the same way (jit llvm.rs shared_load).
macro_rules! polled {
    ($word:expr) => {{
        #[cfg(target_family = "wasm")]
        // SAFETY: the word is a static atomic's, so valid and aligned; a race with a store gives
        // the old or the new value.
        let value = unsafe { $word.as_ptr().read_volatile() };
        #[cfg(not(target_family = "wasm"))]
        let value = $word.load(std::sync::atomic::Ordering::Relaxed);
        value
    }};
}
pub(crate) use polled;

/// The current bound on nested translated calls: the configured one (`LIMIT`), or 0 while an
/// interrupt is requested.
#[unsafe(export_name = "tcir_max_depth")]
pub static MAX_DEPTH: AtomicU32 = AtomicU32::new(u32::MAX);
static LIMIT: AtomicU32 = AtomicU32::new(u32::MAX);
static HANDLER: OnceLock<fn(&mut Context)> = OnceLock::new();

/// The bound translated calls compare their depth with (read at every call).
#[inline(always)]
pub fn max_depth() -> u32 {
    // Read before a call. Read once for a loop whose calls were all inlined, it would only make
    // an interrupt wait for the loop's end.
    polled!(MAX_DEPTH)
}

pub fn set_max_depth(limit: u32) {
    LIMIT.store(limit, Ordering::Relaxed);
    MAX_DEPTH.store(limit, Ordering::Relaxed);
}

/// The largest frame of the program's translated functions, in what the target's calls nest
/// on: on the web, a function's locals and parameters. Each module's build measures its own
/// (tc's build.rs: tcir_build.rs `frame`) and its init notes it here; 0 while no module did
/// (Rust mode, and native builds, which measure none yet). winapi's program::max_call_depth
/// turns the largest into the bound on nested calls (issue 3001: the web's fixed bound let a
/// function with 441 locals overflow a Safari worker's stack 50 levels deep).
static FRAME: AtomicU32 = AtomicU32::new(0);

/// What a module's build measured: its `TCIR_FRAME`, a decimal number (0 for a module whose
/// build measured none). Anything else there is a broken build: a panic, at compile time where
/// the generated code evaluates it.
pub const fn frame_of(measured: Option<&str>) -> u32 {
    let Some(s) = measured else { return 0 };
    let (s, mut n, mut i) = (s.as_bytes(), 0u32, 0);
    assert!(!s.is_empty(), "TCIR_FRAME is empty");
    while i < s.len() {
        assert!(s[i].is_ascii_digit(), "TCIR_FRAME isn't a number");
        n = n.saturating_mul(10).saturating_add((s[i] - b'0') as u32);
        i += 1;
    }
    n
}

/// Generated init of a module: its largest frame (see FRAME).
pub fn note_frame(frame: u32) {
    FRAME.fetch_max(frame, Ordering::Relaxed);
}

/// The largest frame the modules loaded so far noted (see FRAME).
pub fn frame() -> u32 {
    FRAME.load(Ordering::Relaxed)
}

/// What runs on an interrupt (winapi: due timer callbacks).
pub fn set_handler(f: fn(&mut Context)) {
    let _ = HANDLER.set(f);
}

/// Request an interrupt (from any thread).
pub fn request() {
    MAX_DEPTH.store(0, Ordering::Relaxed);
}

/// Request an interrupt once the function the trampoline is entering now returns (from a
/// handler run by `serve`: a plain `request` there would refuse that very function's entry, and
/// the trampoline would serve again at the same place). Context::enter_func takes it.
pub fn request_after_return() {
    AFTER_RETURN.store(true, Ordering::Relaxed);
}

/// Taken by Context::enter_func when the function it entered has returned.
#[inline(always)]
pub(crate) fn take_after_return() -> bool {
    // In the usual case no handler requested a deferred interrupt.
    // Keep a single atomic consumer when two trampolines see a request.
    AFTER_RETURN.load(Ordering::Relaxed) && AFTER_RETURN.swap(false, Ordering::Relaxed)
}

/// A deferred request is waiting for the trampoline (`request_after_return`). tc's compiled
/// code reads it by name where a chunk of a split function is about to jump into a sibling
/// chunk (theseus-jit llvm_chunk.rs): while it is set the chunk returns to the trampoline, as
/// it does while an interrupt is requested.
#[unsafe(export_name = "tcir_after_return")]
pub static AFTER_RETURN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// At the trampoline, or before a builtin (Context::run_builtin): serve a pending interrupt.
#[inline]
pub fn serve(ctx: &mut Context) {
    if max_depth() != 0 {
        return;
    }
    serve_requested(ctx);
}

#[cold]
#[inline(never)]
fn serve_requested(ctx: &mut Context) {
    MAX_DEPTH.store(LIMIT.load(Ordering::Relaxed), Ordering::Relaxed);
    if PREEMPT.swap(false, Ordering::Relaxed) {
        if let Some(f) = PREEMPT_HOOK.get() {
            f(ctx);
        }
    }
    if let Some(f) = HANDLER.get() {
        f(ctx);
    }
    crate::code_epoch::bump(crate::code_epoch::Site::Turn);
}

static PREEMPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PREEMPT_HOOK: OnceLock<fn(&mut Context)> = OnceLock::new();

/// What a preemption runs (winapi bot.rs: advance the virtual clock, hand the turn over).
pub fn set_preempt_hook(f: fn(&mut Context)) {
    let _ = PREEMPT_HOOK.set(f);
}

/// Request a preemption: the preempt hook runs at the program's next call, as an interrupt.
pub fn preempt() {
    PREEMPT.store(true, Ordering::Relaxed);
    request();
}

static PREEMPT_NOW: OnceLock<fn()> = OnceLock::new();

/// What a quantum's end runs at once, between two guest blocks (coverage.rs cov_tick, on the
/// program's own thread): winapi bot.rs hands the turn over there. Waiting for the program's
/// next call (`preempt`) isn't enough: a loop that makes no calls, spinning on a flag another
/// thread sets, would never let that thread run.
pub fn set_preempt_now(f: fn()) {
    let _ = PREEMPT_NOW.set(f);
}

/// A quantum ended (coverage.rs): the preempt-now hook if set, else a preemption at the next call.
pub fn quantum_end() {
    match PREEMPT_NOW.get() {
        Some(f) => f(),
        None => preempt(),
    }
    crate::code_epoch::bump(crate::code_epoch::Site::Turn);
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
        if SPIN_DEFER.with(|d| d.get()) != SpinDefer::Off {
            SPIN_DEFER.with(|d| d.set(SpinDefer::Pending));
            return;
        }
        f();
        crate::code_epoch::bump(crate::code_epoch::Site::Turn);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpinDefer {
    Off,
    /// Spin waits are held back on this thread.
    On,
    /// ... and at least one was.
    Pending,
}

thread_local! {
    static SPIN_DEFER: std::cell::Cell<SpinDefer> = const { std::cell::Cell::new(SpinDefer::Off) };
}

/// Hold this thread's spin waits back until the guard drops, which then runs the hook once if
/// any came. The JIT's difftest (THESEUS_JIT=2) runs a region, undoes it and replays it in the
/// interpreter: a spin wait in either (a `pause`, every SPIN_EVERY back edges) could hand the
/// turn to another thread, whose writes the comparison would take for the JIT's (deusex-web
/// issues 2188, 2189). Not nested: an inner guard's drop ends the outer one's deferral.
pub fn defer_spins() -> DeferSpins {
    SPIN_DEFER.with(|d| d.set(SpinDefer::On));
    DeferSpins(())
}

/// `defer_spins`' guard.
pub struct DeferSpins(());

impl Drop for DeferSpins {
    fn drop(&mut self) {
        let pending = SPIN_DEFER.with(|d| d.replace(SpinDefer::Off)) == SpinDefer::Pending;
        if pending {
            spin_wait();
        }
    }
}

/// Hooks around guest code run from the host (Context::cpu_loop, call_x64): winapi's parallel
/// threads (gil.rs, THESEUS_THREADS=parallel) let go of the winapi lock while the guest runs a
/// callback and take it back after. `enter` returns what `leave` needs to restore.
static GUEST_HOOKS: OnceLock<(fn() -> u32, fn(u32))> = OnceLock::new();

pub fn set_guest_hooks(enter: fn() -> u32, leave: fn(u32)) {
    let _ = GUEST_HOOKS.set((enter, leave));
}

/// Running guest code from the host until the guard drops (also on an unwind).
pub struct GuestRun(u32);

#[inline]
pub fn guest_run() -> Option<GuestRun> {
    GUEST_HOOKS.get().map(|h| GuestRun((h.0)()))
}

impl Drop for GuestRun {
    fn drop(&mut self) {
        if let Some(h) = GUEST_HOOKS.get() {
            (h.1)(self.0);
        }
    }
}

/// Guest threads run in parallel (winapi gil.rs install, THESEUS_THREADS=parallel): the
/// interpreter runs lock-prefixed instructions and xchg with memory as atomic operations
/// (interp_isa locked_step). Off, the default (threads take turns), they take the ordinary memory
/// path, as before parallel threads.
/// The same mode gates tc's loop-invariant guest-memory optimizations.
/// gil::install sets it before guest entry, and it stays fixed thereafter.
#[unsafe(export_name = "tcir_parallel")]
static ATOMIC_LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_atomic_locked(on: bool) {
    // A change moves the code epoch first (code_epoch: it doesn't move while this is on), so a
    // JIT region checked before or while threads ran in parallel is checked again afterwards.
    if ATOMIC_LOCKED.load(std::sync::atomic::Ordering::Relaxed) != on {
        crate::code_epoch::moved();
    }
    ATOMIC_LOCKED.store(on, std::sync::atomic::Ordering::Release);
}

#[inline(always)]
pub fn atomic_locked() -> bool {
    // Fixed while guest code runs: a loop may as well read it once.
    polled!(ATOMIC_LOCKED)
}

/// Translated modules whose lock-prefixed instructions (and xchg with memory) are atomic: tc
/// with TC_ATOMICS (issue 2011). A module that notes neither this nor `note_plain_locks` was
/// translated before the notes existed, so winapi can't tell: it counts as plain.
static ATOMIC_LOCKS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// Generated init of a module translated with TC_ATOMICS (its crate's name).
pub fn note_atomic_locks(module: &'static str) {
    let mut v = ATOMIC_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !v.contains(&module) {
        v.push(module);
    }
}

/// The modules `note_atomic_locks` named, in the order their inits ran. winapi's
/// gil::default_mode reads it (par3-default): parallel by default only when every translated
/// module is here and none is in `plain_lock_modules`.
pub fn atomic_lock_modules() -> Vec<&'static str> {
    ATOMIC_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Translated modules whose lock-prefixed instructions (and xchg with memory) are plain
/// read-modify-writes: tc without TC_ATOMICS. They hold only while threads take turns; with
/// guest threads in parallel two threads can both take a spinlock and one release can undo the
/// other's (issue 2186: Crysis translated without TC_ATOMICS, CrySystem's allocator lock left
/// set with no owner). Each such module's generated init notes itself; winapi's gil.rs reads
/// the list when it picks the threading mode.
static PLAIN_LOCKS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// Generated init of a module translated without TC_ATOMICS (its crate's name).
pub fn note_plain_locks(module: &'static str) {
    let mut v = PLAIN_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !v.contains(&module) {
        v.push(module);
    }
}

/// The modules `note_plain_locks` named, in the order their inits ran.
pub fn plain_lock_modules() -> Vec<&'static str> {
    PLAIN_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Requests for threads running guest code to stop at their next safepoint (a loop head of
/// code translated with tc's TC_LOOP_BARRIER, or a winapi call): kernel32 counts here the
/// threads another one suspended, which may be running (not one asleep in its own SuspendThread:
/// Thread::suspend_more). 0, the common case, costs each loop head one load. tc's IR loads it
/// directly (`tcir_safepoint_requests`, jit ir::Op::Barrier), as it does `tcir_max_depth`.
#[unsafe(export_name = "tcir_safepoint_requests")]
pub static SAFEPOINT_REQUESTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

static SAFEPOINT_HOOK: OnceLock<fn()> = OnceLock::new();

/// What a thread does at a safepoint while requests are pending (winapi: a suspended thread
/// waits there until it is resumed).
pub fn set_safepoint_hook(f: fn()) {
    let _ = SAFEPOINT_HOOK.set(f);
}

/// At every loop head of code translated for parallel guest threads (tc TC_ATOMICS /
/// TC_LOOP_BARRIER):
/// - a compiler barrier, so a loop's guest memory accesses happen in memory each time round
///   rather than in registers across iterations (`for (;;) n++;` never stored at all);
/// - a safepoint, so a loop with no call still stops for SuspendThread.
#[inline(always)]
pub fn loop_barrier() {
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    // The loop must read this each time round. The call below is in the loop and may write
    // anything, so the load stays there (checked in the built module, web/wasm_requests.py).
    if polled!(SAFEPOINT_REQUESTS) != 0 {
        safepoint();
    }
}

#[cold]
#[inline(never)]
pub(crate) fn safepoint() {
    if let Some(f) = SAFEPOINT_HOOK.get() {
        f();
        crate::code_epoch::bump(crate::code_epoch::Site::Turn);
    }
}

/// Frames the guest has presented (winapi counts each present here, as THESEUS_SHOT_DIR and
/// THESEUS_EXIT_AFTER_FRAMES number them), and the frame of THESEUS_INPUT's first pixel match
/// (0: none yet). The JIT's difftest window (THESEUS_JIT_DIFF_FROM) opens on them.
static FRAMES: AtomicU64 = AtomicU64::new(0);
static INPUT_MATCH: AtomicU64 = AtomicU64::new(0);

/// A frame was presented: the count so far.
pub fn frame_presented() -> u64 {
    FRAMES.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}

pub fn frames_presented() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// THESEUS_INPUT matched a pixel: the first match keeps its frame (at least 1).
pub fn input_matched() {
    let f = frames_presented().max(1);
    let _ = INPUT_MATCH.compare_exchange(0, f, Ordering::Relaxed, Ordering::Relaxed);
}

/// The frame of the first pixel match, if any.
pub fn input_match_frame() -> Option<u64> {
    Some(INPUT_MATCH.load(Ordering::Relaxed)).filter(|&f| f != 0)
}

#[cfg(test)]
mod frame_note_tests {
    use super::*;

    /// A module's build writes its largest frame as a decimal number; a module without one
    /// (Rust mode) measured none.
    #[test]
    fn frame_of_reads_the_builds_number() {
        assert_eq!(frame_of(Some("441")), 441);
        assert_eq!(frame_of(Some("0")), 0);
        assert_eq!(frame_of(None), 0);
        assert_eq!(frame_of(Some("99999999999999999999")), u32::MAX);
    }

    /// Anything but a number there is a broken build, never "none measured".
    #[test]
    fn frame_of_refuses_what_isnt_a_number() {
        for bad in ["", "12x", " 12", "-1"] {
            let r = std::panic::catch_unwind(|| frame_of(Some(bad)));
            assert!(r.is_err(), "{bad:?}");
        }
    }

    /// The program's frame is the largest any of its modules noted, whatever their order.
    /// (Process-wide: nothing else in these tests notes a frame.)
    #[test]
    fn the_largest_module_frame_stands() {
        note_frame(153);
        note_frame(441);
        note_frame(0);
        note_frame(80);
        assert_eq!(frame(), 441);
    }
}

#[cfg(test)]
mod lock_note_tests {
    use super::*;

    /// Each module's init notes itself once (a second init adds nothing), in init order, and
    /// atomic and plain notes stay apart. The lists are process-wide: other tests' modules may
    /// be in them too.
    #[test]
    fn lock_notes_keep_init_order_once_each() {
        note_atomic_locks("lock_note_tests_a1");
        note_atomic_locks("lock_note_tests_a2");
        note_atomic_locks("lock_note_tests_a1");
        note_plain_locks("lock_note_tests_p1");
        let atomic = atomic_lock_modules();
        let ours: Vec<_> = atomic
            .iter()
            .filter(|m| m.starts_with("lock_note_tests_"))
            .collect();
        assert_eq!(ours, [&"lock_note_tests_a1", &"lock_note_tests_a2"]);
        let plain = plain_lock_modules();
        assert!(plain.contains(&"lock_note_tests_p1"), "{plain:?}");
        assert!(
            !plain.iter().any(|m| m.starts_with("lock_note_tests_a")),
            "{plain:?}"
        );
        assert!(!atomic.contains(&"lock_note_tests_p1"), "{atomic:?}");
    }
}
