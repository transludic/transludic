//! Guest threads take turns: one runs at a time, and the running one hands over only when it
//! blocks (Sleep, a wait on an object, a thread's GetMessage), yields (Sleep(0),
//! SwitchToThread, the main thread's empty PeekMessage while another thread waits for its
//! turn) or ends. winapi's state (user32's windows, the heaps) isn't thread-safe; this makes
//! threads behave as on a single CPU that only switches at those calls, and keeps a program like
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

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

/// Tickets: the turn belongs to the holder of ticket `serving`; the next to ask gets `next`.
struct Turn {
    serving: u64,
    next: u64,
}

/// The first thread holds ticket 0.
static TURN: Mutex<Turn> = Mutex::new(Turn {
    serving: 0,
    next: 1,
});
static PASSED: Condvar = Condvar::new();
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
        "turn stats: {} blocking calls, {} hand-overs, {} yields",
        BLOCKING.swap(0, Ordering::Relaxed),
        HANDOVERS.swap(0, Ordering::Relaxed),
        YIELDS.swap(0, Ordering::Relaxed)
    );
}

fn acquire() {
    HANDOVERS.fetch_add(1, Ordering::Relaxed);
    let mut turn = TURN.lock().unwrap();
    let ticket = turn.next;
    turn.next += 1;
    WAITING.fetch_add(1, Ordering::Relaxed);
    while turn.serving != ticket {
        turn = PASSED.wait(turn).unwrap();
    }
    WAITING.fetch_sub(1, Ordering::Relaxed);
}

fn release() {
    TURN.lock().unwrap().serving += 1;
    PASSED.notify_all();
}

/// Whether other threads exist, so that waits hand over the turn.
pub fn threaded() -> bool {
    OTHERS.load(Ordering::Relaxed) != 0
}

/// Run `f`, which may block, with the turn handed to the other threads meanwhile.
pub fn blocking<R>(f: impl FnOnce() -> R) -> R {
    if !threaded() {
        return f();
    }
    BLOCKING.fetch_add(1, Ordering::Relaxed);
    stats_tick();
    release();
    let r = f();
    acquire();
    r
}

/// Let a thread that waits for its turn run first (Sleep(0), SwitchToThread). True if one
/// did. One load when none waits.
pub fn yield_now() -> bool {
    if WAITING.load(Ordering::Relaxed) == 0 {
        return false;
    }
    YIELDS.fetch_add(1, Ordering::Relaxed);
    release();
    acquire();
    true
}

/// Counts state changes that can end a wait (see `wait_until`): an event set, a lock left, a
/// thread ended. Waiters sleep until it moves.
static SIGNALS: Mutex<u64> = Mutex::new(0);
static SIGNALED: Condvar = Condvar::new();

/// Something a waiter may be waiting for changed: wake them all to look again (under their turn).
pub fn signal() {
    if !threaded() {
        return;
    }
    *SIGNALS.lock().unwrap() += 1;
    SIGNALED.notify_all();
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
    loop {
        if let Some(v) = ready() {
            return Some(v);
        }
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
            // Nobody else can signal: only time (a deadline, a timer callback) changes anything.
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
        let seen = *SIGNALS.lock().unwrap();
        blocking(|| {
            let signals = SIGNALS.lock().unwrap();
            match cap {
                None => drop(SIGNALED.wait_while(signals, |s| *s == seen).unwrap()),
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
            .unwrap()
            .0;
    }
    signals
}

/// The body of a new thread: it waits for its turn, and hands it over when it ends (natively
/// also by a panic; on the web a panic aborts and ends the program).
pub fn thread_body(body: impl FnOnce()) {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            OTHERS.fetch_sub(1, Ordering::Relaxed);
            release();
        }
    }
    acquire();
    let _done = Done;
    body();
}

/// A thread ends without returning through `thread_body` (ExitThread deep in its stack): hand
/// over for good. The caller then never runs guest code again.
pub fn thread_gone() {
    OTHERS.fetch_sub(1, Ordering::Relaxed);
    release();
}

/// Called before a thread starts (so `blocking` hands over from then on), and
/// `thread_failed` if it couldn't.
pub fn thread_created() {
    OTHERS.fetch_add(1, Ordering::Relaxed);
}

pub fn thread_failed() {
    OTHERS.fetch_sub(1, Ordering::Relaxed);
}
