//! Guest threads take turns: one runs at a time, and the running one hands over when it
//! blocks (Sleep, a wait on an object, a thread's GetMessage), yields (Sleep(0),
//! SwitchToThread, the main thread's empty PeekMessage while another thread waits for its
//! turn), ends, or has used up its time slice while another thread waits (at its next return
//! from a builtin; see `TIME_SLICE_MS`). winapi's state (user32's windows, the heaps) isn't
//! thread-safe; this makes threads behave as on a single CPU that only switches at those calls
//! (and at builtin returns once a slice is used up), and keeps a program like
//! Unreal Tournament, whose launcher draws its splash screen from a second thread, from racing
//! the main thread through user32. Natively threads are host threads; on the web each is a
//! worker on the same memory (threads/PLAN.md), and those waiting for their turn wait in
//! `memory.atomic.wait32`.
//!
//! The turn is handed over in order (a ticket lock): a thread that gives it up and asks again
//! goes behind those already waiting.
//!
//! The rule for callers: never hand over (blocking, yield_now, wait_until) while holding a Rust
//! lock or a RefCell borrow that another thread could ask for, or it waits on that lock while
//! holding the turn.
//!
//! The program's first thread holds the turn from the start.
//!
//! **Parallel mode** (THESEUS_THREADS=parallel; threads/PARALLEL.md, a prototype): guest code
//! runs in parallel and the turn becomes one big winapi lock, taken only inside winapi. Every
//! builtin's wrapper (win32-derive's dllexport) takes it (`enter`), and it is let go while
//! winapi runs guest code (a callback, a window procedure, a thread's body: runtime's guest
//! hooks, `guest_enter`/`guest_leave`) and, as in turn mode, at every hand-over (blocking
//! calls, yields). Nesting is counted per thread (`DEPTH`): only the outermost entry takes it.
//! The test bots (THESEUS_BOT) always
//! take turns: their replays need the deterministic order.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

/// Tickets: the turn belongs to the holder of ticket `serving`; the next to ask gets `next`.
/// `retired`: tickets taken for threads that never started (`thread_failed`), which nobody
/// will wait on; the turn skips them.
struct Turn {
    serving: u64,
    next: u64,
    retired: Vec<u64>,
}

impl Turn {
    const fn new() -> Self {
        Turn {
            serving: 0,
            next: 1,
            retired: Vec::new(),
        }
    }

    fn take(&mut self) -> u64 {
        let t = self.next;
        // (A u64 of tickets doesn't wrap: one a nanosecond would take 584 years.)
        self.next = self.next.wrapping_add(1);
        t
    }

    /// The turn goes to the next ticket that someone holds.
    fn advance(&mut self) {
        self.serving = self.serving.wrapping_add(1);
        while self.retired.contains(&self.serving) {
            let served = self.serving;
            self.retired.retain(|&t| t != served);
            self.serving = self.serving.wrapping_add(1);
        }
    }

    /// Ticket `t` will never be waited on: give it back if it's the last one taken, or else
    /// have the turn skip it.
    fn retire(&mut self, t: u64) {
        if t.wrapping_add(1) == self.next {
            self.next = t;
        } else if t == self.serving {
            self.advance();
        } else if t > self.serving {
            self.retired.push(t);
        }
    }

    /// Whether a ticket besides the one being served is held.
    fn others_queued(&self) -> bool {
        self.next
            .saturating_sub(self.serving)
            .saturating_sub(self.retired.len() as u64)
            > 1
    }
}

/// The first thread holds ticket 0.
static TURN: Mutex<Turn> = Mutex::new(Turn::new());
static PASSED: Condvar = Condvar::new();
/// The threading mode (THESEUS_THREADS): turns (the default), or parallel guest code with
/// winapi under one lock (see the module's doc).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Turn,
    Parallel,
}

static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();

/// Set by either loader once every module's init ran (`note_translated_modules`).
static ALL_ATOMIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static TRANSLATED_MODULES_NOTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the process threading mode has not yet been locked in. Loaders assert this before
/// `note_translated_modules` and `gil::install` so no module init or diagnostic locks in a mode
/// before all module lock notes have arrived.
pub fn mode_unselected() -> bool {
    MODE.get().is_none()
}

/// After the `modules` translated modules' inits: record whether each noted that its
/// lock-prefixed instructions are atomic (tc TC_ATOMICS + TC_LOOP_BARRIER:
/// `runtime::interrupt::note_atomic_locks`) and none noted plain ones. A module translated before
/// the notes existed notes nothing, and counts as plain here (issue 2299).
pub fn note_translated_modules(modules: usize) {
    assert!(
        MODE.get().is_none(),
        "gil::mode() was selected before note_translated_modules completed"
    );
    TRANSLATED_MODULES_NOTED.store(true, Ordering::Relaxed);
    let all = modules > 0
        && runtime::interrupt::plain_lock_modules().is_empty()
        && runtime::interrupt::atomic_lock_modules().len() >= modules;
    ALL_ATOMIC.store(all, Ordering::Relaxed);
}

/// Whether all translated modules in this process noted atomic locks (and none noted plain locks).
pub fn all_atomic_modules() -> bool {
    ALL_ATOMIC.load(Ordering::Relaxed)
}

/// Whether THESEUS_DETERMINISTIC asks for deterministic turns (bot.rs `deterministic_init`):
/// set, not empty and not "0". They need the parked turns (`parked`), so it takes effect on
/// x86-64 Linux only; elsewhere it is ignored, with a warning (lib.rs's bot stub), and
/// THESEUS_THREADS keeps its meaning.
pub fn deterministic_asked() -> bool {
    host::env_var("THESEUS_DETERMINISTIC").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Default threading mode when `THESEUS_THREADS` is unset (issue 2011):
/// - Native `x86_64` defaults to `Mode::Parallel`, except when translated modules ran their inits
///   and not all confirmed atomic locks + loop barriers (DOS, plain-lock modules, or modules
///   translated without `TC_LOOP_BARRIER`).
/// - Non-x86-64 hosts (`aarch64` awaits Phase 3 `#2847`) and `wasm32` (Phase 4) stay on `Turn`.
fn default_mode(native_x86_64: bool) -> Mode {
    if !native_x86_64 {
        return Mode::Turn;
    }
    if TRANSLATED_MODULES_NOTED.load(Ordering::Relaxed) && !all_atomic_modules() {
        return Mode::Turn;
    }
    Mode::Parallel
}

/// The web keeps turns even with an explicit override until its memory ordering has been
/// validated. Native x86-64 defaults to `Parallel` (`THESEUS_THREADS=turn` opts out); other
/// native architectures default to `Turn` and refuse `THESEUS_THREADS=parallel` unless the
/// build has x86 hardware TSO or software TSO (`runtime::TSO_ATOMIC`, which also enforces
/// `TC_TSO=on` on every TC_IR module via `runtime::ir_mode_check!`, H105/H62).
fn requested_mode(threads: Option<&str>, wasm: bool, native_x86_64: bool, has_tso: bool) -> Mode {
    match threads {
        Some("parallel") if wasm => {
            crate::faked::faked!(
                kind: "differs",
                "threads",
                "THESEUS_THREADS=parallel refused on wasm: guest memory ordering has not been validated"
            );
            log::warn!("threads: Turn (THESEUS_THREADS=parallel refused on wasm)");
            Mode::Turn
        }
        _ if wasm => Mode::Turn,
        Some("parallel") if !has_tso => {
            crate::faked::faked!(
                kind: "differs",
                "threads",
                "THESEUS_THREADS=parallel refused on non-x86 host without software TSO (build with TC_TSO=on and runtime/tso-atomic)"
            );
            log::warn!(
                "threads: Turn (THESEUS_THREADS=parallel refused: non-x86 host without TC_TSO / runtime/tso-atomic)"
            );
            Mode::Turn
        }
        Some("parallel") => Mode::Parallel,
        Some(s) if !s.is_empty() => Mode::Turn,
        _ => default_mode(native_x86_64),
    }
}

/// These modes depend on one guest at a time. The Linux snapshot tools fork from the guest
/// thread. Match their interpretation of a present environment variable, including an empty value.
fn serial_execution() -> Option<&'static str> {
    if host::vclock::on() {
        return Some("THESEUS_VCLOCK");
    }
    #[cfg(target_os = "linux")]
    for key in [
        "THESEUS_REPLAY_CAPTURE",
        "THESEUS_REPLAY",
        "THESEUS_UCDIFF",
        "THESEUS_UCSNAP",
    ] {
        if envvar::var_os(key).is_some() {
            return Some(key);
        }
    }
    None
}

pub fn mode() -> Mode {
    *MODE.get_or_init(|| {
        let threads = host::env_var("THESEUS_THREADS");
        let default = threads.as_deref().is_none_or(str::is_empty);
        let has_tso =
            cfg!(any(target_arch = "x86", target_arch = "x86_64")) || runtime::TSO_ATOMIC;
        let m = requested_mode(
            threads.as_deref(),
            cfg!(target_family = "wasm"),
            cfg!(all(not(target_arch = "wasm32"), target_arch = "x86_64")),
            has_tso,
        );
        // An empty THESEUS_BOT is no bot, as bot.rs reads it; THESEUS_DETERMINISTIC=1 is the
        // bots' turns without a bot (bot.rs deterministic_init).
        if m != Mode::Turn && host::env_var("THESEUS_BOT").is_some_and(|p| !p.is_empty()) {
            if !default {
                log::warn!("THESEUS_THREADS={m:?} ignored: the test bots take turns");
            }
            return Mode::Turn;
        }
        if m != Mode::Turn
            && cfg!(all(target_os = "linux", target_arch = "x86_64"))
            && deterministic_asked()
        {
            if !default {
                log::warn!("THESEUS_THREADS={m:?} ignored: THESEUS_DETERMINISTIC=1 takes turns");
            }
            return Mode::Turn;
        }
        if m == Mode::Parallel
            && let Some(setting) = serial_execution()
        {
            log::warn!("threads: Turn ({setting} requires serialized guest threads)");
            return Mode::Turn;
        }
        if m != Mode::Turn && parked::on() {
            log::info!("threads: Turn (deterministic parked turns enabled)");
            return Mode::Turn;
        }
        // Modules translated without TC_ATOMICS run lock-prefixed instructions as plain reads
        // and writes, which are atomic only while threads take turns; in parallel a spinlock
        // can be taken twice or left set with no owner (issue 2186). Hardware LOCK is atomic
        // across processors (Intel SDM vol. 3A 9.1.2.2), so turns keep Windows' semantics.
        let plain = runtime::interrupt::plain_lock_modules();
        if m != Mode::Turn && !plain.is_empty() {
            if default {
                log::info!(
                    "threads: Turn (default: {plain:?} translated without TC_ATOMICS)"
                );
            } else {
                crate::faked::faked!(
                    kind: "differs",
                    "threads",
                    "THESEUS_THREADS=parallel refused: a module was translated without TC_ATOMICS (plain lock-prefixed read-modify-writes); guest threads take turns"
                );
                log::warn!(
                    "THESEUS_THREADS={m:?} refused: {plain:?} translated without TC_ATOMICS; threads take turns"
                );
            }
            return Mode::Turn;
        }
        if m != Mode::Turn {
            // Nobody holds the lock at the start: the first thread takes it at its first call.
            TURN.lock().unwrap_or_else(PoisonError::into_inner).next = 0;
            let source = if default {
                "native x86-64 default"
            } else {
                "THESEUS_THREADS"
            };
            log::warn!("threads: {m:?} ({source}, guest code in parallel)");
        }
        m
    })
}

/// Whether guest threads run in parallel (THESEUS_THREADS=parallel).
#[inline]
pub fn parallel() -> bool {
    mode() != Mode::Turn
}

