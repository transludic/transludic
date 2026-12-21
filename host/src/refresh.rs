//! The display's refreshes natively, as a clock (the pace lane: battery life on handhelds).
//!
//! On the web the page counts its animation frames (host::refresh_count). Natively nothing counts
//! them: SDL3 has no vblank event or wait outside a renderer's vsync'd present, and the headless
//! and dummy drivers have no display at all. So natively the refreshes are a clock: the display's
//! refresh period (SDL's current display mode once video is up, else THESEUS_REFRESH_HZ, else
//! 60 Hz), counted from the first look. A count isn't phase-locked to the real vblank; what
//! matters for pacing is that a program drawing flat out waits a period between frames, asleep.
//!
//! A wait sleeps to an absolute deadline (clock_nanosleep TIMER_ABSTIME on CLOCK_MONOTONIC): one
//! wakeup per refresh, never a spin, and no drift from relative sleeps adding up.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

/// The refresh period SDL's display mode gave (ns; 0: not known).
static DISPLAY_NS: AtomicU64 = AtomicU64::new(0);

/// SDL's display mode says the display refreshes at `hz` (0 or less: it doesn't know).
pub(crate) fn note_display_hz(hz: f32) {
    if hz.is_finite() && hz >= 20.0 && hz <= 500.0 {
        DISPLAY_NS.store((1e9 / hz as f64) as u64, Ordering::Relaxed);
    }
}

/// The refresh period (ns): THESEUS_REFRESH_HZ, else the display's, else 60 Hz. Fixed at the
/// first ask, so the count doesn't jump.
pub fn period_ns() -> u64 {
    static NS: OnceLock<u64> = OnceLock::new();
    *NS.get_or_init(|| {
        let env = crate::env_var("THESEUS_REFRESH_HZ")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|hz| (20.0..=500.0).contains(hz));
        match (env, DISPLAY_NS.load(Ordering::Relaxed)) {
            (Some(hz), _) => (1e9 / hz) as u64,
            (None, 0) => 1_000_000_000 / 60,
            (None, ns) => ns,
        }
    })
}

/// CLOCK_MONOTONIC (ns): the clock the deadlines are on.
pub fn now_ns() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid timespec to fill; CLOCK_MONOTONIC always exists.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    }
    #[cfg(not(unix))]
    {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos() as u64
    }
}

/// Where the count starts (CLOCK_MONOTONIC ns).
fn epoch() -> u64 {
    static EPOCH: OnceLock<u64> = OnceLock::new();
    *EPOCH.get_or_init(now_ns)
}

/// The refreshes counted so far.
pub fn count() -> u32 {
    count_at(now_ns())
}

fn count_at(now: u64) -> u32 {
    (now.saturating_sub(epoch()) / period_ns().max(1)) as u32
}

/// When refresh `n` (the count's n-th step) comes, CLOCK_MONOTONIC ns. The count is u32 and
/// wraps (after ~2 years at 60 Hz): `n` is taken as the one nearest the count now.
fn time_of(n: u32, now: u64) -> u64 {
    let cur = count_at(now);
    let ahead = n.wrapping_sub(cur) as i32 as i64;
    let base = epoch().saturating_add(cur as u64 * period_ns());
    base.saturating_add_signed(ahead.saturating_mul(period_ns() as i64))
}

/// Sleep until the count is past `seen` or `max` has gone by, whichever comes first. Returns the
/// deadline it slept to (CLOCK_MONOTONIC ns).
pub fn wait(seen: u32, max: Duration) -> u64 {
    let now = now_ns();
    let next = time_of(seen.wrapping_add(1), now);
    let deadline = next.min(now.saturating_add(max.as_nanos().min(u64::MAX as u128) as u64));
    sleep_until(deadline);
    deadline
}

