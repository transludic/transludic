//! Interrupts: running something on the program's thread between two of its instructions, as a
//! thread of its own would (timer callbacks while the program busy-waits on what they update).
//!
//! Native IR targets (`x86_64`, `aarch64`) poll a per-thread attention bitmask
//! (`Context::attention` at `exit_kind::ATTN_OFF`) at compiled loop headers, call-graph cycle
//! cuts, and runtime entry/builtin boundaries. External threads signal a guest thread via
//! `signal_thread` / `request_timer` (which sets `ATTN_*` bits in that thread's `attention`
//! word), and `tcir_attention` / `serve_attention` handles termination, suspension, preemption,
//! and timer callbacks in place without unwinding compiled frames (saving and restoring guest
//! CPU state around callbacks). Because loop headers poll `Context::attention`, native code
//! that makes no calls is still interrupted.
//!
//! On wasm (and checked-depth / Rust-mode builds), the bound on nested translated calls doubles
//! as the request. Every translated function compares the depth with `max_depth()` on entry
//! (see `Context::depth` and tc's `gen_wrapper`); `request` sets the bound to 0 from outside
//! the program's thread (on the web, the page through shared memory), so the program's next
//! call unwinds to the trampoline, which restores the bound and runs the handler before
//! continuing. A builtin called through a pointer (`Context::run_builtin`) runs the handler
//! itself and unwinds nothing. On those targets, code that makes no calls isn't interrupted
//! via `MAX_DEPTH`.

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

/// Attention bits polled in compiled native code (`Context::attention` at
/// `exit_kind::ATTN_OFF`): a timer tick, a preemption, a thread suspension, a termination, or
/// an APC. Producers OR bits with `Ordering::Release`; consumers take them with
/// `swap(0, Ordering::AcqRel)` before handling so concurrent producers are never lost.
pub const ATTN_TIMER: u32 = 1 << 0;
pub const ATTN_PREEMPT: u32 = 1 << 1;
pub const ATTN_SUSPEND: u32 = 1 << 2;
pub const ATTN_TERMINATE: u32 = 1 << 3;
pub const ATTN_APC: u32 = 1 << 4;

struct AttnSlot {
    thread_id: u32,
    /// Pointer to a live thread's `Context::attention` (`AtomicU32`). Valid while its
    /// `AttentionGuard` is alive; removed under `ATTN_REGISTRY` before the `Context` drops.
    word: *const AtomicU32,
}

// SAFETY: `word` points to an `AtomicU32` that outlives its registration entry.
unsafe impl Send for AttnSlot {}

static ATTN_REGISTRY: std::sync::Mutex<Vec<AttnSlot>> = std::sync::Mutex::new(Vec::new());

/// RAII registration of a guest thread's attention word (`Context::attention`). Dropping it
/// removes the entry under the registry lock before `Context` is dropped or moved.
pub struct AttentionGuard {
    word: *const AtomicU32,
}

impl Drop for AttentionGuard {
    fn drop(&mut self) {
        let mut reg = ATTN_REGISTRY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reg.retain(|s| !std::ptr::eq(s.word, self.word));
    }
}

/// Register `word` (`&ctx.attention`) for guest thread `thread_id` so cross-thread producers
/// (timers, preemption, SuspendThread, TerminateThread, APC) can signal it safely.
///
/// # Safety
/// `word` must stay pinned and valid until the returned `AttentionGuard` is dropped.
pub unsafe fn register_attention(thread_id: u32, word: *const AtomicU32) -> AttentionGuard {
    let mut reg = ATTN_REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    reg.push(AttnSlot { thread_id, word });
    AttentionGuard { word }
}

/// OR `bits` into the attention word of guest thread `thread_id` (or all registered threads if
/// `thread_id == 0`). Returns whether at least one registered thread was signaled.
pub fn signal_thread(thread_id: u32, bits: u32) -> bool {
    let reg = ATTN_REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut hit = false;
    for slot in reg.iter() {
        if thread_id == 0 || slot.thread_id == thread_id {
            // SAFETY: slot is alive while registered under ATTN_REGISTRY.
            unsafe { (*slot.word).fetch_or(bits, Ordering::Release) };
            hit = true;
        }
    }
    hit
}

/// OR `bits` into every registered guest thread's attention word.
pub fn signal_all(bits: u32) {
    signal_thread(0, bits);
}

static TERMINATE_HOOK: OnceLock<fn(&mut Context) -> bool> = OnceLock::new();
static ON_TERMINATED: OnceLock<fn(&mut Context)> = OnceLock::new();