thread_local! {
    /// Parallel mode: how deep this thread is in winapi (nested `enter`s); it holds the lock
    /// while this is above 0.
    static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether this thread holds the turn (or the lock): always in turn mode, where only the
/// running thread runs anything; in parallel mode, inside winapi.
#[inline]
fn holding() -> bool {
    !parallel() || DEPTH.get() > 0
}

/// Whether this thread currently holds the turn (turn mode) or `WINAPI_GIL` (parallel mode).
#[inline]
pub fn holding_gil() -> bool {
    holding()
}

/// Parallel `nolock` waits: if another thread suspended this thread while it was outside
/// `WINAPI_GIL`, park on `SIGNALED` until `ResumeThread` or `TerminateThread` wakes it.
pub(crate) fn park_if_suspended() {
    if !crate::hooks::self_suspended() {
        return;
    }
    struct SignalWaiter;
    impl Drop for SignalWaiter {
        fn drop(&mut self) {
            SIGNAL_WAITERS.fetch_sub(1, Ordering::SeqCst);
        }
    }
    SIGNAL_WAITERS.fetch_add(1, Ordering::SeqCst);
    let _guard = SignalWaiter;
    loop {
        let signals = SIGNALS.lock().unwrap_or_else(PoisonError::into_inner);
        if !crate::hooks::self_suspended() {
            return;
        }
        let seen = *signals;
        drop(
            SIGNALED
                .wait_while(signals, |s| *s == seen)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// Debug/test per-thread lock-rank DAG checker (THREADING-PLAN.md §2.2 & §2.4).
///
/// Enforces a strict acyclic lock hierarchy in debug and test builds, panicking immediately on
/// any lock-order inversion or when a subsystem lock of rank >= 30 is held across a guest
/// callback or wait boundary. Zero-cost no-op in release builds.
pub mod lock_audit {
    use std::ops::{Deref, DerefMut};
    use std::sync::MutexGuard;

    /// `program::LOADER` (recursive).
    pub const LOADER: u8 = 10;
    /// `gil::enter` / `WINAPI_GIL` (recursive).
    pub const WINAPI_GIL: u8 = 20;
    /// Unified reentrant call-level lock for `ddraw`, `d3dim`, `d3d6`, and `d3d8`
    /// (Wine: `wined3d_mutex_lock`), held across each API call and released only around guest code.
    pub const DDRAW_API: u8 = 26;
    /// `d3dim::STATE` (calls `d3dim::BRIDGE` (29), `ddraw` (30), and `d3d6`/`d3d9`).
    pub const D3DIM: u8 = 28;
    /// `d3dim::BRIDGE` (calls `ddraw` (30), `d3d6` (31), and `d3d9` (33)).
    pub const D3DIM_BRIDGE: u8 = 29;
    /// `ddraw::State` (legacy alias `USER32_DDRAW` retained for lock-audit tests).
    pub const DDRAW: u8 = 30;
    /// `user32::State` / `ddraw::State` boundary for `assert_none_held` (ranks >= `DDRAW_API`).
    pub const USER32_DDRAW: u8 = 30;
    /// `d3d6::STATE` / `d3d8::HANDLES` (calls `d3d9` (33) and `user32` (35)).
    pub const D3D6_D3D8: u8 = 31;
    /// A socket's state (`ws2_32::net::sock`): never taken under `kernel32` (40), and nothing is
    /// taken under it.
    pub const SOCKET: u8 = 32;
    /// `d3d9` / `opengl32` / `dsound` / `winmm` (may query `user32` (35) and `gdi32` (36)).
    pub const D3D_GDI_AUDIO: u8 = 33;
    /// `dinput::STATE` (reads `user32` (35)).
    pub const DINPUT: u8 = 34;
    /// `user32::STATE` (calls `gdi32` (36) and `kernel32` (40)).
    pub const USER32: u8 = 35;
    /// `gdi32::STATE` (acquired under `d3d9` `SURFACE_DCS` / `user32`: 33/35 -> 36).
    pub const GDI32: u8 = 36;
    /// Auxiliary subsystem tables taken under rank-35 locks (`dsound::DEVICES`, `dsound8::*`,
    /// `dsound_propset::OBJECTS`, `dsdmo::OBJS`).
    pub const DSOUND_AUX: u8 = 37;
    /// Lazy COM vtable initialization (`com::VTABLE_INIT`, calls `lookup_export` (40) / heap (50)).
    pub const COM_VTABLE: u8 = 38;
    /// `kernel32::hlocal` moveable handle table and block-owner map (acquires `KERNEL32` (40) / heap (50)).
    pub const HLOCAL: u8 = 39;
    /// `kernel32::STATE`.
    pub const KERNEL32: u8 = 40;
    /// `kernel32::file` handle/open state.
    pub const FILE: u8 = 45;
    /// `heap::owner::Shell`.
    pub const HEAP_SHELL: u8 = 50;
    /// `kernel32::MAPPINGS` / `heap::POOL`.
    pub const MAPPINGS_POOL_VPROT: u8 = 60;
    /// `kernel32::vprot` (taken under `MAPPINGS` during `VirtualAlloc`/`VirtualFree`).
    pub const VPROT: u8 = 62;
    /// Leaf telemetry/wait locks (`SIGNALS`, `TRACE`, `FAKED`, etc.).
    pub const LEAF: u8 = 70;

    #[cfg(any(debug_assertions, test))]
    mod imp {
        use super::{DDRAW_API, LOADER, WINAPI_GIL};
        use std::cell::RefCell;

        thread_local! {
            static HELD_RANKS: RefCell<Vec<(u8, &'static str)>> = const { RefCell::new(Vec::new()) };
        }

        pub struct Guard {
            rank: u8,
            name: &'static str,
        }

        impl Drop for Guard {
            fn drop(&mut self) {
                let _ = HELD_RANKS.try_with(|held| {
                    let mut held = held.borrow_mut();
                    if let Some(i) = held
                        .iter()
                        .rposition(|&(r, n)| r == self.rank && n == self.name)
                    {
                        held.remove(i);
                    }
                });
            }
        }

        /// Push a lock acquisition onto this thread's held-rank stack.
        /// Panics on any rank inversion (strictly monotone `rank > max_held`, allowing recursive
        /// `LOADER` (10) and `WINAPI_GIL` (20)).
        pub fn push(rank: u8, name: &'static str) -> Guard {
            HELD_RANKS.with(|held| {
                let mut held = held.borrow_mut();
                if let Some((top_rank, top_name)) = held.iter().copied().max_by_key(|&(r, _)| r) {
                    let recursive = (rank == LOADER || rank == WINAPI_GIL) && rank == top_rank;
                    assert!(
                        rank > top_rank || recursive,
                        "lock_audit: rank inversion acquiring {name} (rank {rank}) while holding \
                         {top_name} (rank {top_rank}); held={held:?}"
                    );
                }
                held.push((rank, name));
            });
            Guard { rank, name }
        }

        /// Push the cooperative `program::LOADER` lock (rank 10), whose acquisition runs through
        /// `gil::wait_until` (dropping `WINAPI_GIL` if contended). Allowed while holding
        /// `LOADER` (10) or `WINAPI_GIL` (20), but panics if any subsystem lock (`>= DDRAW_API`) is held.
        pub fn push_loader(name: &'static str) -> Guard {
            HELD_RANKS.with(|held| {
                let mut held = held.borrow_mut();
                if let Some((r, n)) = held.iter().copied().find(|&(r, _)| r >= DDRAW_API) {
                    panic!(
                        "lock_audit: rank inversion acquiring {name} (rank {LOADER}) while \
                         holding {n} (rank {r}); held={held:?}"
                    );
                }
                held.push((LOADER, name));
            });
            Guard { rank: LOADER, name }
        }

        /// Assert that no subsystem lock (`>= DDRAW_API`) is held at a guest-callback or wait
        /// boundary.
        pub fn assert_none_held(site: &'static str) {
            let _ = HELD_RANKS.try_with(|held| {
                let held = held.borrow();
                if let Some((r, n)) = held.iter().copied().find(|&(r, _)| r >= DDRAW_API) {
                    panic!("lock_audit: lock {n} (rank {r}) held across {site}; held={held:?}");
                }
            });
        }
    }

    #[cfg(not(any(debug_assertions, test)))]
    mod imp {
        pub struct Guard;

        #[inline(always)]
        pub fn push(_rank: u8, _name: &'static str) -> Guard {
            Guard
        }

        #[inline(always)]
        pub fn push_loader(_name: &'static str) -> Guard {
            Guard
        }

        #[inline(always)]
        pub fn assert_none_held(_site: &'static str) {}
    }

    pub use imp::{Guard, assert_none_held, push, push_loader};

    /// A `MutexGuard` paired with a `lock_audit::Guard` (zero-sized in release builds).
    /// Drops the mutex guard before popping the audit rank.
    pub struct RankedMutexGuard<T: 'static> {
        guard: MutexGuard<'static, T>,
        _audit: Guard,
    }

    impl<T: 'static> RankedMutexGuard<T> {
        #[inline(always)]
        pub fn new(guard: MutexGuard<'static, T>, audit: Guard) -> Self {
            Self {
                guard,
                _audit: audit,
            }
        }
    }

    impl<T: 'static> Deref for RankedMutexGuard<T> {
        type Target = T;

        #[inline(always)]
        fn deref(&self) -> &T {
            &self.guard
        }
    }

    impl<T: 'static> DerefMut for RankedMutexGuard<T> {
        #[inline(always)]
        fn deref_mut(&mut self) -> &mut T {
            &mut self.guard
        }
    }
}

/// Parallel mode: winapi entered (a builtin's wrapper), the lock held until the guard drops.
/// Nothing in turn mode.
/// `name`: the builtin's, for THESEUS_THREAD_STATS's table of the longest holds and waits.
#[must_use]
pub struct Enter {
    name: Option<&'static str>,
    _audit: lock_audit::Guard,
}

#[inline]
pub fn enter(name: &'static str) -> Enter {
    let audit = lock_audit::push(lock_audit::WINAPI_GIL, name);
    if !parallel() {
        held::event(held::ENTER);
        return Enter {
            name: None,
            _audit: audit,
        };
    }
    enter_parallel(name, audit)
}

// Keep the lock and statistics code out of every generated builtin wrapper.
#[inline(never)]
fn enter_parallel(name: &'static str, audit: lock_audit::Guard) -> Enter {
    let d = DEPTH.get();
    if d == 0 {
        LOCKS.fetch_add(1, Ordering::Relaxed);
        let t0 = lock_stats::now();
        lock_stats::HELD_NS.set(0);
        acquire();
        lock_stats::waited(name, lock_stats::now().saturating_sub(t0));
    }
    DEPTH.set(d.saturating_add(1));
    Enter {
        name: Some(name),
        _audit: audit,
    }
}

/// A `dllexport` builtin's entry: with guest threads in parallel (`WINAPI_GIL` retired, #2978),
/// no global winapi lock is acquired — each subsystem guards its own state with ranked fine-grained
/// locks; if another thread suspended this thread while it was running guest code, it parks here.
/// Under turns (`Mode::Turn`), delegates to `enter` so cooperative turn hand-over runs as before.
#[inline(always)]
pub fn enter_nolock(name: &'static str) -> Option<Enter> {
    if parallel() {
        // Avoid cross-core atomic bouncing on `NOLOCK` unless stats or tests are observing it.
        if cfg!(test) || lock_stats::on() {
            NOLOCK.fetch_add(1, Ordering::Relaxed);
        }
        // H97: only check suspension when a safepoint/suspend request is actually live (avoids
        // per-call TLS + indirect hook call while another thread is self-suspended).
        if runtime::interrupt::SAFEPOINT_REQUESTS.load(Ordering::Relaxed) != 0 && !holding() {
            park_if_suspended();
        }
        None
    } else {
        Some(enter(name))
    }
}

/// Calls of `dllexport(nolock)` builtins in parallel mode (made without the lock).
pub static NOLOCK: AtomicU64 = AtomicU64::new(0);

impl Drop for Enter {
    /// The builtin returns to the program's code: where a thread that has run out its time
    /// slice hands the turn over (`time_slice`). One load when no thread waits for the turn.
    /// In parallel mode, the outermost builtin's return lets go of the lock.
    #[inline(always)]
    fn drop(&mut self) {
        if let Some(name) = self.name {
            leave_parallel(name);
        } else {
            suspend_before_guest();
            held::event(held::RETURN);
            if WAITING.load(Ordering::Relaxed) != 0 {
                time_slice();
            }
        }
    }
}

#[inline(never)]
fn leave_parallel(name: &'static str) {
    // Let go only on the outermost return (1 -> 0), never at a DEPTH already 0.
    let d = DEPTH.get();
    if d == 1 {
        suspend_before_guest();
    }
    DEPTH.set(d.saturating_sub(1));
    if d == 1 {
        release();
        lock_stats::held(name, lock_stats::HELD_NS.get());
        stats_tick();
    }
}

/// The turn held with no builtin call (`turn-held`): a thread that loops in its own code
/// without calling winapi keeps the turn, and the threads waiting for it never run; when what it
/// waits for is their work, nothing moves again. tc's spin checks (spin_wait) hand the turn over
/// in the loops that only read; a loop that also stores doesn't (deusex-web threads/hangs.c
/// flagspin, counting, stopflag, storespin: PARALLEL.md, a known limit of turns, which parallel
/// mode lifts). So that it shows if a game ever does it, a thread waiting for the turn checks
/// once a second: the same turn, no builtin entered or left for HELD_MS, and the last thing the
/// holder did was return to its code (or start a thread's; a callback the program runs from
/// inside a builtin, e.g. a window procedure, counts as the builtin). Then a `turn-held`
/// failure (crash.rs: THESEUS_FAIL natively, telemetry on the web) gives the holder's last
/// return address, once per hold.
/// Costs a builtin two relaxed loads and three stores (no locked instruction).
pub mod held {
    use std::sync::atomic::{AtomicU32, Ordering};

    pub const ENTER: u32 = 0;
    pub const RETURN: u32 = 1;
    /// How long the turn may stay with a thread in its own code, with another waiting (ms).
    pub const HELD_MS: u32 = 5000;

    /// Builtin entries and returns (only the turn's holder makes them, so a plain increment).
    static EVENTS: AtomicU32 = AtomicU32::new(0);
    /// The latest event: ENTER or RETURN.
    static LAST: AtomicU32 = AtomicU32::new(ENTER);
    /// Where the latest builtin call returns to (trace::note_call).
    static RET: AtomicU32 = AtomicU32::new(0);

    #[inline(always)]
    pub fn event(kind: u32) {
        EVENTS.store(
            EVENTS.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
        LAST.store(kind, Ordering::Relaxed);
    }

    #[inline(always)]
    pub fn note_ret(ret: u32) {
        RET.store(ret, Ordering::Relaxed);
    }

    /// What a waiting thread saw: the turn being served, the events, and since when (ms).
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Seen {
        pub serving: u64,
        pub events: u32,
        pub since: u32,
        pub reported: bool,
    }

    impl Seen {
        pub fn new(serving: u64, now: u32) -> Self {
            Seen {
                serving,
                events: EVENTS.load(Ordering::Relaxed),
                since: now,
                reported: false,
            }
        }
    }

    /// A waiting thread's check (once a second): whether to report the turn held now. `seen`
    /// is updated: a change of turn or an event starts the count again.
    pub fn check(seen: &mut Seen, serving: u64, events: u32, in_guest: bool, now: u32) -> bool {
        if seen.serving != serving || seen.events != events {
            *seen = Seen {
                serving,
                events,
                since: now,
                reported: false,
            };
            return false;
        }
        if seen.reported || !in_guest || now.wrapping_sub(seen.since) < HELD_MS {
            return false;
        }
        seen.reported = true;
        true
    }

    /// The check with the live counters; reports when it fires.
    pub fn watch(seen: &mut Seen, serving: u64) {
        let now = host::host().time();
        let events = EVENTS.load(Ordering::Relaxed);
        let in_guest = LAST.load(Ordering::Relaxed) == RETURN;
        if check(seen, serving, events, in_guest, now) {
            let ret = RET.load(Ordering::Relaxed);
            let secs = now.wrapping_sub(seen.since).checked_div(1000).unwrap_or(0);
            log::warn!(
                "turn-held|{ret:#x}: the turn has been in the program's code for {secs} s with no winapi call, another thread waiting"
            );
            crate::crash::report_failure(
                "turn-held",
                &format!(
                    ",\"addr\":\"{ret:#x}\",\"msg\":\"the turn held {secs} s in the program's code (no winapi call) with a thread waiting for it\""
                ),
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn seen(serving: u64, events: u32, since: u32) -> Seen {
            Seen {
                serving,
                events,
                since,
                reported: false,
            }
        }

        /// Held in the program's code past HELD_MS: reported once; a builtin call, a hand-over,
        /// or a holder inside a builtin (a long host call) don't count.
        #[test]
        fn held_reported_once() {
            let mut s = seen(3, 10, 1000);
            assert!(!check(&mut s, 3, 10, true, 1000 + HELD_MS - 1));
            assert!(check(&mut s, 3, 10, true, 1000 + HELD_MS));
            assert!(!check(&mut s, 3, 10, true, 1000 + 3 * HELD_MS));
            // An event: counting starts again.
            assert!(!check(&mut s, 3, 11, true, 1000 + 4 * HELD_MS));
            assert_eq!(s, seen(3, 11, 1000 + 4 * HELD_MS));
            assert!(check(&mut s, 3, 11, true, 1000 + 5 * HELD_MS));
            // The turn moved on.
            let mut s = seen(3, 10, 0);
            assert!(!check(&mut s, 4, 10, true, HELD_MS));
            // Inside a builtin all along: not the program's code.
            let mut s = seen(3, 10, 0);
            assert!(!check(&mut s, 3, 10, false, 2 * HELD_MS));
            // The clock wraps.
            let mut s = seen(3, 10, u32::MAX - 100);
            assert!(check(&mut s, 3, 10, true, HELD_MS));
        }
    }
}

/// Host time (ms, `host().time()`) at which the running thread took the turn.
static TURN_AT: AtomicU32 = AtomicU32::new(0);
/// Turns handed over because the running thread's time slice was used up (THESEUS_THREAD_STATS).
pub static PREEMPTIONS: AtomicU32 = AtomicU32::new(0);

/// The time slice (ms): THESEUS_TIMESLICE_MS, 0 turns preemption off.
///
/// Windows preempts a thread at the end of its quantum (2 clock ticks, ~31 ms, on client
/// systems; more for the foreground process) and at once for a thread of higher priority; Wine
/// runs every thread as a host thread the host kernel preempts (Wine: dlls/ntdll/unix/thread.c
/// NtCreateThreadEx, a pthread per thread). With turns, a thread that computes without blocking
/// kept the turn for as long as it computed: Hitman: Blood Money loads a mission on its main
/// thread for 18-25 s without a blocking call while its loading thread, the one that draws the
/// loading screen (created at THREAD_PRIORITY_HIGHEST, 0x4af07a), waited for its turn the whole
/// time, so the screen stayed black. Here a thread that held the turn for a slice hands it to
/// the threads waiting for it at its next return from a builtin. Thread priorities aren't
/// modelled (SetThreadPriority is a logged stub), so the slice is shorter than Windows's
/// foreground quantum: the waiting thread may be one Windows would have run at once.
pub const TIME_SLICE_MS: u32 = 20;

fn time_slice_ms() -> u32 {
    static MS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        host::env_var("THESEUS_TIMESLICE_MS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(TIME_SLICE_MS)
    })
}

/// Whether a thread that took the turn at `since` (ms) has used up a slice of `slice` ms by
/// `now` (ms, wrapping). A slice of 0: never (preemption off).
fn slice_used(now: u32, since: u32, slice: u32) -> bool {
    slice != 0 && now.wrapping_sub(since) >= slice
}

/// A thread waits for the turn: hand it over if this one's slice is used up. (Deterministic
/// turns have their own quantum, bot.rs.)
#[cold]
#[inline(never)]
fn time_slice() {
    if parked::on() {
        return;
    }
    let now = host::host().time();
    if !slice_used(now, TURN_AT.load(Ordering::Relaxed), time_slice_ms()) {
        return;
    }
    if yield_now() {
        PREEMPTIONS.fetch_add(1, Ordering::Relaxed);
        stats_tick();
    }
}

/// Parallel mode, THESEUS_THREAD_STATS=1: per builtin (outermost entries), the time spent
/// waiting for the lock and holding it (not counting blocking calls inside, which let it go),
/// total and longest, in µs; the top lines with each stats line. Natively the clock is
/// Instant, on the web performance.now() (a call out of wasm: only with the stats on).
mod lock_stats {
    use std::sync::{Mutex, PoisonError};

    thread_local! {
        /// When this thread last took the lock (ns), and how long it has held it since the
        /// outermost `enter` (`acquire` and `release` add each stretch).
        pub static HELD_SINCE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        pub static HELD_NS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// The lock was taken (parallel mode's acquire).
    pub fn took() {
        if on() {
            HELD_SINCE.set(now());
        }
    }

    /// The lock was let go (parallel mode's release).
    pub fn let_go() {
        if on() {
            HELD_NS.set(
                HELD_NS
                    .get()
                    .saturating_add(now().saturating_sub(HELD_SINCE.get())),
            );
        }
    }
    #[derive(Default, Clone, Copy)]
    struct S {
        n: u64,
        wait: u64,
        wait_max: u64,
        hold: u64,
        hold_max: u64,
    }
    static TABLE: Mutex<Vec<(&'static str, S)>> = Mutex::new(Vec::new());

    pub(super) fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| host::env_var("THESEUS_THREAD_STATS").as_deref() == Some("1"))
    }

    /// ns on a monotonic clock (0 when off).
    pub fn now() -> u64 {
        if !on() {
            return 0;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            T0.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
        }
        #[cfg(target_family = "wasm")]
        host::host().real_time_ns()
    }

    fn with(name: &'static str, f: impl FnOnce(&mut S)) {
        if !on() {
            return;
        }
        let mut t = TABLE.lock().unwrap_or_else(PoisonError::into_inner);
        match t.iter_mut().find(|e| std::ptr::eq(e.0, name)) {
            Some(e) => f(&mut e.1),
            None => {
                let mut s = S::default();
                f(&mut s);
                t.push((name, s));
            }
        }
    }

    pub fn waited(name: &'static str, ns: u64) {
        with(name, |s| {
            s.n = s.n.saturating_add(1);
            s.wait = s.wait.saturating_add(ns);
            s.wait_max = s.wait_max.max(ns);
        });
    }

    pub fn held(name: &'static str, ns: u64) {
        with(name, |s| {
            s.hold = s.hold.saturating_add(ns);
            s.hold_max = s.hold_max.max(ns);
        });
    }

    /// The table since the last call: the 6 longest total holds and the 6 longest total waits.
    pub fn report() {
        if !on() {
            return;
        }
        let t = std::mem::take(&mut *TABLE.lock().unwrap_or_else(PoisonError::into_inner));
        let us = |ns: u64| ns.checked_div(1000).unwrap_or(0);
        let line = |(name, s): &(&str, S)| {
            format!(
                "{name} x{} hold {}us (max {}) wait {}us (max {})",
                s.n,
                us(s.hold),
                us(s.hold_max),
                us(s.wait),
                us(s.wait_max)
            )
        };
        let mut by_hold = t.clone();
        by_hold.sort_by_key(|e| std::cmp::Reverse(e.1.hold));
        let mut by_wait = t;
        by_wait.sort_by_key(|e| std::cmp::Reverse(e.1.wait));
        let h: Vec<String> = by_hold.iter().take(6).map(line).collect();
        let w: Vec<String> = by_wait
            .iter()
            .take(6)
            .filter(|e| e.1.wait > 0)
            .map(line)
            .collect();
        log::info!("lock holds: {}", h.join("; "));
        log::info!("lock waits: {}", w.join("; "));
    }
}

/// THESEUS_THREAD_STATS=1: per host thread, how long it waited to get the winapi lock or
/// DirectDraw API lock (parallel mode, `FairLock`'s contended path: re-entries after callbacks
/// and blocking calls included) or the turn (turn mode: the waits for a ticket), how often, and
/// the longest wait; one line with each stats line, the threads that waited most since the last
/// line first. The thread is the host's (Linux: the tid /proc lists, so the line joins a
/// per-thread CPU sample). Nothing is timed with the stats off, and an uncontended lock is never
/// timed.
pub(crate) mod thread_waits {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, PoisonError};

    #[derive(Default)]
    pub struct W {
        pub tid: u64,
        pub n: AtomicU64,
        pub ns: AtomicU64,
        pub max: AtomicU64,
    }

    static ALL: Mutex<Vec<Arc<W>>> = Mutex::new(Vec::new());

    thread_local! {
        static MINE: Arc<W> = {
            let w = Arc::new(W { tid: host_tid(), ..W::default() });
            ALL.lock().unwrap_or_else(PoisonError::into_inner).push(w.clone());
            w
        };
    }

    #[cfg(target_os = "linux")]
    fn host_tid() -> u64 {
        // SAFETY: gettid has no preconditions.
        u64::try_from(unsafe { libc::gettid() }).unwrap_or(0)
    }

    #[cfg(not(target_os = "linux"))]
    fn host_tid() -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Relaxed)
    }

    /// Start timing a wait: a clock reading, or None with the stats off.
    #[inline]
    pub fn start() -> Option<u64> {
        super::lock_stats::on().then(super::lock_stats::now)
    }

    /// The wait that `start` began is over.
    pub fn done(t0: Option<u64>) {
        if let Some(t0) = t0 {
            add(super::lock_stats::now().saturating_sub(t0));
        }
    }

    pub fn add(ns: u64) {
        // At thread exit the thread-local may be gone: that wait isn't counted.
        let _ = MINE.try_with(|w| {
            w.n.fetch_add(1, Relaxed);
            w.ns.fetch_add(ns, Relaxed);
            w.max.fetch_max(ns, Relaxed);
        });
    }

    /// (tid, waits, ns, longest ns) per thread since the last call, most waited first; threads
    /// that ended and have nothing new are dropped.
    pub fn take() -> Vec<(u64, u64, u64, u64)> {
        let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
        let mut v: Vec<_> = all
            .iter()
            .map(|w| {
                (
                    w.tid,
                    w.n.swap(0, Relaxed),
                    w.ns.swap(0, Relaxed),
                    w.max.swap(0, Relaxed),
                )
            })
            .filter(|e| e.1 > 0)
            .collect();
        all.retain(|w| Arc::strong_count(w) > 1);
        v.sort_by_key(|e| std::cmp::Reverse(e.2));
        v
    }

    pub fn report() {
        if !super::lock_stats::on() {
            return;
        }
        let v = take();
        if v.is_empty() {
            return;
        }
        let us = |ns: u64| ns.checked_div(1000).unwrap_or(0);
        let total: u64 = v.iter().fold(0, |a, e| a.saturating_add(e.2));
        let line: Vec<String> = v
            .iter()
            .take(10)
            .map(|(tid, n, ns, max)| format!("{tid} x{n} {}us (max {})", us(*ns), us(*max)))
            .collect();
        log::info!(
            "lock waits by thread ({}us in all): {}",
            us(total),
            line.join("; ")
        );
    }
}

/// Parallel mode: winapi runs guest code (runtime's guest hook): let go of the lock, returning
/// the depth to restore.
fn guest_enter() -> u32 {
    lock_audit::assert_none_held("gil::guest_enter");
    let d = DEPTH.get();
    if d > 0 {
        suspend_before_guest();
        DEPTH.set(0);
        release();
    }
    d
}

/// The guest code returned to winapi: take the lock back.
fn guest_leave(d: u32) {
    if d > 0 {
        acquire();
        DEPTH.set(d);
    }
}

/// Tests: run `f` as guest code runs (parallel mode: without the winapi lock, as runtime's guest
/// hooks leave it), on a thread inside `thread_body`.
#[cfg(any(test, feature = "test-util"))]
pub fn as_guest<R>(f: impl FnOnce() -> R) -> R {
    let d = guest_enter();
    let r = f();
    guest_leave(d);
    r
}

thread_local! {
    /// This host thread runs guest code (the first thread, CreateThread's): host threads of
    /// winapi's own (the dsound mixer) don't, and take their own locks.
    static GUEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Inside `acquire`, the turn just taken.
    static ACQUIRING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// This thread holds the turn (the lock) now: set when `acquire` returns, cleared by
    /// `release`. Unlike DEPTH it is also clear while a blocking call inside winapi has let go.
    static OWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Who holds the turn, for assertions (`owns_turn`): kept in debug and test builds only, and
/// nothing at all in a release build.
///
/// OWN can't answer it. It follows `acquire` and `release`, which is the whole story in
/// parallel mode, but in turn mode the first thread holds the turn from the start without
/// taking it, and deterministic turns go round by ticket (`pass_turn`, `thread_body`) without
/// either. And a `blocking` closure that hands nothing over (no other thread; deterministic
/// turns, where it runs before the turn goes round) still runs where the turn may be gone.
mod owner {
    #[cfg(any(debug_assertions, test))]
    thread_local! {
        /// This thread holds the turn (the lock) now, in either mode.
        static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The `blocking` closures this thread is inside.
        static CLOSURES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// The turn (the lock) was taken, or was let go.
    #[inline(always)]
    pub(super) fn set(_held: bool) {
        #[cfg(any(debug_assertions, test))]
        HELD.set(_held);
    }

    /// `f`, a closure `blocking` runs.
    #[inline(always)]
    pub(super) fn closure<R>(f: impl FnOnce() -> R) -> R {
        #[cfg(any(debug_assertions, test))]
        {
            // Counted down on a panic's way out too (tests catch them).
            struct Inside;
            impl Drop for Inside {
                fn drop(&mut self) {
                    CLOSURES.set(CLOSURES.get().saturating_sub(1));
                }
            }
            CLOSURES.set(CLOSURES.get().saturating_add(1));
            let _inside = Inside;
            f()
        }
        #[cfg(not(any(debug_assertions, test)))]
        f()
    }

    #[cfg(any(debug_assertions, test))]
    pub(super) fn held() -> bool {
        HELD.get() && CLOSURES.get() == 0
    }
}

/// Whether this is a guest thread that holds the turn now (in parallel mode: the winapi
/// lock), so that it may touch what the turn guards. False on a host thread of winapi's own
/// (the dsound mixer, a d3d9 command thread: they never hold it), on a guest thread while it
/// has handed the turn over or, in parallel mode, runs the program's code, and anywhere inside
/// a `blocking` closure, whether or not that call handed the turn over.
///
/// For assertions: it exists in debug and test builds only (`cfg(any(debug_assertions,
/// test))`, as its marks do), so a caller is under the same cfg or in a test.
#[cfg(any(debug_assertions, test))]
pub fn owns_turn() -> bool {
    GUEST.get() && owner::held()
}

/// Install the parallel mode's guest hooks (at load, before any guest code runs).
pub fn install() {
    GUEST.set(true);
    if !parallel() {
        // The first thread holds the turn from the start, with no `acquire`.
        owner::set(true);
    }
    if parallel() && DEPTH.get() == 0 {
        // The first thread is in winapi (loading, then starting the program) until its entry
        // point runs: it holds the lock until then.
        acquire();
        DEPTH.set(1);
    }
    if parallel() {
        // On x86/x86-64 hosts, hardware gives TSO; keep setting atomic_locked(true) at install.
        // On non-TSO hosts (ARM64/Wasm32), keep ATOMIC_LOCKED (@tcir_parallel) at 0 until the
        // first guest thread is spawned (`thread_created`) so single-threaded runs pay zero
        // software-TSO overhead (Layer 1 lazy 0 -> 1 transition).
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        runtime::interrupt::set_atomic_locked(true);
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        if host::env_var("THESEUS_FORCE_PARALLEL").is_some_and(|v| v == "1") {
            runtime::interrupt::set_atomic_locked(true);
        }
        runtime::interrupt::set_guest_hooks(guest_enter, guest_leave);
        runtime::interrupt::set_safepoint_hook(safepoint);
    }
}

/// A loop head of guest code while some thread is suspended by another (runtime::loop_barrier):
/// a thread running guest code without the lock takes it and lets it go, and `acquire` holds it
/// there while it is suspended, as at a winapi call. (In turn mode the other threads are waiting
/// for the turn already, where the same check stops them.)
fn safepoint() {
    // Only a suspended thread stops: the others check their own count, with no lock, and run
    // on (issue 2199: every loop head of every thread took the lock while CRI's ADX thread in
    // Crysis sat suspended).
    if parallel()
        && !OWN.get()
        && !ACQUIRING.get()
        && crate::hooks::own_thread_suspended() != Some(false)
    {
        park_if_suspended();
    }
}

/// The spin-wait hook (tc's `runtime::spin_wait()` in read-only loops): hand the turn over in
/// turn mode; in parallel mode a CPU's PAUSE (the other thread runs anyway). It stays a call
/// either way, which keeps the compiler from hoisting the loop's reads.
pub fn spin() {
    if holding() {
        yield_now();
    } else {
        std::hint::spin_loop();
    }
}

/// Parallel mode: lock acquisitions (outermost winapi entries) and those that waited.
pub static LOCKS: AtomicU32 = AtomicU32::new(0);
pub static CONTENDED: AtomicU32 = AtomicU32::new(0);

/// Threads started besides the first: without any, nothing needs handing over.
static OTHERS: AtomicU32 = AtomicU32::new(0);
/// Threads waiting for their turn (ready to run).
static WAITING: AtomicU32 = AtomicU32::new(0);

/// Turns taken after waiting (hand-overs), and yields that handed over (THESEUS_THREAD_STATS).
pub static HANDOVERS: AtomicU32 = AtomicU32::new(0);
pub static YIELDS: AtomicU32 = AtomicU32::new(0);
/// Blocking calls that handed the turn over (`blocking` with other threads).
pub static BLOCKING: AtomicU32 = AtomicU32::new(0);

/// THESEUS_THREAD_STATS=1: once a second (at a blocking call), the blocking calls, hand-overs
/// and yields since the last line. (user32's PostThreadMessage logs the same with its posts.)
fn stats_tick() {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| host::env_var("THESEUS_THREAD_STATS").as_deref() == Some("1")) {
        return;
    }
    static LAST: AtomicU32 = AtomicU32::new(0);
    let now = host::host().time();
    if now.wrapping_sub(LAST.load(Ordering::Relaxed)) < 1000 {
        return;
    }
    LAST.store(now, Ordering::Relaxed);
    log::info!(
        "turn stats: {} blocking calls, {} hand-overs, {} yields, {} preemptions, {} lock entries ({} waited), {} lock-free calls",
        BLOCKING.swap(0, Ordering::Relaxed),
        HANDOVERS.swap(0, Ordering::Relaxed),
        YIELDS.swap(0, Ordering::Relaxed),
        PREEMPTIONS.swap(0, Ordering::Relaxed),
        LOCKS.swap(0, Ordering::Relaxed),
        CONTENDED.swap(0, Ordering::Relaxed),
        NOLOCK.swap(0, Ordering::Relaxed)
    );
    if parallel() {
        lock_stats::report();
    }
    thread_waits::report();
}

/// The test bots' turn-taking (THESEUS_BOT, bot.rs; x86-64 Linux): deterministic, and
/// forkable (tfork.rs).
///
/// - Threads wait for their turn by parking on a futex word rather than on a Condvar, so the
///   process can fork with each of them stopped at a known point.
/// - Only the thread holding the turn takes tickets: it takes its next one before passing the
///   turn on (`pass_turn`), and a new thread's first ticket is taken by its creator
///   (`thread_created`). The order of turns then depends on the program alone, never on which
///   host thread wakes first.
/// - Nothing blocks the host thread: a wait (`wait_until`) checks its condition each time its
///   turn comes round and passes the turn on otherwise; a sleep is a wait for a time. Time is
///   the virtual clock (THESEUS_VCLOCK): when every thread is waiting and a whole round of turns
///   changed nothing, it moves to the earliest time any of them waits for.
///
/// Together with the virtual clock this makes a run a function of its input (bot.rs steps), so
/// an input trace replays.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod parked {
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Bumped by every hand-over of the turn.
    pub static TURN_SEQ: AtomicU32 = AtomicU32::new(0);

    pub fn on() -> bool {
        crate::tfork::on()
    }

    pub fn wait(seq: &AtomicU32, seen: u32) {
        crate::tfork::park(seq, seen, None);
    }

    pub fn wake(seq: &AtomicU32) {
        seq.fetch_add(1, Ordering::Release);
        unsafe {
            // FUTEX_WAKE | FUTEX_PRIVATE_FLAG, everyone
            libc::syscall(libc::SYS_futex, seq.as_ptr(), 129, i32::MAX);
        }
    }

    pub fn register() {
        crate::tfork::register();
    }

    pub fn unregister() {
        crate::tfork::unregister();
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod parked {
    use std::sync::atomic::AtomicU32;
    pub static TURN_SEQ: AtomicU32 = AtomicU32::new(0);
    pub fn on() -> bool {
        false
    }
    pub fn wait(_: &AtomicU32, _: u32) {}
    pub fn wake(_: &AtomicU32) {}
    pub fn register() {}
    pub fn unregister() {}
}

/// Whether the test bots' turn-taking is on (see `parked`).
pub fn deterministic() -> bool {
    parked::on()
}

/// Wait (parked) until ticket `t` is served.
fn wait_ticket(t: u64) {
    let mut turn = TURN.lock().unwrap();
    // TURN_SEQ is read under the lock, so a hand-over after it changes it.
    while turn.serving != t {
        let seen = parked::TURN_SEQ.load(Ordering::Acquire);
        drop(turn);
        parked::wait(&parked::TURN_SEQ, seen);
        turn = TURN.lock().unwrap();
    }
    owner::set(true);
}

/// Deterministic turns: queue behind the others, then hand the turn to the next in line.
fn pass_turn() {
    owner::set(false);
    let t = {
        let mut turn = TURN.lock().unwrap();
        let t = turn.take();
        turn.advance();
        t
    };
    HANDOVERS.fetch_add(1, Ordering::Relaxed);
    runtime::note_yield(); // the others run until this thread's ticket comes up
    parked::wake(&parked::TURN_SEQ);
    wait_ticket(t);
}

/// Deterministic turns: whether another thread holds a ticket.
fn others_queued() -> bool {
    TURN.lock().unwrap().others_queued()
}

#[cfg(test)]
thread_local! {
    /// Tests: how often this thread took the turn (or the lock).
    pub(crate) static ACQUIRES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

thread_local! {
    // A thread suspended during a host I/O operation must finish releasing its handle/open
    // reservation before it parks (par4-astra 772b00ff7).
    static SUSPEND_ON_RETURN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// With the lock still held, before returning to guest code or calling it back.
#[inline]
fn suspend_before_guest() {
    if SUSPEND_ON_RETURN.get() {
        SUSPEND_ON_RETURN.set(false);
        hold_suspended();
    }
}

fn acquire() {
    acquire_inner(false);
}

fn acquire_inner(finishing_io: bool) {
    #[cfg(test)]
    ACQUIRES.set(ACQUIRES.get() + 1);
    loop {
        if parallel() {
            plock::lock();
            lock_stats::took();
        } else {
            acquire_turn();
        }
        // A thread another one suspended (SuspendThread) runs no further until it's resumed:
        // it stops where it takes the turn back, the next point after which it would run.
        // (It holds the turn here, though DEPTH doesn't count it yet: not a check_held case.)
        ACQUIRING.set(true);
        let suspended = crate::hooks::self_suspended();
        ACQUIRING.set(false);
        if suspended && finishing_io {
            SUSPEND_ON_RETURN.set(true);
        }
        if !suspended || finishing_io {
            OWN.set(true);
            owner::set(true);
            // Running again (trace::LastCall::state): acquire_turn notes it in turn mode, the
            // lock doesn't in parallel mode, and a stall report then showed every thread
            // "blocked" since its first wait.
            crate::trace::note_state(0);
            return;
        }
        let seen = *SIGNALS.lock().unwrap_or_else(PoisonError::into_inner);
        release();
        let signals = SIGNALS.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            SIGNALED
                .wait_while(signals, |s| *s == seen)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

fn acquire_turn() {
    HANDOVERS.fetch_add(1, Ordering::Relaxed);
    crate::trace::note_state(1);
    let mut turn = TURN.lock().unwrap();
    let ticket = turn.take();
    WAITING.fetch_add(1, Ordering::Relaxed);
    // Waiting, check once a second that the holder isn't stuck in its own code (`held`).
    let mut seen = held::Seen::new(turn.serving, host::host().time());
    if turn.serving != ticket && parallel() {
        CONTENDED.fetch_add(1, Ordering::Relaxed);
    }
    let t0 = (turn.serving != ticket).then(thread_waits::start).flatten();
    while turn.serving != ticket {
        let (t, waited) = PASSED
            .wait_timeout(turn, std::time::Duration::from_secs(1))
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        turn = t;
        if waited.timed_out() && turn.serving != ticket {
            held::watch(&mut seen, turn.serving);
        }
    }
    WAITING.fetch_sub(1, Ordering::Relaxed);
    drop(turn);
    thread_waits::done(t0);
    TURN_AT.store(host::host().time(), Ordering::Relaxed);
    crate::trace::note_state(0);
}

/// The calling thread suspended itself (SuspendThread of its own handle): hand the turn over
/// (or park directly when `WINAPI_GIL` is not held in parallel mode) until another thread resumes
/// it.
pub fn hold_suspended() {
    if !threaded() || parked::on() {
        return;
    }
    if !holding() {
        park_if_suspended();
        return;
    }
    release();
    acquire();
}

fn release() {
    OWN.set(false);
    owner::set(false);
    runtime::note_yield(); // the others may run (and write guest memory) until acquire
    if parallel() {
        lock_stats::let_go();
        plock::unlock();
        return;
    }
    TURN.lock().unwrap().advance();
    if parked::on() {
        parked::wake(&parked::TURN_SEQ);
    } else {
        PASSED.notify_all();
    }
}

/// The guest threads that take turns: the first and those started since (`thread_created`),
/// less those that ended or failed to start.
pub fn thread_count() -> u32 {
    OTHERS.load(Ordering::Relaxed).saturating_add(1)
}

/// Whether the turn's lock is free (tfork's check of a fork's child: no thread was copied
/// inside it).
pub fn turn_free() -> bool {
    !matches!(TURN.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

/// Test only: a thread waiting for its turn leaves its futex wait and stays out, blocked on the
/// turn's lock (as a spurious wake-up at the wrong moment would leave it), until the returned
/// guard is dropped. The lock is held throughout, so a fork meanwhile copies it held: torn.
#[cfg(test)]
pub(crate) struct Stall(
    Option<std::sync::mpsc::Sender<()>>,
    Option<std::thread::JoinHandle<()>>,
);

#[cfg(test)]
impl Drop for Stall {
    fn drop(&mut self) {
        drop(self.0.take());
        if let Some(h) = self.1.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
pub(crate) fn stall_waiters() -> Stall {
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let h = std::thread::spawn(move || {
        let turn = TURN.lock().unwrap();
        parked::wake(&parked::TURN_SEQ);
        held_tx.send(()).unwrap();
        // Until the guard goes (its sender dropped).
        let _ = release_rx.recv();
        drop(turn);
    });
    held_rx.recv().unwrap();
    Stall(Some(release_tx), Some(h))
}

/// Whether other threads exist, so that waits hand over the turn.
pub fn threaded() -> bool {
    OTHERS.load(Ordering::Relaxed) != 0
}

/// Run `f`, which may block, with the turn handed to the other threads meanwhile. (With
/// deterministic turns `f` doesn't block: the virtual clock's sleeps return at once. It runs,
/// then the turn goes round.)
pub fn blocking<R>(f: impl FnOnce() -> R) -> R {
    blocking_inner(f, false)
}

/// A host operation with a live file reservation. On reacquiring the lock,
/// complete the I/O and release the reservation before honoring `SuspendThread`.
/// Ordinary waits (including waiting to acquire a reservation) still park.
pub(crate) fn blocking_io<R>(f: impl FnOnce() -> R) -> R {
    blocking_inner(f, true)
}

fn blocking_inner<R>(f: impl FnOnce() -> R, finishing_io: bool) -> R {
    lock_audit::assert_none_held("gil::blocking");
    // `f` is marked on every path (`owns_turn` is false inside it), in release builds nothing.
    let f = || owner::closure(f);
    if !threaded() || !holding() {
        let r = f();
        if parallel() && threaded() && !finishing_io {
            park_if_suspended();
        }
        return r;
    }
    BLOCKING.fetch_add(1, Ordering::Relaxed);
    stats_tick();
    if parked::on() {
        let r = f();
        pass_turn();
        return r;
    }
    release();
    crate::trace::note_state(2);
    let r = f();
    acquire_inner(finishing_io);
    r
}

/// Sleep `ms` (host time) with the turn handed over: Sleep's and the idle wait's sleeps. With
/// deterministic turns, a wait for that time (other threads run meanwhile; the clock moves when
/// all of them wait).
pub fn sleep(ms: u32) {
    lock_audit::assert_none_held("gil::sleep");
    if parked::on() && threaded() {
        let end = host::host().time().wrapping_add(ms);
        wait_until(Some(end), || None::<()>, || None);
        return;
    }
    blocking(|| host::sleep(std::time::Duration::from_millis(ms as u64)));
}

/// Let a thread that waits for its turn run first (Sleep(0), SwitchToThread). True if one
/// did. One load when none waits.
pub fn yield_now() -> bool {
    lock_audit::assert_none_held("gil::yield_now");
    if !holding() {
        std::thread::yield_now();
        return false;
    }
    if parked::on() {
        if !threaded() || !others_queued() {
            return false;
        }
        YIELDS.fetch_add(1, Ordering::Relaxed);
        idle_turn(host::host().time(), None, true);
        pass_turn();
        return true;
    }
    if WAITING.load(Ordering::Relaxed) == 0 {
        return false;
    }
    YIELDS.fetch_add(1, Ordering::Relaxed);
    release();
    if parallel() {
        // The lock isn't fair: let the waiter in before taking it back.
        std::thread::yield_now();
    }
    acquire();
    true
}

/// Eventual-fairness futex mutex (PARALLEL.md stage 2, H130, H135, H136), shared by parallel
/// mode's winapi lock (`plock`) and the unified `ddraw`/`d3d` API lock (`ddraw::API_LOCK`): one
/// word, 0 free, 1 held, 2 held with waiters (the classic futex mutex). Not FIFO: a thread that
/// lets go and comes straight back keeps going, where FIFO tickets handed the lock to a sleeping
/// waiter on every release (a convoy: ~4 µs a builtin when two threads call builtins in a loop).
/// A waiter spins briefly, then notes waiting state (`trace::note_state(1)`,
/// `host::waiting_in_guest`, `thread_waits`) and sleeps on the word: natively a futex (Linux),
/// Darwin `__ulock_wait` (macOS), a Mutex/Condvar waiter slow path (iOS and other native targets),
/// or `memory.atomic.wait32` on the web (workers only: the page never takes it).
///
/// Starvation guard (PARALLEL.md stage 2, parking_lot's eventual fairness): barging lets a
/// thread that calls builtins in a loop take the lock back before a woken waiter runs, every
/// time. A waiter that has slept `starved_ns` asks for the lock (`handoff`), and the next
/// unlock hands it over: the word stays held, as `HANDED | waiter`, and only that waiter takes
/// it. The waiter in the word makes each hand-over's value its own, so a thread that read an
/// earlier hand-over's value and sleeps on it can't miss the wake-up of one to itself.
pub(crate) use plock::FairLock;

mod plock {
    use super::{CONTENDED, WAITING};
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    /// Spins before sleeping: winapi calls are mostly short.
    const SPINS: u32 = 100;
    /// WORD `HANDED | me`: handed over by unlock to waiter `me`, which takes it as held (2).
    const HANDED: u32 = 1 << 31;
    /// Default time a waiter sleeps before requesting direct hand-off (2 ms; tests may lower it).
    const DEFAULT_STARVED_NS: u64 = 2_000_000;

    /// This thread's id for `handoff`, the handed-over word, and debug ownership checks
    /// (31 bits, never 0).
    fn me() -> u32 {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        thread_local! {
            static ME: u32 = (NEXT.fetch_add(1, Ordering::Relaxed) & !HANDED).max(1);
        }
        ME.with(|m| *m)
    }

    #[cfg(not(target_family = "wasm"))]
    fn clock_ns() -> u64 {
        static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
    }

    #[cfg(target_family = "wasm")]
    fn clock_ns() -> u64 {
        host::host().real_time_ns()
    }

    /// Reusable 3-state futex mutex with eventual-fairness hand-off and waiting-state tracking.
    /// When `TRACK_GIL` is true, updates `gil::CONTENDED` and `gil::WAITING` (for `WINAPI_GIL`).
    pub(crate) struct FairLock<const TRACK_GIL: bool = false> {
        word: AtomicU32,
        /// A starving waiter's `me`, asking the next unlock to hand it the lock; 0: none asked.
        handoff: AtomicU32,
        /// How long a waiter sleeps before it asks for hand-off (2 ms; tests may lower it).
        pub(crate) starved_ns: AtomicU64,
        /// Hand-overs so far.
        pub(crate) handoffs: AtomicU64,
        #[cfg(test)]
        pub(crate) wakes: AtomicU64,
        #[cfg(any(debug_assertions, test))]
        owner: AtomicU32,
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        park: condvar_wait::Park,
    }

    impl<const TRACK_GIL: bool> FairLock<TRACK_GIL> {
        pub(crate) const fn new() -> Self {
            Self {
                word: AtomicU32::new(0),
                handoff: AtomicU32::new(0),
                starved_ns: AtomicU64::new(DEFAULT_STARVED_NS),
                handoffs: AtomicU64::new(0),
                #[cfg(test)]
                wakes: AtomicU64::new(0),
                #[cfg(any(debug_assertions, test))]
                owner: AtomicU32::new(0),
                #[cfg(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    target_family = "wasm"
                )))]
                park: condvar_wait::Park::new(),
            }
        }

        #[inline(always)]
        pub(crate) fn lock(&self) {
            if self
                .word
                .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                self.lock_slow();
            }
            #[cfg(any(debug_assertions, test))]
            self.owner.store(me(), Ordering::Relaxed);
        }

        #[cold]
        #[inline(never)]
        fn lock_slow(&self) {
            if TRACK_GIL {
                CONTENDED.fetch_add(1, Ordering::Relaxed);
            }
            let t0 = super::thread_waits::start();
            for _ in 0..SPINS {
                std::hint::spin_loop();
                if self.word.load(Ordering::Relaxed) == 0
                    && self
                        .word
                        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                        .is_ok()
                {
                    super::thread_waits::done(t0);
                    return;
                }
            }
            if TRACK_GIL {
                WAITING.fetch_add(1, Ordering::Relaxed);
            }
            // Waiting for the lock (trace::LastCall::state 1, as turn mode's acquire_turn notes a
            // wait for the turn): a stall report shows a thread stuck here as such, not as running
            // or blocked. Only once the spins gave up, so the fast path and short waits pay nothing.
            crate::trace::note_state(1);
            // Counted as waiting, not as the thread's work (the web's per-frame worker time, host
            // frameclock.rs; issue 2641). Only past the spins: the fast path pays nothing.
            host::waiting_in_guest(|| {
                let me = me();
                let since = clock_ns();
                let mut asked = false;
                loop {
                    let w = self.word.load(Ordering::Acquire);
                    if w == HANDED | me {
                        // Held, with waiters maybe still asleep: the next unlock wakes one.
                        self.word.store(2, Ordering::Relaxed);
                        break;
                    } else if w & HANDED == 0 && w != 2 {
                        // Free: take it, marked as having waiters (others may sleep). Held: mark it.
                        if self
                            .word
                            .compare_exchange(w, 2, Ordering::Acquire, Ordering::Relaxed)
                            .is_err()
                        {
                            continue;
                        }
                        if w == 0 {
                            break;
                        }
                    }
                    // Handed to another: sleep on that value (it takes the lock as 2, so its unlock
                    // wakes one).
                    self.wait(if w & HANDED != 0 { w } else { 2 });
                    if !asked
                        && clock_ns().saturating_sub(since)
                            >= self.starved_ns.load(Ordering::Relaxed)
                    {
                        asked = self
                            .handoff
                            .compare_exchange(0, me, Ordering::Relaxed, Ordering::Relaxed)
                            .is_ok();
                    }
                }
                // Taken without the hand-over: nobody else unlocked since, so nobody took the request.
                if asked {
                    let _ =
                        self.handoff
                            .compare_exchange(me, 0, Ordering::Relaxed, Ordering::Relaxed);
                }
            });
            if TRACK_GIL {
                WAITING.fetch_sub(1, Ordering::Relaxed);
            } else {
                // Running again: `gil::acquire` notes state 0 for `TRACK_GIL`, while standalone
                // `FairLock` callers (e.g. `ddraw::API_LOCK`) do not pass through `gil::acquire`.
                crate::trace::note_state(0);
            }
            super::thread_waits::done(t0);
        }

        #[inline(always)]
        pub(crate) fn unlock(&self) {
            #[cfg(any(debug_assertions, test))]
            {
                let caller = me();
                let prev = self.owner.swap(0, Ordering::Relaxed);
                debug_assert_eq!(
                    prev, caller,
                    "FairLock::unlock by non-owner thread (owner={prev}, caller={caller})"
                );
            }
            if self.handoff.load(Ordering::Relaxed) != 0 {
                self.hand_off();
            } else {
                let old = self.word.swap(0, Ordering::Release);
                #[cfg(any(debug_assertions, test))]
                debug_assert_ne!(old, 0, "FairLock::unlock on an already-free lock");
                if old == 2 {
                    self.wake_one();
                }
            }
        }

        /// A starving waiter asked: it gets the lock without it ever being free.
        #[cold]
        #[inline(never)]
        fn hand_off(&self) {
            let to = self.handoff.swap(0, Ordering::Relaxed);
            if to == 0 {
                let old = self.word.swap(0, Ordering::Release);
                #[cfg(any(debug_assertions, test))]
                debug_assert_ne!(old, 0, "FairLock::hand_off on an already-free lock");
                if old == 2 {
                    self.wake_one();
                }
                return;
            }
            self.handoffs.fetch_add(1, Ordering::Relaxed);
            // Release: what this holder wrote is the new holder's to read (it loads word Acquire).
            self.word.store(HANDED | to, Ordering::Release);
            // Every sleeper: the futex can't wake a chosen one. Rare (a waiter starved 2 ms).
            self.wake_all();
        }

        #[cfg(test)]
        pub(crate) fn is_contended(&self) -> bool {
            self.word.load(Ordering::Acquire) == 2
        }

        #[cfg(target_os = "linux")]
        fn wait(&self, val: u32) {
            unsafe {
                // FUTEX_WAIT | FUTEX_PRIVATE_FLAG
                libc::syscall(
                    libc::SYS_futex,
                    self.word.as_ptr(),
                    128,
                    val,
                    std::ptr::null::<libc::timespec>(),
                );
            }
        }

        #[cfg(target_os = "linux")]
        fn wake_one(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            unsafe {
                // FUTEX_WAKE | FUTEX_PRIVATE_FLAG
                libc::syscall(libc::SYS_futex, self.word.as_ptr(), 129, 1);
            }
        }

        #[cfg(target_os = "linux")]
        fn wake_all(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            unsafe {
                // FUTEX_WAKE | FUTEX_PRIVATE_FLAG
                libc::syscall(libc::SYS_futex, self.word.as_ptr(), 129, i32::MAX);
            }
        }

        #[cfg(target_os = "macos")]
        fn wait(&self, val: u32) {
            // SAFETY: self.word is a static 4-byte-aligned AtomicU32; UL_COMPARE_AND_WAIT compares
            // *(u32 *)addr == (u32)value atomically in the kernel.
            unsafe {
                let _ = macos_ulock::__ulock_wait(
                    macos_ulock::UL_COMPARE_AND_WAIT | macos_ulock::ULF_NO_ERRNO,
                    self.word.as_ptr().cast::<std::ffi::c_void>(),
                    u64::from(val),
                    0,
                );
            }
        }

        #[cfg(target_os = "macos")]
        fn wake_one(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            let _ = retry_eintr(|| unsafe {
                macos_ulock::__ulock_wake(
                    macos_ulock::UL_COMPARE_AND_WAIT | macos_ulock::ULF_NO_ERRNO,
                    self.word.as_ptr().cast::<std::ffi::c_void>(),
                    0,
                )
            });
        }

        #[cfg(target_os = "macos")]
        fn wake_all(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            let _ = retry_eintr(|| unsafe {
                macos_ulock::__ulock_wake(
                    macos_ulock::UL_COMPARE_AND_WAIT
                        | macos_ulock::ULF_WAKE_ALL
                        | macos_ulock::ULF_NO_ERRNO,
                    self.word.as_ptr().cast::<std::ffi::c_void>(),
                    0,
                )
            });
        }

        #[cfg(target_family = "wasm")]
        fn wait(&self, val: u32) {
            // Woken by unlock's notify, or after 10 ms to look again.
            host::word_wait(&self.word, val, 10_000_000);
        }

        #[cfg(target_family = "wasm")]
        fn wake_one(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            host::word_wake(&self.word, 1);
        }

        #[cfg(target_family = "wasm")]
        fn wake_all(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            host::word_wake(&self.word, u32::MAX);
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        fn wait(&self, val: u32) {
            self.park.wait(&self.word, val);
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        fn wake_one(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            self.park.wake_one();
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_family = "wasm")))]
        fn wake_all(&self) {
            #[cfg(test)]
            self.wakes.fetch_add(1, Ordering::Relaxed);
            self.park.wake_all();
        }
    }

    static LOCK: FairLock<true> = FairLock::new();
    /// How long a waiter sleeps before it asks (2 ms; tests lower it).
    #[cfg(test)]
    pub static STARVED_NS: &AtomicU64 = &LOCK.starved_ns;
    /// Hand-overs so far.
    #[cfg(test)]
    pub static HANDOFFS: &AtomicU64 = &LOCK.handoffs;

    #[inline]
    pub fn lock() {
        LOCK.lock();
    }

    #[inline]
    pub fn unlock() {
        LOCK.unlock();
    }

    #[cfg(target_os = "macos")]
    mod macos_ulock {
        use std::ffi::c_void;

        // Darwin <sys/ulock.h> constants (32-bit compare-and-wait, no errno mutation).
        pub const UL_COMPARE_AND_WAIT: u32 = 1;
        pub const ULF_WAKE_ALL: u32 = 0x0000_0100;
        pub const ULF_NO_ERRNO: u32 = 0x0100_0000;

        unsafe extern "C" {
            pub fn __ulock_wait(operation: u32, addr: *mut c_void, value: u64, timeout: u32)
            -> i32;
            pub fn __ulock_wake(operation: u32, addr: *mut c_void, wake_value: u64) -> i32;
        }
    }

    #[cfg(any(target_os = "macos", all(test, unix)))]
    pub(super) fn retry_eintr(mut f: impl FnMut() -> i32) -> i32 {
        loop {
            let r = f();
            if r != -libc::EINTR {
                return r;
            }
        }
    }

    /// Mutex/Condvar futex-compatible slow path for iOS/iPadOS (App Store compliant, no private
    /// `__ulock_wait` syscall) and any other non-Linux/non-macOS/non-Wasm target. Also compiled
    /// under `#[cfg(test)]` so Linux/macOS test runs verify zero lost wakeups.
    #[cfg(any(
        test,
        not(any(target_os = "linux", target_os = "macos", target_family = "wasm"))
    ))]
    pub(super) mod condvar_wait {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::{Condvar, Mutex, PoisonError};

        pub struct Park {
            mu: Mutex<()>,
            cv: Condvar,
        }

        impl Park {
            pub const fn new() -> Self {
                Self {
                    mu: Mutex::new(()),
                    cv: Condvar::new(),
                }
            }

            pub fn wait(&self, word: &AtomicU32, val: u32) {
                let guard = self.mu.lock().unwrap_or_else(PoisonError::into_inner);
                if word.load(Ordering::Acquire) == val {
                    drop(self.cv.wait(guard).unwrap_or_else(PoisonError::into_inner));
                }
            }

            pub fn wake_one(&self) {
                let _guard = self.mu.lock().unwrap_or_else(PoisonError::into_inner);
                self.cv.notify_one();
            }

            pub fn wake_all(&self) {
                let _guard = self.mu.lock().unwrap_or_else(PoisonError::into_inner);
                self.cv.notify_all();
            }
        }
    }
}

/// Deterministic turns: hand-overs in a row by threads with nothing to do (a wait that isn't
/// over, a yield), the earliest time a waiter among them waits for (ms, u32::MAX for none), and
/// whether one of them only yielded (it may be spinning on the clock).
static IDLE_TURNS: AtomicU32 = AtomicU32::new(0);
static ROUND_MIN: AtomicU32 = AtomicU32::new(u32::MAX);
static ROUND_SPUN: AtomicU32 = AtomicU32::new(0);

/// Deterministic turns: the thread holding the turn has nothing to do: it waits until
/// `wake_at` (None: for good), or only yields (`spin`). Once a whole round of turns had nothing
/// to do, the virtual clock moves on: to the earliest end of a wait, or by 1 ms if a thread
/// only yields (it may be watching the clock) or none waits for a time.
fn idle_turn(now: u32, wake_at: Option<u32>, spin: bool) {
    if let Some(w) = wake_at {
        let min = ROUND_MIN.load(Ordering::Relaxed);
        if min == u32::MAX || (w.wrapping_sub(min) as i32) < 0 {
            ROUND_MIN.store(w, Ordering::Relaxed);
        }
    }
    if spin {
        ROUND_SPUN.store(1, Ordering::Relaxed);
    }
    let total = OTHERS.load(Ordering::Relaxed) + 1;
    if IDLE_TURNS.fetch_add(1, Ordering::Relaxed) + 1 < total {
        return;
    }
    let to = ROUND_MIN.swap(u32::MAX, Ordering::Relaxed);
    let spun = ROUND_SPUN.swap(0, Ordering::Relaxed) != 0;
    IDLE_TURNS.store(0, Ordering::Relaxed);
    let ahead = if to == u32::MAX {
        1
    } else {
        (to.wrapping_sub(now) as i32).max(1)
    };
    let ms = if spun { ahead.min(1) } else { ahead };
    host::vclock::advance(std::time::Duration::from_millis(ms as u64));
}

/// Deterministic turns: the thread holding the turn ran a quantum of guest code (bot.rs's
/// virtual CPU): the next thread in line runs. That thread had work to do, so the idle round
/// starts over: the clock doesn't jump to a waiter's time while another thread computes.
pub fn preempt() {
    if parked::on() && threaded() && others_queued() {
        progress();
        pass_turn();
    }
}

/// Deterministic turns: the program did something (a frame was presented, a wait ended), so
/// the idle round starts over.
pub fn progress() {
    IDLE_TURNS.store(0, Ordering::Relaxed);
    ROUND_SPUN.store(0, Ordering::Relaxed);
}

/// Counts state changes that can end a wait (see `wait_until`): an event set, a lock left, a
/// thread ended. Waiters sleep until it moves.
static SIGNALS: Mutex<u64> = Mutex::new(0);
static SIGNALED: Condvar = Condvar::new();
/// Threads currently inside `wait_until` (listening on global `SIGNALS`/`SIGNALED`). When 0 in
/// parallel mode, per-object waitable sync notifications skip global `SIGNALS` broadcasts.
static SIGNAL_WAITERS: AtomicU32 = AtomicU32::new(0);

#[inline]
pub fn has_signal_waiters() -> bool {
    SIGNAL_WAITERS.load(Ordering::SeqCst) != 0
}

/// Something a waiter may be waiting for changed: wake them all to look again (under their turn).
///
/// Also with one guest thread: a host thread (the web build's dsound mixer, dsound.rs top_up ->
/// signal_events) sets events outside the turns, and that thread's wait must see it (issue 1740).
pub fn signal() {
    if parked::on() && threaded() {
        // Waiters look again at each turn.
        return;
    }
    // A host thread (the dsound mixer, signal_event) gets here too: a poisoned count is
    // still a count.
    let mut signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
    *signals = signals.wrapping_add(1);
    drop(signals);
    SIGNALED.notify_all();
}

/// A test's stand-in for a host thread (signal_event) acting between a wait's `ready` and its
/// deadline check: run once, after the next `ready` that says no.
#[cfg(test)]
pub(crate) mod after_ready {
    thread_local! {
        static HOOK: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
    }

    pub(crate) fn set(hook: fn()) {
        HOOK.with(|h| h.set(Some(hook)));
    }

    pub(super) fn run() {
        if let Some(hook) = HOOK.with(|h| h.take()) {
            hook();
        }
    }
}

/// Wait until `ready` gives a value, or until host time `deadline` (ms, `host().time()`), with
/// the turn handed over meanwhile. `ready` runs with the turn held; it claims what it waits
/// for (takes the lock, resets the event) as it says yes. `next_wake` caps each sleep (ms from
/// now): due timer callbacks are the caller's to run in `ready`.
///
/// Wake-ups are rechecked: `signal` wakes every waiter.
pub fn wait_until<T>(
    deadline: Option<u32>,
    mut ready: impl FnMut() -> Option<T>,
    next_wake: impl Fn() -> Option<u32>,
) -> Option<T> {
    lock_audit::assert_none_held("gil::wait_until");
    /// Deterministic turns: this thread counts as waiting until it returns.
    struct Waiting(bool);
    impl Drop for Waiting {
        fn drop(&mut self) {
            if self.0 {
                progress();
            }
        }
    }
    let mut waiting = Waiting(false);
    struct SignalWaiter;
    impl Drop for SignalWaiter {
        fn drop(&mut self) {
            SIGNAL_WAITERS.fetch_sub(1, Ordering::SeqCst);
        }
    }
    SIGNAL_WAITERS.fetch_add(1, Ordering::SeqCst);
    let _signal_waiter = SignalWaiter;
    // The one-thread wait forever has said so (once a wait: each host signal looks again).
    let mut warned = false;
    loop {
        // A thread another one terminated stops here, before it claims anything it waited for.
        crate::hooks::stop_if_terminated();
        // Read before `ready`: a signal between `ready` and the sleep below ends the sleep
        // (issue 1740).
        let seen = *SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = ready() {
            return Some(v);
        }
        #[cfg(test)]
        after_ready::run();
        let now = host::host().time();
        let left = match deadline {
            Some(d) => {
                let left = d.wrapping_sub(now) as i32;
                if left <= 0 {
                    return None;
                }
                Some(left as u32)
            }
            None => None,
        };
        let cap = match (left, next_wake()) {
            (Some(a), Some(b)) => Some(a.min(b.max(1))),
            (a, b) => a.or(b.map(|b| b.max(1))),
        };
        if !threaded() {
            // No other guest thread: time (a deadline, a timer callback) or a host thread's
            // `signal` (the web dsound mixer, issue 1740) changes something. The virtual clock
            // moves only through host::sleep, and no host thread signals under it (the mixer
            // isn't started, dsound.rs).
            if host::vclock::on() {
                match cap {
                    Some(ms) => host::sleep(std::time::Duration::from_millis(ms as u64)),
                    None => {
                        log::warn!("wait with no other thread and no timeout: waiting forever");
                        loop {
                            host::sleep(std::time::Duration::from_secs(3600));
                        }
                    }
                }
                continue;
            }
            if cap.is_none() && !std::mem::replace(&mut warned, true) {
                log::warn!(
                    "wait with no other thread and no timeout: waiting forever unless a host thread signals"
                );
            }
            // Counted as waiting (the web's frame_busy_ms, host frameclock.rs note_wait).
            host::waiting(|| {
                let signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
                match cap {
                    None => drop(
                        SIGNALED
                            .wait_while(signals, |s| *s == seen)
                            .unwrap_or_else(|e| e.into_inner()),
                    ),
                    Some(ms) => drop(timed_wait(signals, seen, ms)),
                }
            });
            continue;
        }
        if parked::on() {
            // Deterministic turns (see `parked`): look again at the next turn. A bot step's
            // time can run out here too: when every thread waits for good (a deadlock), the
            // clock moves only through these waits.
            crate::bot::tick();
            waiting.0 = true;
            idle_turn(now, cap.map(|ms| now.wrapping_add(ms)), false);
            pass_turn();
            continue;
        }
        // Counted as waiting, as the single-thread wait above is (issue 2641); taking the lock
        // back afterwards counts its own wait (plock::lock_slow).
        blocking(|| {
            host::waiting_in_guest(|| {
                let signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
                match cap {
                    None => drop(
                        SIGNALED
                            .wait_while(signals, |s| *s == seen)
                            .unwrap_or_else(|e| e.into_inner()),
                    ),
                    Some(ms) => drop(timed_wait(signals, seen, ms)),
                }
            })
        });
    }
}

/// Wait on SIGNALED for a change from `seen`, at most `ms`, timed by the host's clock (std's
/// Instant isn't there on the web; Condvar's timeout works from the atomics wait).
fn timed_wait(
    mut signals: std::sync::MutexGuard<'static, u64>,
    seen: u64,
    ms: u32,
) -> std::sync::MutexGuard<'static, u64> {
    let end = host::host().time().wrapping_add(ms);
    while *signals == seen {
        let left = end.wrapping_sub(host::host().time()) as i32;
        if left <= 0 {
            break;
        }
        signals = SIGNALED
            .wait_timeout(signals, std::time::Duration::from_millis(left as u64))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    signals
}

/// The body of a new thread: it waits for its turn, and hands it over when it ends (natively
/// also by a panic; on the web a panic aborts and ends the program).
pub fn thread_body(ticket: u64, body: impl FnOnce()) {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            parked::unregister();
            OTHERS.fetch_sub(1, Ordering::Relaxed);
            if holding() {
                DEPTH.set(0);
                release();
            }
        }
    }
    parked::register();
    GUEST.set(true);
    if parked::on() {
        wait_ticket(ticket);
    } else {
        acquire();
        if parallel() {
            // The thread's start in winapi holds the lock; its body (call_guest) lets go.
            DEPTH.set(1);
        }
    }
    let _done = Done;
    // The thread's entry point: the program's code (`held`), as at a builtin's return.
    held::event(held::RETURN);
    body();
}

