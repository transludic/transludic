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

/// Frames back to back each wait, asleep, for a refresh at least MIN_FRAME_MS after the last.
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
            presented();
            before_peek(&mut ctx);
            let cpu = thread_cpu_ns();
            let start = host::refresh::now_ns();
            for _ in 0..5 {
                let count = host::refresh::count();
                presented();
                before_peek(&mut ctx);
                assert_ne!(
                    host::refresh::count(),
                    count,
                    "no refresh came during the wait"
                );
            }
            let wall = host::refresh::now_ns() - start;
            assert!(wall >= 5 * 12_000_000, "5 frames in {wall} ns");
            assert!(SLEEPS.get() >= 5, "{} sleeps", SLEEPS.get());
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
