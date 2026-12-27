//! Issue 2011 (PARALLEL.md stage 2): parallel mode's winapi lock lets a releasing thread take it
//! straight back (barging), which ends the turn's convoys but can keep a woken waiter out for as
//! long as another thread calls builtins in a loop. A waiter that has slept 2 ms asks for the
//! lock, and the next release hands it over without the lock ever being free. Every hand-over
//! keeps mutual exclusion.

use super::plock;
use crate::test_util::in_own_process;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Hold the lock for about `d` (busy: a builtin's work, not a sleep).
fn hold(d: Duration) {
    let t = Instant::now();
    while t.elapsed() < d {
        std::hint::spin_loop();
    }
}

/// How long a waiter waits for the lock while another thread takes it back in a loop (for up to
/// 5 s), and how often that thread took it meanwhile.
fn starve() -> (Duration, u64) {
    static STOP: AtomicBool = AtomicBool::new(false);
    let barger = std::thread::spawn(|| {
        let end = Instant::now() + Duration::from_secs(5);
        let mut n = 0u64;
        while !STOP.load(Ordering::Relaxed) && Instant::now() < end {
            plock::lock();
            hold(Duration::from_micros(50));
            plock::unlock();
            n += 1;
        }
        n
    });
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    plock::lock();
    let waited = t.elapsed();
    plock::unlock();
    STOP.store(true, Ordering::Relaxed);
    (waited, barger.join().unwrap())
}

#[test]
fn a_waiter_gets_the_lock_from_a_thread_that_takes_it_back_in_a_loop() {
    in_own_process(
        "gil::gil_starve_tests::a_waiter_gets_the_lock_from_a_thread_that_takes_it_back_in_a_loop",
        || {
            let (waited, n) = starve();
            let handoffs = plock::HANDOFFS.load(Ordering::Relaxed);
            println!(
                "starve: waited {waited:?}, barger took the lock {n} times, {handoffs} hand-overs"
            );
            // Without the guard the waiter waits until the barger stops (5 s).
            assert!(waited < Duration::from_millis(500), "{waited:?}");
        },
    );
}

/// The evidence that the guard is what lets the waiter in: with it off, run by hand
/// (`--ignored`), the waiter typically waits until the barger stops.
#[test]
#[ignore]
fn without_the_guard_prints_the_wait() {
    in_own_process(
        "gil::gil_starve_tests::without_the_guard_prints_the_wait",
        || {
            plock::STARVED_NS.store(u64::MAX, Ordering::Relaxed);
            let (waited, n) = starve();
            println!("starve off: waited {waited:?}, barger took the lock {n} times");
        },
    );
}

/// `threads` threads take the lock `rounds` times each, holding it about `held`, with a
/// hand-over on every waiter's first sleep. Each finds nobody else inside and loses no
/// non-atomic increment; a lost wake-up (everyone asleep, lock free or handed to a sleeper)
/// fails the 60 s watchdog instead of hanging.
fn exclusion(threads: u64, rounds: u64, held: Duration) {
    plock::STARVED_NS.store(0, Ordering::Relaxed);
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static INSIDE: AtomicBool = AtomicBool::new(false);
    static TWO: AtomicBool = AtomicBool::new(false);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    for _ in 0..threads {
        let done = done_tx.clone();
        std::thread::spawn(move || {
            for _ in 0..rounds {
                plock::lock();
                if INSIDE.swap(true, Ordering::Relaxed) {
                    TWO.store(true, Ordering::Relaxed);
                }
                // A non-atomic increment: lost updates if two threads held it.
                let v = COUNT.load(Ordering::Relaxed);
                hold(held);
                COUNT.store(v + 1, Ordering::Relaxed);
                INSIDE.store(false, Ordering::Relaxed);
                plock::unlock();
            }
            let _ = done.send(());
        });
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    for i in 0..threads {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            done_rx.recv_timeout(left).is_ok(),
            "{} of {threads} threads still waiting after 60 s: a lost wake-up ({} hand-overs)",
            threads - i,
            plock::HANDOFFS.load(Ordering::Relaxed)
        );
    }
    let handoffs = plock::HANDOFFS.load(Ordering::Relaxed);
    println!(
        "starve: {threads} threads, {handoffs} hand-overs in {} lockings",
        threads * rounds
    );
    assert!(!TWO.load(Ordering::Relaxed), "two holders at once");
    assert_eq!(COUNT.load(Ordering::Relaxed), threads * rounds);
    assert!(handoffs > 0);
}

#[test]
fn hand_overs_keep_mutual_exclusion() {
    in_own_process(
        "gil::gil_starve_tests::hand_overs_keep_mutual_exclusion",
        || {
            // Holds longer than the waiters' spins: they sleep, and ask.
            exclusion(4, 20_000, Duration::from_micros(20));
        },
    );
}

#[test]
fn hand_overs_never_lose_a_wake_up_with_more_threads_than_cores() {
    in_own_process(
        "gil::gil_starve_tests::hand_overs_never_lose_a_wake_up_with_more_threads_than_cores",
        || {
            // No hold: hand-overs race the waiters' loads of the word and their sleeps.
            let cores = std::thread::available_parallelism().map_or(4, |n| n.get() as u64);
            exclusion((2 * cores).clamp(8, 64), 20_000, Duration::ZERO);
        },
    );
}

/// Exercise the iOS/fallback `condvar_wait::Park` directly with a contended futex-style mutex
/// (including `wake_one` and `wake_all` handoffs) to verify zero lost wake-ups on any host.
#[test]
fn condvar_wait_fallback_never_loses_a_wake_up() {
    static WORD: AtomicU32 = AtomicU32::new(0);
    static PARK: plock::condvar_wait::Park = plock::condvar_wait::Park::new();
    static COUNT: AtomicU64 = AtomicU64::new(0);
    static INSIDE: AtomicBool = AtomicBool::new(false);
    static TWO: AtomicBool = AtomicBool::new(false);

    const THREADS: u64 = 8;
    const ROUNDS: u64 = 5_000;
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    for tid in 0..THREADS {
        let done = done_tx.clone();
        std::thread::spawn(move || {
            for r in 0..ROUNDS {
                if WORD
                    .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
                    .is_err()
                {
                    while WORD.swap(2, Ordering::Acquire) != 0 {
                        PARK.wait(&WORD, 2);
                    }
                }
                if INSIDE.swap(true, Ordering::Relaxed) {
                    TWO.store(true, Ordering::Relaxed);
                }
                let v = COUNT.load(Ordering::Relaxed);
                COUNT.store(v + 1, Ordering::Relaxed);
                INSIDE.store(false, Ordering::Relaxed);
                if WORD.swap(0, Ordering::Release) == 2 {
                    if (tid + r) % 7 == 0 {
                        PARK.wake_all();
                    } else {
                        PARK.wake_one();
                    }
                }
            }
            let _ = done.send(());
        });
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    for i in 0..THREADS {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            done_rx.recv_timeout(left).is_ok(),
            "{} of {THREADS} threads stuck on condvar_wait::Park after 30 s",
            THREADS - i
        );
    }
    assert!(!TWO.load(Ordering::Relaxed), "two holders at once");
    assert_eq!(COUNT.load(Ordering::Relaxed), THREADS * ROUNDS);
}