/// A thread ends without returning through `thread_body` (ExitThread deep in its stack): hand
/// over for good. The caller then never runs guest code again.
pub fn thread_gone() {
    parked::unregister();
    OTHERS.fetch_sub(1, Ordering::Relaxed);
    if holding() {
        DEPTH.set(0);
        release();
    }
}

/// Called before a thread starts (so `blocking` hands over from then on), and
/// `thread_failed` if it couldn't.
/// The program's first thread, at its start: parkable when the bots are on.
pub fn first_thread() {
    parked::register();
}

/// Returns the new thread's first ticket with deterministic turns (taken now, by the creator,
/// which holds the turn; see `parked`), for `thread_body`.
pub fn thread_created() -> u64 {
    if parallel() {
        // Layer 1 lazy 0 -> 1 transition on non-TSO hosts (SeqCst before host::spawn_thread so
        // both parent and child immediately see @tcir_parallel == 1).
        runtime::interrupt::set_atomic_locked(true);
    }
    OTHERS.fetch_add(1, Ordering::Relaxed);
    if !parked::on() {
        return 0;
    }
    TURN.lock().unwrap().take()
}

/// The thread `thread_created` gave `ticket` to didn't start: with deterministic turns its
/// ticket is retired, or the turn would stop there for good.
pub fn thread_failed(ticket: u64) {
    OTHERS.fetch_sub(1, Ordering::Relaxed);
    if parked::on() {
        TURN.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retire(ticket);
    }
}

