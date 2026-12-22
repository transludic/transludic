//! THESEUS_PACE_2D natively: a frame's wait sleeps to the display's next refresh (host::refresh's
//! clock), where it used to have no count and not wait at all. Lower bounds on wall time and
//! counts of sleeps, never upper bounds on wall time: a test machine may be loaded or frozen.

use super::*;

/// This thread's CPU time (ns).
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid timespec to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Frames back to back each wait, asleep, for a refresh at least min_frame_ms after the last.
///
/// Checked whatever the scheduling (issue 2569): a frame this thread shows late (descheduled
/// past a refresh on a loaded machine, buildq: nice 10, CPUWeight=1) rightly doesn't wait, so
/// the test doesn't count waits or ask for a refresh during each one. It asks, of every frame,
/// what holds either way: it ends at a refresh past the last frame's (SEEN moves, to a count
/// that has come) and at least min_frame_ms after it (LAST). The wall-time lower bound is
/// counted from before the first frame, so 5 new refreshes take at least 4 whole periods.
#[test]
fn native_frames_wait_for_the_next_refresh() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::native_frames_wait_for_the_next_refresh"),
        || {
            // SAFETY: this child process is single-threaded here; nothing reads the
            // environment meanwhile.
            unsafe { std::env::set_var("THESEUS_PACE_2D", "1") };
            unsafe { std::env::set_var("THESEUS_REFRESH_HZ", "60") };
            let mut ctx = crate::test_util::context();
            assert!(on());
            assert_eq!(host::refresh::period_ns(), 1_000_000_000 / 60);
            let cpu = thread_cpu_ns();
            let start = host::refresh::now_ns();
            presented();
            before_peek(&mut ctx);
            let first = SEEN.get().expect("the first frame saw a refresh count");
            for frame in 1..=5 {
                let (seen, last) = (SEEN.get().unwrap(), LAST.get());
                presented();
                before_peek(&mut ctx);
                let now = SEEN.get().unwrap();
                assert_ne!(now, seen, "frame {frame}: no refresh since the last frame");
                assert!(
                    host::refresh::count().wrapping_sub(now) as i32 >= 0,
                    "frame {frame}: refresh {now} seen before it came"
                );
                let gap = LAST.get().wrapping_sub(last);
                assert!(
                    gap >= min_frame_ms(),
                    "frame {frame}: {gap} ms after the last, under {} ms",
                    min_frame_ms()
                );
            }
            let seen = SEEN.get().unwrap().wrapping_sub(first);
            assert!(seen >= 5, "5 frames saw {seen} refreshes");
            let wall = host::refresh::now_ns() - start;
            assert!(wall >= 4 * 16_000_000, "5 frames in {wall} ns");
            let cpu = thread_cpu_ns() - cpu;
            assert!(cpu * 10 < wall, "the waits spun: {cpu} ns CPU in {wall} ns");
        },
    );
}

/// Without a frame shown since the last look, nothing waits.
#[test]
fn no_frame_no_wait() {
    crate::test_util::in_own_process(concat!(module_path!(), "::no_frame_no_wait"), || {
        // SAFETY: as above.
        unsafe { std::env::set_var("THESEUS_PACE_2D", "1") };
        let mut ctx = crate::test_util::context();
        for _ in 0..100 {
            before_peek(&mut ctx);
        }
        assert_eq!(SLEEPS.get(), 0);
    });
}