/// Sleep until CLOCK_MONOTONIC reaches `deadline` (ns): an absolute deadline, so an interrupted or
/// late-started sleep still ends on time.
pub fn sleep_until(deadline: u64) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec {
            tv_sec: (deadline / 1_000_000_000) as libc::time_t,
            tv_nsec: (deadline % 1_000_000_000) as libc::c_long,
        };
        loop {
            // SAFETY: a valid timespec; no remainder is asked for (TIMER_ABSTIME).
            let r = unsafe {
                libc::clock_nanosleep(
                    libc::CLOCK_MONOTONIC,
                    libc::TIMER_ABSTIME,
                    &ts,
                    std::ptr::null_mut(),
                )
            };
            if r != libc::EINTR {
                return;
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let now = now_ns();
        if deadline > now {
            std::thread::sleep(Duration::from_nanos(deadline - now));
        }
    }
}

/// Sleep while `*word` is `val`, until CLOCK_MONOTONIC reaches `deadline` (ns) or `wake_word` is
/// called on it (Linux: a private futex wait with an absolute timeout; elsewhere a sleep of at
/// most a millisecond, the poll it replaces).
pub fn wait_word_until(word: &AtomicU32, val: u32, deadline: u64) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec {
            tv_sec: (deadline / 1_000_000_000) as libc::time_t,
            tv_nsec: (deadline % 1_000_000_000) as libc::c_long,
        };
        // SAFETY: a futex wait on a live atomic word with a valid absolute timeout; it returns
        // at once if the word isn't `val`.
        unsafe {
            libc::syscall(
                libc::SYS_futex,
                word.as_ptr(),
                libc::FUTEX_WAIT_BITSET | libc::FUTEX_PRIVATE_FLAG,
                val,
                &ts as *const libc::timespec,
                std::ptr::null::<u32>(),
                libc::FUTEX_BITSET_MATCH_ANY,
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (word, val);
        sleep_until(deadline.min(now_ns().saturating_add(1_000_000)));
    }
}

/// Wake the threads in wait_word_until on `word`.
pub fn wake_word(word: &AtomicU32) {
    #[cfg(target_os = "linux")]
    // SAFETY: a futex wake on a live atomic word.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            word.as_ptr(),
            libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
            i32::MAX,
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = word;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deadlines, not wall-clock upper bounds: a test machine may be loaded or frozen meanwhile,
    // which only makes a sleep end later.

    #[test]
    fn wait_sleeps_to_the_next_refresh() {
        let p = period_ns();
        let seen = count();
        let before = now_ns();
        let deadline = wait(seen, Duration::from_secs(1));
        assert!(now_ns() >= deadline, "woke before its deadline");
        assert_ne!(count(), seen);
        // The refresh after `seen`: within a period of the call, on the count's grid.
        assert!(deadline > before && deadline - before <= p);
        assert_eq!((deadline - epoch()) % p, 0);
    }

    #[test]
    fn wait_ends_at_max_first() {
        let before = now_ns();
        let deadline = wait(count().wrapping_add(10), Duration::from_millis(2));
        let after = now_ns();
        assert!(after >= deadline);
        assert!(deadline >= before + 2_000_000 && deadline <= after);
    }

    #[test]
    fn a_count_already_passed_doesnt_wait() {
        let before = now_ns();
        let deadline = wait(count().wrapping_sub(3), Duration::from_secs(1));
        assert!(deadline <= before, "slept to a refresh already passed");
    }

    #[test]
    fn sleep_until_is_absolute() {
        let start = now_ns();
        sleep_until(start + 3_000_000);
        assert!(now_ns() >= start + 3_000_000);
    }

    #[test]
    fn word_wait_ends_at_its_deadline_or_a_wake() {
        static WORD: AtomicU32 = AtomicU32::new(0);
        let start = now_ns();
        wait_word_until(&WORD, 0, start + 3_000_000);
        assert!(
            now_ns() >= start + 3_000_000,
            "ended before its deadline unwoken"
        );
        // Not `val`: at once (no deadline reached).
        wait_word_until(&WORD, 1, now_ns() + 60_000_000_000);
        // A wake from another thread ends a long wait (the test would hang without it).
        let t = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            WORD.store(1, Ordering::SeqCst);
            wake_word(&WORD);
        });
        while WORD.load(Ordering::SeqCst) == 0 {
            wait_word_until(&WORD, 0, now_ns() + 60_000_000_000);
        }
        t.join().unwrap();
    }
}