#[cfg(test)]
mod tests {
    use super::Turn;
    use crate::test_util::in_own_process;

    fn nested_entries(parallel: bool) {
        // SAFETY: in its own process, before starting the watchdog.
        unsafe {
            envvar::set_var(
                "THESEUS_THREADS",
                if parallel { "parallel" } else { "turn" },
            )
        };
        watchdog(20);
        assert_eq!(super::parallel(), parallel);
        let acquired = super::ACQUIRES.get();
        let yielded = runtime::yields();
        let outer = super::enter("outer");
        assert_eq!(super::DEPTH.get(), u32::from(parallel));
        let inner = super::enter("inner");
        assert_eq!(super::DEPTH.get(), 2 * u32::from(parallel));
        assert_eq!(super::ACQUIRES.get() - acquired, u64::from(parallel));
        drop(inner);
        assert_eq!(super::DEPTH.get(), u32::from(parallel));
        assert_eq!(super::OWN.get(), parallel);
        assert_eq!(runtime::yields(), yielded);
        drop(outer);
        assert_eq!(super::DEPTH.get(), 0);
        assert!(!super::OWN.get());
        assert_eq!(runtime::yields() - yielded, u64::from(parallel));
    }

    #[test]
    fn nested_turn_entries_leave_the_turn_held() {
        in_own_process(
            "gil::tests::nested_turn_entries_leave_the_turn_held",
            || {
                nested_entries(false);
            },
        );
    }

