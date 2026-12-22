//! before_peek's SEEN check (issue 2671): a frame shown min_frame_ms after the last one, but with
//! no refresh since, still waits for the next refresh. pace_tests.rs's frames come back to back,
//! where a frame is never min_frame_ms after the last without a refresh between, so that path
//! never ran there and ready() could drop the SEEN check unnoticed.

use super::*;

/// Each frame is shown min_frame_ms() + 2 after the last one came back, as a program's slow
/// frame would be. A frame that came back at a refresh is then still short of the next one
/// (8 + 2 ms of a 16.7 ms period), so it must wait for it, and SEEN moves every frame. A frame
/// that ignored SEEN would come back at once with the count it last saw.
///
/// Holds whatever the scheduling (issue 2569): host::refresh is a clock natively, and every
/// way out of before_peek (a new refresh, or MAX_WAIT_MS, which reads the count after the time)
/// has a refresh past the last frame's. Sleeps stretched by a loaded machine only make the
/// mutant harder to catch, never the test fail.
#[test]
fn a_frame_min_frame_after_the_last_still_waits_for_a_new_refresh() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::a_frame_min_frame_after_the_last_still_waits_for_a_new_refresh"
        ),
        || {
            // SAFETY: this child process is single-threaded here; nothing reads the
            // environment meanwhile.
            unsafe { std::env::set_var("THESEUS_PACE_2D", "1") };
            unsafe { std::env::set_var("THESEUS_REFRESH_HZ", "60") };
            let mut ctx = crate::test_util::context();
            assert!(on());
            let pause = std::time::Duration::from_millis(u64::from(min_frame_ms()) + 2);
            presented();
            before_peek(&mut ctx);
            for frame in 1..=20 {
                let seen = SEEN.get().expect("the last frame saw a refresh count");
                std::thread::sleep(pause);
                presented();
                before_peek(&mut ctx);
                let now = SEEN.get().unwrap();
                assert_ne!(
                    now, seen,
                    "frame {frame}: shown {pause:?} after the last, it took no new refresh"
                );
                assert!(
                    host::refresh::count().wrapping_sub(now) as i32 >= 0,
                    "frame {frame}: refresh {now} seen before it came"
                );
            }
        },
    );
}
