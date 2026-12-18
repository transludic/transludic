//! Which frames natively presented through a late readback are read back (issue 2200,
//! window.rs frame_pixels_wanted): with a window, all; headless, only those THESEUS_SHOT_DIR
//! dumps (every THESEUS_SHOT_EVERY-th, decided a present ahead with a frame of margin), and all
//! while something else looks at them. Each test runs in a process of its own (the environment).

use super::frame_pixels_wanted;
use super::script::FRAMES;
use crate::test_util::in_own_process;
use std::sync::atomic::Ordering;

fn at(n: u64) -> bool {
    FRAMES.store(n, Ordering::Relaxed);
    frame_pixels_wanted()
}

/// Headless with dumps every 600th frame: the frame presented while FRAMES is n is shown as n
/// or n + 1, so 598..=600 read back (600 itself, a frame of margin), 1..=597 and 601.. not.
#[test]
fn headless_reads_back_only_dumped_frames() {
    in_own_process(
        concat!(module_path!(), "::headless_reads_back_only_dumped_frames"),
        || {
            // SAFETY: the test's own process; nothing else reads the environment meanwhile.
            unsafe {
                envvar::set_var("THESEUS_HEADLESS", "1");
                envvar::set_var("THESEUS_SHOT_DIR", "/nonexistent-dir");
                envvar::set_var("THESEUS_SHOT_EVERY", "600");
            }
            assert!(at(0), "frame 0 is dumped");
            assert!(!at(1));
            assert!(!at(100));
            assert!(!at(597));
            assert!(at(598));
            assert!(at(599));
            assert!(at(600));
            assert!(!at(601));
            assert!(at(1199));
            // No dumps: nothing headless wants the pixels.
            unsafe { envvar::remove_var("THESEUS_SHOT_DIR") };
            assert!(!at(600));
            // A window shows every frame.
            unsafe { envvar::set_var("THESEUS_HEADLESS", "") };
            assert!(at(1));
        },
    );
}