/// Check whether the calling thread has been terminated (returns true to unwind with
/// `EXIT_TERMINATE`).
pub fn set_terminate_hook(f: fn(&mut Context) -> bool) {
    let _ = TERMINATE_HOOK.set(f);
}

/// Called at the trampoline once `EXIT_TERMINATE` has unwound all compiled frames.
pub fn set_on_terminated(f: fn(&mut Context)) {
    let _ = ON_TERMINATED.set(f);
}

pub(crate) fn on_terminated(ctx: &mut Context) {
    if let Some(f) = ON_TERMINATED.get() {
        f(ctx);
    }
}

/// Request a timer interrupt, directed to `thread_id` when nonzero (falling back to all threads
/// if that id is not registered), and also lowering the legacy `MAX_DEPTH` bound for Wasm,
/// Rust-mode, checked, and interpreter paths.
pub fn request_timer(thread_id: u32) {
    MAX_DEPTH.store(0, Ordering::Relaxed);
    if !signal_thread(thread_id, ATTN_TIMER) && thread_id != 0 {
        signal_all(ATTN_TIMER);
    }
}

/// Request an interrupt (from any thread).
pub fn request() {
    MAX_DEPTH.store(0, Ordering::Relaxed);
    signal_all(ATTN_TIMER);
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

/// Request a preemption: the preempt hook runs at the program's next poll or call.
pub fn preempt() {
    PREEMPT.store(true, Ordering::Relaxed);
    signal_all(ATTN_PREEMPT);
    MAX_DEPTH.store(0, Ordering::Relaxed);
}

/// Serve pending per-thread attention bits (`Context::attention`) in place at a compiled poll
/// site (`pc`) or trampoline root without unwinding compiled frames.
///
/// Takes pending bits with `swap(0, AcqRel)` BEFORE handling so concurrent writers during
/// service are never lost. Returns `0` when served in place (the compiled caller reloads state
/// and continues at `pc`), or a packed `(kind << 32) | target_pc` word when control must leave:
/// - `EXIT_TERMINATE | pc`: thread termination (unwinds all compiled frames, even on matching pc)
/// - `EXIT_JUMP | target`: a callback redirected execution (e.g. `longjmp` out of a timer)
/// - `EXIT_UNWIND | pc`: a handler unwound without setting a redirect target
#[cold]
#[inline(never)]
pub fn serve_attention(ctx: &mut Context, pc: u32) -> u64 {
    serve_attention_inner(
        ctx,
        pc,
        HANDLER.get().copied(),
        PREEMPT_HOOK.get().copied(),
        SAFEPOINT_HOOK.get().copied(),
        TERMINATE_HOOK.get().copied(),
        true,
    )
}

/// Core implementation of `serve_attention` parameterized by hooks (used by isolated tests
/// without mutating process-wide `MAX_DEPTH`).
#[cold]
#[inline(never)]
pub fn serve_attention_with(
    ctx: &mut Context,
    pc: u32,
    on_timer: Option<fn(&mut Context)>,
    on_preempt: Option<fn(&mut Context)>,
    on_suspend: Option<fn()>,
    on_terminate: Option<fn(&mut Context) -> bool>,
) -> u64 {
    serve_attention_inner(
        ctx,
        pc,
        on_timer,
        on_preempt,
        on_suspend,
        on_terminate,
        false,
    )
}

#[cold]
#[inline(never)]
fn serve_attention_inner(
    ctx: &mut Context,
    pc: u32,
    on_timer: Option<fn(&mut Context)>,
    on_preempt: Option<fn(&mut Context)>,
    on_suspend: Option<fn()>,
    on_terminate: Option<fn(&mut Context) -> bool>,
    restore_max_depth: bool,
) -> u64 {
    let bits = ctx.attention.swap(0, Ordering::AcqRel);
    if bits == 0 {
        return 0;
    }
    // 1. Termination takes priority and unwinds all compiled frames even on matching pc.
    if bits & ATTN_TERMINATE != 0 {
        let terminate = on_terminate.map_or(true, |f| f(ctx));
        if terminate {
            ctx.unwinding = true;
            return crate::exit_kind::pack(crate::exit_kind::EXIT_TERMINATE, pc);
        }
    }
    // 2. Suspension parks at the safepoint until resumed, preserving all guest CPU state.
    if bits & ATTN_SUSPEND != 0 {
        if let Some(f) = on_suspend {
            f();
            crate::code_epoch::bump(crate::code_epoch::Site::Turn);
        }
    }
    // 3. Preemption and timer callbacks run in place. Save all guest CPU state (GPRs, flags
    //    including DF=1, x87 stack/top/cw/cc, MMX, XMM) and restore it on normal return so
    //    compiled code continues at `pc` with zero interpreter steps.
    let need_preempt = (bits & ATTN_PREEMPT != 0) || PREEMPT.load(Ordering::Relaxed);
    let need_timer = bits & ATTN_TIMER != 0;
    if need_preempt || need_timer {
        if restore_max_depth {
            let lim = LIMIT.load(Ordering::Relaxed);
            let _ = MAX_DEPTH.compare_exchange(0, lim, Ordering::Relaxed, Ordering::Relaxed);
        }
        let saved_cpu = ctx.cpu.clone();
        #[cfg(feature = "x64")]
        let saved_cpu64 = ctx.cpu64.clone();
        let saved_redirect = std::mem::take(&mut ctx.redirect);
        let saved_unwinding = std::mem::take(&mut ctx.unwinding);
        struct InAttentionGuard(*mut bool, bool);
        impl Drop for InAttentionGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let prev_in_attention = std::mem::replace(&mut ctx.in_attention, true);
        let _attn_guard = InAttentionGuard(&raw mut ctx.in_attention, prev_in_attention);
        struct AttentionEspGuard(*mut Option<(u32, u32)>, Option<(u32, u32)>);
        impl Drop for AttentionEspGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let saved_attention_esp = ctx.attention_esp.take();
        let _attn_esp_guard = AttentionEspGuard(&raw mut ctx.attention_esp, saved_attention_esp);
        #[cfg(feature = "x64")]
        struct AttentionRspGuard(*mut Option<(u64, u64)>, Option<(u64, u64)>);
        #[cfg(feature = "x64")]
        impl Drop for AttentionRspGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        #[cfg(feature = "x64")]
        let saved_attention_rsp = ctx.attention_rsp.take();
        #[cfg(feature = "x64")]
        let _attn_rsp_guard = AttentionRspGuard(&raw mut ctx.attention_rsp, saved_attention_rsp);

        if need_preempt && (bits & ATTN_PREEMPT != 0 || PREEMPT.swap(false, Ordering::Relaxed)) {
            PREEMPT.store(false, Ordering::Relaxed);
            if let Some(f) = on_preempt {
                f(ctx);
            }
        }
        if need_timer {
            if let Some(f) = on_timer {
                f(ctx);
            }
        }
        #[cfg(feature = "x64")]
        drop(_attn_rsp_guard);
        drop(_attn_esp_guard);
        drop(_attn_guard);
        crate::code_epoch::bump(crate::code_epoch::Site::Turn);

        if ctx.redirect != 0 {
            let target = std::mem::take(&mut ctx.redirect);
            ctx.unwinding = false;
            return crate::exit_kind::pack(crate::exit_kind::EXIT_JUMP, target);
        }
        let unwound = ctx.unwinding;
        ctx.cpu = saved_cpu;
        #[cfg(feature = "x64")]
        {
            ctx.cpu64 = saved_cpu64;
        }
        ctx.redirect = saved_redirect;
        if unwound {
            ctx.unwinding = true;
            return crate::exit_kind::pack(crate::exit_kind::EXIT_UNWIND, pc);
        }
        ctx.unwinding = saved_unwinding;
    }
    // 4. ATTN_APC is delivered only at alertable waits; never dispatch APCs at arbitrary polls.
    0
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

/// Guest threads run in parallel (winapi gil.rs, THESEUS_THREADS=parallel): the interpreter runs
/// lock-prefixed instructions and xchg with memory as atomic operations (interp_isa locked_step),
/// and non-TSO IR code takes the ordered memory path. Off while threads take turns, and on
/// non-TSO hosts (ARM64/Wasm32) in parallel mode stays 0 until the first guest thread is spawned
/// (`gil::thread_created` flips `0 -> 1` with `SeqCst` before `host::spawn_thread`, so
/// single-threaded runs pay zero software-TSO overhead).
/// The same mode gates tc's loop-invariant guest-memory optimizations.
#[unsafe(export_name = "tcir_parallel")]
static ATOMIC_LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_atomic_locked(on: bool) {
    // A change moves the code epoch first (code_epoch: it doesn't move while this is on), so a
    // JIT region checked before or while threads ran in parallel is checked again afterwards.
    if ATOMIC_LOCKED.load(std::sync::atomic::Ordering::Relaxed) != on {
        crate::code_epoch::moved();
    }
    ATOMIC_LOCKED.store(on, std::sync::atomic::Ordering::SeqCst);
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

#[cfg(test)]
mod attention_tests {
    use super::*;
    use crate::Flags;
    use crate::exit_kind::{
        ATTN_OFF, DEPTH_OFF, EXIT_JUMP, EXIT_TERMINATE, HOST_STACK_FLOOR_OFF, pack,
    };

    #[test]
    fn context_attention_layout_and_registration() {
        assert_eq!(
            std::mem::offset_of!(Context, host_stack_floor) as i64
                - std::mem::offset_of!(Context, cpu) as i64,
            HOST_STACK_FLOOR_OFF
        );
        assert_eq!(
            std::mem::offset_of!(Context, attention) as i64
                - std::mem::offset_of!(Context, cpu) as i64,
            ATTN_OFF
        );
        assert_eq!(
            std::mem::offset_of!(Context, depth) as i64 - std::mem::offset_of!(Context, cpu) as i64,
            DEPTH_OFF
        );
        let ctx = crate::test_context();
        let tid = 0x55aa_0001;
        let guard = unsafe { register_attention(tid, &ctx.attention) };
        signal_thread(tid, ATTN_TIMER);
        signal_thread(tid, ATTN_PREEMPT);
        assert_eq!(
            ctx.attention.load(Ordering::Acquire),
            ATTN_TIMER | ATTN_PREEMPT
        );
        drop(guard);
        ctx.attention.store(0, Ordering::Release);
        // After unregistering, signaling this tid must not write to the dropped slot.
        signal_thread(tid, ATTN_TERMINATE);
        assert_eq!(ctx.attention.load(Ordering::Acquire), 0);
    }

    #[test]
    fn serve_attention_preserves_state_and_handles_redirect_and_terminate() {
        let mut ctx = crate::test_context();
        ctx.cpu.regs.eax = 0x1111_2222;
        ctx.cpu.regs.esp = 0x47;
        ctx.cpu.flags = Flags::CF | Flags::DF | Flags::SF;
        ctx.cpu.fpu.st[7] = 3.25;
        ctx.cpu.fpu.st_top = 7;
        #[cfg(feature = "x64")]
        {
            ctx.cpu64.xmm[1] = 0xdead_beef_cafe_babe_0123_4567_89ab_cdef;
        }
        fn clobber_and_write_mem(c: &mut Context) {
            assert_eq!(c.cpu.regs.esp, 0x47);
            c.memory.write::<u32>(0x1000, 0x42);
            c.cpu.regs.eax = 0xbad0_bad0;
            c.cpu.regs.esp = 0x9999;
            c.cpu.flags = Flags::empty();
            c.cpu.fpu.st[7] = -999.0;
            c.cpu.fpu.st_top = 8;
            #[cfg(feature = "x64")]
            {
                c.cpu64.xmm[1] = 0;
            }
        }
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let w = serve_attention_with(
            &mut ctx,
            0x401000,
            Some(clobber_and_write_mem),
            None,
            None,
            None,
        );
        assert_eq!(w, 0);
        assert_eq!(
            ctx.memory.read::<u32>(0x1000),
            0x42,
            "guest write persisted"
        );
        assert_eq!(ctx.cpu.regs.eax, 0x1111_2222);
        assert_eq!(ctx.cpu.regs.esp, 0x47);
        assert_eq!(ctx.cpu.flags, Flags::CF | Flags::DF | Flags::SF);
        assert_eq!(ctx.cpu.fpu.st[7], 3.25);
        assert_eq!(ctx.cpu.fpu.st_top, 7);
        #[cfg(feature = "x64")]
        assert_eq!(ctx.cpu64.xmm[1], 0xdead_beef_cafe_babe_0123_4567_89ab_cdef);

        // Callback redirect (longjmp): preserves redirected registers and returns EXIT_JUMP.
        fn do_redirect(c: &mut Context) {
            c.cpu.regs.eax = 0x77;
            c.redirect = 0x402000;
        }
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let w = serve_attention_with(&mut ctx, 0x401000, Some(do_redirect), None, None, None);
        assert_eq!(w, pack(EXIT_JUMP, 0x402000));
        assert_eq!(ctx.cpu.regs.eax, 0x77);
        assert_eq!(ctx.redirect, 0);

        // Termination: returns EXIT_TERMINATE even on matching pc and marks unwinding.
        ctx.unwinding = false;
        ctx.attention
            .fetch_or(ATTN_TIMER | ATTN_TERMINATE, Ordering::Release);
        let w = serve_attention_with(
            &mut ctx,
            0x401000,
            Some(clobber_and_write_mem),
            None,
            None,
            None,
        );
        assert_eq!(w, pack(EXIT_TERMINATE, 0x401000));
        assert!(ctx.unwinding);

        // Non-alertable APC: returns 0 without disturbing state.
        ctx.unwinding = false;
        ctx.attention.fetch_or(ATTN_APC, Ordering::Release);
        assert_eq!(
            serve_attention_with(&mut ctx, 0x401000, None, None, None, None),
            0
        );
    }

    #[test]
    fn concurrent_writers_do_not_lose_attention_bits() {
        let mut ctx = crate::test_context();
        let tid = 0x55aa_0002;
        let _guard = unsafe { register_attention(tid, &ctx.attention) };
        static TICKS: AtomicU32 = AtomicU32::new(0);
        static PREEMPTS: AtomicU32 = AtomicU32::new(0);
        TICKS.store(0, Ordering::Relaxed);
        PREEMPTS.store(0, Ordering::Relaxed);
        fn on_t(_: &mut Context) {
            TICKS.fetch_add(1, Ordering::Relaxed);
        }
        fn on_p(_: &mut Context) {
            PREEMPTS.fetch_add(1, Ordering::Relaxed);
        }
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let d1 = done.clone();
        let t1 = std::thread::spawn(move || {
            for _ in 0..200 {
                signal_thread(tid, ATTN_TIMER);
                std::thread::yield_now();
            }
            d1.store(true, Ordering::Release);
        });
        let t2 = std::thread::spawn(move || {
            for _ in 0..200 {
                signal_thread(tid, ATTN_PREEMPT);
                std::thread::yield_now();
            }
        });
        while !done.load(Ordering::Acquire) || ctx.attention.load(Ordering::Acquire) != 0 {
            serve_attention_with(&mut ctx, 0x401000, Some(on_t), Some(on_p), None, None);
            std::thread::yield_now();
        }
        t1.join().unwrap();
        t2.join().unwrap();
        // Drain any bit posted just as t2 finished.
        serve_attention_with(&mut ctx, 0x401000, Some(on_t), Some(on_p), None, None);
        assert!(TICKS.load(Ordering::Relaxed) > 0);
        assert!(PREEMPTS.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn attention_unwind_restores_cpu_and_builtin_uses_real_pc() {
        use crate::codemap::CodeMap;
        use crate::exit_kind::{EXIT_UNWIND, pack};
        use crate::{Cont, Flags};

        // 1. Callback returns normally (redirect == 0) while leaving unwinding set:
        //    saved CPU state must still be restored before returning EXIT_UNWIND.
        let mut ctx = crate::test_context();
        ctx.cpu.regs.eax = 0x1357_2468;
        ctx.cpu.regs.esp = 0x2040;
        ctx.cpu.flags = Flags::CF | Flags::DF;
        fn clobber_and_leave_unwinding(c: &mut Context) {
            c.cpu.regs.eax = 0xdead_beef;
            c.cpu.regs.esp = 0x9999;
            c.cpu.flags = Flags::empty();
            c.unwinding = true;
        }
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let w = serve_attention_with(
            &mut ctx,
            0x403333,
            Some(clobber_and_leave_unwinding),
            None,
            None,
            None,
        );
        assert_eq!(w, pack(EXIT_UNWIND, 0x403333));
        assert!(ctx.unwinding);
        assert_eq!(ctx.cpu.regs.eax, 0x1357_2468);
        assert_eq!(ctx.cpu.regs.esp, 0x2040);
        assert_eq!(ctx.cpu.flags, Flags::CF | Flags::DF);

        // 2. Builtin interrupted by attention passes its own guest address, not stale cont_pc.
        const STALE_PC: u32 = 0x401111;
        const BUILTIN_PC: u32 = 0x407777;
        fn dummy_builtin(_: &mut Context) -> Cont {
            panic!("builtin should not run when attention unwinds before it");
        }
        let mut ctx = crate::test_context();
        ctx.blocks = CodeMap::made(&[(BUILTIN_PC, dummy_builtin as crate::ContFn)]);
        ctx.cont_pc = STALE_PC;
        ctx.attention.fetch_or(ATTN_TERMINATE, Ordering::Release);
        let ret = ctx.dispatch(BUILTIN_PC);
        assert_eq!(ret, BUILTIN_PC);
        assert!(ctx.unwinding);
        assert!(ctx.terminating);
    }
}