    #[test]
    fn nested_parallel_entries_lock_once() {
        in_own_process("gil::tests::nested_parallel_entries_lock_once", || {
            nested_entries(true);
        });
    }

    /// Layer 1 lazy 0 -> 1 transition: in parallel mode on non-TSO hosts, `atomic_locked()`
    /// stays false after `install()` until the first `thread_created()`, then flips to true.
    /// On x86/x86-64 it is already true after `install()`.
    #[test]
    fn lazy_parallel_transition_on_first_thread() {
        in_own_process(
            "gil::tests::lazy_parallel_transition_on_first_thread",
            || {
                // SAFETY: in its own process, before starting the watchdog.
                unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
                watchdog(20);
                if !cfg!(any(target_arch = "x86", target_arch = "x86_64")) && !runtime::TSO_ATOMIC {
                    // H105: non-x86 hosts without software TSO refuse THESEUS_THREADS=parallel.
                    assert!(!super::parallel());
                    return;
                }
                assert!(super::parallel());
                super::install();
                if cfg!(any(target_arch = "x86", target_arch = "x86_64")) {
                    assert!(runtime::interrupt::atomic_locked());
                } else {
                    assert!(
                        !runtime::interrupt::atomic_locked(),
                        "non-TSO host must stay at @tcir_parallel == 0 before first CreateThread"
                    );
                }
                let ticket = super::thread_created();
                assert!(
                    runtime::interrupt::atomic_locked(),
                    "@tcir_parallel must be 1 after first thread_created()"
                );
                super::thread_failed(ticket);
                assert!(
                    runtime::interrupt::atomic_locked(),
                    "@tcir_parallel stays 1 monotonically"
                );
            },
        );
    }

