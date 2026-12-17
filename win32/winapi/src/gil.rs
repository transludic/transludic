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
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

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
/// Every builtin's wrapper (win32-derive's dllexport) enters winapi through `enter`, the guard
/// living until the builtin returns: where the parallel-threads prototype (branch `parallel`,
/// deusex-web threads/PARALLEL.md, THESEUS_THREADS=parallel) takes its winapi lock. Here, with
/// turns only, a guard that does nothing.
#[must_use]
pub struct Enter;

/// `name`: the builtin's (the prototype's per-builtin lock statistics).
#[inline(always)]
pub fn enter(_name: &'static str) -> Enter {
    held::event(held::ENTER);
    Enter
}

impl Drop for Enter {
    /// The builtin returns to the program's code: where a thread that has run out its time
    /// slice hands the turn over (`time_slice`). One load when no thread waits for the turn.
    #[inline(always)]
    fn drop(&mut self) {
        held::event(held::RETURN);
        if WAITING.load(Ordering::Relaxed) != 0 {
            time_slice();
        }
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
        "turn stats: {} blocking calls, {} hand-overs, {} yields, {} preemptions",
        BLOCKING.swap(0, Ordering::Relaxed),
        HANDOVERS.swap(0, Ordering::Relaxed),
        YIELDS.swap(0, Ordering::Relaxed),
        PREEMPTIONS.swap(0, Ordering::Relaxed)
    );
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
}

/// Deterministic turns: queue behind the others, then hand the turn to the next in line.
fn pass_turn() {
    let t = {
        let mut turn = TURN.lock().unwrap();
        let t = turn.take();
        turn.advance();
        t
    };
    HANDOVERS.fetch_add(1, Ordering::Relaxed);
    parked::wake(&parked::TURN_SEQ);
    wait_ticket(t);
}

/// Deterministic turns: whether another thread holds a ticket.
fn others_queued() -> bool {
    TURN.lock().unwrap().others_queued()
}

fn acquire() {
    loop {
        acquire_turn();
        // A thread another one suspended (SuspendThread) runs no further until it's resumed:
        // it stops where it takes the turn back, the next point after which it would run.
        if !crate::kernel32::self_suspended() {
            return;
        }
        let seen = *SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
        release();
        let signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
        drop(
            SIGNALED
                .wait_while(signals, |s| *s == seen)
                .unwrap_or_else(|e| e.into_inner()),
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
    TURN_AT.store(host::host().time(), Ordering::Relaxed);
    crate::trace::note_state(0);
}

/// The calling thread suspended itself (SuspendThread of its own handle): hand the turn over
/// until another thread resumes it.
pub fn hold_suspended() {
    if !threaded() || parked::on() {
        return;
    }
    release();
    acquire();
}

fn release() {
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
    if !threaded() {
        return f();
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
    acquire();
    r
}

/// Sleep `ms` (host time) with the turn handed over: Sleep's and the idle wait's sleeps. With
/// deterministic turns, a wait for that time (other threads run meanwhile; the clock moves when
/// all of them wait).
pub fn sleep(ms: u32) {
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
    acquire();
    true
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
    // The one-thread wait forever has said so (once a wait: each host signal looks again).
    let mut warned = false;
    loop {
        // A thread another one terminated stops here, before it claims anything it waited for.
        crate::kernel32::stop_if_terminated();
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
            // Counted as waiting (the web's frame_busy_ms, host wasm.rs note_wait).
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
        blocking(|| {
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
            release();
        }
    }
    parked::register();
    if parked::on() {
        wait_ticket(ticket);
    } else {
        acquire();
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
    release();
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
                assert!(waiter_runs_during_busy_thread(2000));
            },
        );
    }

    /// THESEUS_TIMESLICE_MS=0: no preemption (the turn only changes hands at blocking calls).
    #[test]
    fn time_slice_zero_turns_preemption_off() {
        in_own_process("gil::tests::time_slice_zero_turns_preemption_off", || {
            unsafe { envvar::set_var("THESEUS_TIMESLICE_MS", "0") };
            assert!(!waiter_runs_during_busy_thread(300));
        });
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
}

#[cfg(test)]
#[path = "gil_wait_tests.rs"]
mod gil_wait_tests;