    /// Ends the test process if it deadlocks: the turn never comes back.
    fn watchdog(secs: u64) {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            eprintln!("deadlocked");
            std::process::exit(3);
        });
    }

    /// With deterministic turns, a thread whose spawn failed (`thread_failed`) mustn't leave the
    /// turn on its ticket: the creator, and a thread started after it, still get theirs.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn failed_spawn_does_not_deadlock() {
        in_own_process("gil::tests::failed_spawn_does_not_deadlock", || {
            watchdog(20);
            crate::tfork::enable();
            super::first_thread();
            let failed = super::thread_created();
            super::thread_failed(failed);
            let ticket = super::thread_created();
            let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let r = ran.clone();
            let t = std::thread::spawn(move || {
                super::thread_body(ticket, || {
                    r.store(true, std::sync::atomic::Ordering::SeqCst)
                })
            });
            // Hand the turn over: the started thread runs and ends, and it comes back.
            super::blocking(|| ());
            t.join().unwrap();
            assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
        });
    }

    /// THESEUS_DETERMINISTIC=1 takes turns whatever THESEUS_THREADS says (issue 2480): threads
    /// running in parallel would interleave in host order.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn deterministic_switch_overrides_parallel() {
        in_own_process(
            "gil::tests::deterministic_switch_overrides_parallel",
            || {
                unsafe {
                    envvar::remove_var("THESEUS_BOT");
                    envvar::set_var("THESEUS_THREADS", "parallel");
                    envvar::set_var("THESEUS_DETERMINISTIC", "1");
                }
                assert!(!super::parallel());
            },
        );
    }

    /// THESEUS_DETERMINISTIC=0 is off: THESEUS_THREADS=parallel stays parallel.
    #[test]
    fn deterministic_zero_keeps_parallel() {
        in_own_process("gil::tests::deterministic_zero_keeps_parallel", || {
            unsafe {
                envvar::remove_var("THESEUS_BOT");
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_DETERMINISTIC", "0");
            }
            assert!(!super::deterministic_asked());
            assert!(super::parallel());
        });
    }

    /// A thread that never started (`thread_failed`) mustn't leave the turn stuck on its ticket.
    #[test]
    fn failed_thread_ticket_is_retired() {
        // The creator holds ticket 0 and takes ticket 1 for a thread that fails to start.
        let mut turn = Turn::new();
        let failed = turn.take();
        turn.retire(failed);
        assert!(!turn.others_queued());
        // The creator passes the turn: it takes its next ticket and gets it straight back.
        let t = turn.take();
        turn.advance();
        assert_eq!(turn.serving, t);
    }

    /// With deterministic turns, a thread that runs out its quantum (`preempt`) had work to do:
    /// a waiter's turns while it computes aren't a round of idle turns, so the virtual clock
    /// doesn't jump to the waiter's time.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn preemption_is_not_an_idle_turn() {
        in_own_process("gil::tests::preemption_is_not_an_idle_turn", || {
            unsafe { envvar::set_var("THESEUS_VCLOCK", "1") };
            assert!(host::vclock::on());
            watchdog(20);
            crate::tfork::enable();
            super::first_thread();
            let ticket = super::thread_created();
            let start = host::host().time();
            // The latest clock reading the busy thread saw between its quanta.
            let latest = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(start));
            let l = latest.clone();
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let d = done.clone();
            let t = std::thread::spawn(move || {
                super::thread_body(ticket, || {
                    for _ in 0..10 {
                        l.store(host::host().time(), std::sync::atomic::Ordering::SeqCst);
                        super::preempt();
                    }
                    d.store(true, std::sync::atomic::Ordering::SeqCst);
                })
            });
            // This thread waits for 1 s while the other one computes, then lets it finish.
            super::sleep(1000);
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                super::yield_now();
            }
            t.join().unwrap();
            let busy = latest.load(std::sync::atomic::Ordering::SeqCst);
            assert!(
                busy.wrapping_sub(start) < 1000,
                "the clock reached the waiter's time while the other thread was busy: {} ms",
                busy.wrapping_sub(start)
            );
        });
    }

    #[test]
    fn time_slice_is_used_up_after_its_length() {
        assert!(!super::slice_used(1019, 1000, 20));
        assert!(super::slice_used(1020, 1000, 20));
        // Host time wraps.
        assert!(super::slice_used(5, u32::MAX - 20, 20));
        assert!(!super::slice_used(5, u32::MAX - 5, 20));
        // 0: preemption off.
        assert!(!super::slice_used(u32::MAX / 2, 0, 0));
    }

    /// A thread that computes without blocking, returning from builtins (`enter` guards), while
    /// another waits for the turn: runs `spin_ms` and says whether the other thread ran meanwhile.
    fn waiter_runs_during_busy_thread(spin_ms: u32) -> bool {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        watchdog(20);
        let ticket = super::thread_created();
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        let t = std::thread::spawn(move || super::thread_body(ticket, || r.store(true, SeqCst)));
        // The other thread waits for its turn.
        while super::WAITING.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        let start = host::host().time();
        let mut ran_meanwhile = false;
        while host::host().time().wrapping_sub(start) < spin_ms {
            drop(super::enter("busy"));
            if ran.load(SeqCst) {
                ran_meanwhile = true;
                break;
            }
        }
        // Let it finish either way.
        super::blocking(|| ());
        t.join().unwrap();
        assert!(ran.load(SeqCst));
        ran_meanwhile
    }

    /// Hitman: Blood Money's mission load: the main thread computes for many seconds without
    /// blocking while the loading screen's thread waits for its turn. It gets it once the
    /// main thread's slice is used up, at the main thread's next return from a builtin.
    #[test]
    fn busy_thread_is_preempted_after_its_slice() {
        in_own_process(
            "gil::tests::busy_thread_is_preempted_after_its_slice",
            || {
                // SAFETY: private process before any guest thread starts.
                unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
                assert!(waiter_runs_during_busy_thread(2000));
            },
        );
    }

    /// THESEUS_TIMESLICE_MS=0: no preemption (the turn only changes hands at blocking calls).
    #[test]
    fn time_slice_zero_turns_preemption_off() {
        in_own_process("gil::tests::time_slice_zero_turns_preemption_off", || {
            // SAFETY: private process before any guest thread starts.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "turn");
                envvar::set_var("THESEUS_TIMESLICE_MS", "0");
            }
            assert!(!waiter_runs_during_busy_thread(300));
        });
    }

    /// `runtime::yields()` moves when this thread hands the turn or lock over (jit lib.rs `ext`
    /// checks the region's code after a builtin then: other guest threads may have written it).
    /// Another thread loops on `blocking` until told to stop, so `yield_now` has a waiter.
    /// Asserts that `blocking` and `yield_now` both move it, then lets the other thread end.
    fn yields_move_when_handing_over(parked: bool) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        // A hang guard only (issue 2548): nothing below is timed, the waits are for states,
        // and at a load of about nproc (buildq's nice 10, CPUWeight=1) a thread can go
        // unscheduled for seconds. Below in_own_process's 300 s limit.
        watchdog(60);
        if parked {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            crate::tfork::enable();
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            unreachable!("parked turns are only supported on linux x86_64");
        }
        super::first_thread();
        // Parallel mode: this thread is in winapi, holding the lock.
        let held = super::parallel().then(|| super::enter("test"));
        let ticket = super::thread_created();
        let (stop, ended) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (s, e) = (stop.clone(), ended.clone());
        let t = std::thread::spawn(move || {
            super::thread_body(ticket, || {
                while !s.load(SeqCst) {
                    super::blocking(|| std::thread::sleep(std::time::Duration::from_millis(1)));
                }
            });
            e.store(true, SeqCst);
        });
        let y = runtime::yields();
        super::blocking(|| ());
        assert_ne!(runtime::yields(), y, "blocking");
        // A waiter for yield_now (parked: a queued ticket, held from thread_created on; else
        // WAITING, once the other thread is back from its sleep and asks for the turn or lock).
        // Waited for, not tried for a fixed time (issue 2548: 10 000 x 100 us tries could pass
        // with the other thread never scheduled). This thread keeps the turn or lock meanwhile,
        // so a waiter, once there, stays until yield_now lets it in: one call must hand over.
        while !(if parked {
            super::others_queued()
        } else {
            super::WAITING.load(SeqCst) != 0
        }) {
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
        let y = runtime::yields();
        assert!(
            super::yield_now(),
            "yield_now didn't hand over to a waiting thread"
        );
        assert_ne!(runtime::yields(), y, "yield_now");
        stop.store(true, SeqCst);
        while !ended.load(SeqCst) {
            super::blocking(|| std::thread::sleep(std::time::Duration::from_millis(1)));
        }
        t.join().unwrap();
        drop(held);
    }

    /// Turn mode: release() moves yields (reviewer's mutant r4a).
    #[test]
    fn yields_move_when_handing_over_the_turn() {
        in_own_process("gil::tests::yields_move_when_handing_over_the_turn", || {
            yields_move_when_handing_over(false)
        });
    }

    /// Parallel mode: release() moves yields as it unlocks (r4a).
    #[test]
    fn yields_move_when_letting_go_of_the_lock() {
        in_own_process(
            "gil::tests::yields_move_when_letting_go_of_the_lock",
            || {
                unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
                assert!(super::parallel());
                yields_move_when_handing_over(false);
            },
        );
    }

    /// Deterministic (parked) turns: pass_turn() moves yields (r4b).
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn yields_move_when_passing_the_turn_parked() {
        in_own_process(
            "gil::tests::yields_move_when_passing_the_turn_parked",
            || yields_move_when_handing_over(true),
        );
    }

    #[test]
    fn retired_ticket_in_the_middle_is_skipped() {
        // Ticket 0 runs; 1 is a thread that failed after 2 was taken by a thread that started.
        let mut turn = Turn::new();
        let failed = turn.take();
        let started = turn.take();
        turn.retire(failed);
        assert!(turn.others_queued());
        turn.advance();
        assert_eq!(turn.serving, started);
        assert!(turn.retired.is_empty());
        assert!(!turn.others_queued());
    }

    #[test]
    fn retiring_the_served_ticket_moves_on() {
        let mut turn = Turn::new();
        let a = turn.take();
        let b = turn.take();
        turn.advance();
        assert_eq!(turn.serving, a);
        turn.retire(a);
        assert_eq!(turn.serving, b);
    }

    #[cfg(unix)]
    #[test]
    fn ulock_wake_retries_on_eintr() {
        let mut calls = 0;
        let rc = super::plock::retry_eintr(|| {
            calls += 1;
            if calls < 3 { -libc::EINTR } else { 0 }
        });
        assert_eq!(rc, 0);
        assert_eq!(calls, 3);

        // Non-EINTR errors (e.g. -ENOENT when no waiter is parked) stop immediately.
        let mut err_calls = 0;
        let rc = super::plock::retry_eintr(|| {
            err_calls += 1;
            -libc::ENOENT
        });
        assert_eq!(rc, -libc::ENOENT);
        assert_eq!(err_calls, 1);
    }
}

#[cfg(test)]
#[path = "gil_wait_tests.rs"]
mod gil_wait_tests;

#[cfg(test)]
#[path = "gil_plock_state_tests.rs"]
mod gil_plock_state_tests;

#[cfg(test)]
#[path = "gil_plain_locks_tests.rs"]
mod gil_plain_locks_tests;

#[cfg(test)]
#[path = "gil_nolock_tests.rs"]
mod gil_nolock_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "gil_thread_waits_tests.rs"]
mod gil_thread_waits_tests;

#[cfg(test)]
#[path = "gil_waitacct_tests.rs"]
mod gil_waitacct_tests;

#[cfg(test)]
#[path = "gil_owns_turn_tests.rs"]
mod gil_owns_turn_tests;

#[cfg(test)]
#[path = "gil_lock_audit_tests.rs"]
mod gil_lock_audit_tests;

#[cfg(test)]
#[path = "gil_starve_tests.rs"]
mod gil_starve_tests;

#[cfg(test)]
#[path = "gil_loader_policy_tests.rs"]
mod gil_loader_policy_tests;
