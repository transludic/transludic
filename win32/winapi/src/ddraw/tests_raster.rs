//! Issue 1156: the raster position (GetScanLine, GetVerticalBlankStatus) comes from a clock the
//! tests fix, so a replay of Wine's answers (recorded outside the vertical blank) is the same on
//! every run; the blank itself is still reported when the clock is in it.

use super::methods::{TEST_RASTER_NS, raster_status};
use crate::test_util::in_own_process;
use std::sync::atomic::Ordering::Relaxed;

#[test]
fn raster_status_follows_the_test_clock() {
    in_own_process(
        concat!(module_path!(), "::raster_status_follows_the_test_clock"),
        || {
            // 480 lines + 20 blank lines in a 60 Hz frame: 33_333 ns a line.
            TEST_RASTER_NS.store(0, Relaxed);
            assert_eq!(raster_status(480), (0, false));
            assert_eq!(raster_status(480), (0, false), "the same answer every time");
            TEST_RASTER_NS.store(100 * 33_333 + 10, Relaxed);
            assert_eq!(raster_status(480), (100, false));
            // Line 490: in the blank (DDERR_VERTICALBLANKINPROGRESS, line 0).
            TEST_RASTER_NS.store(490 * 33_333 + 10, Relaxed);
            assert_eq!(raster_status(480), (0, true));
            // The next frame starts over.
            TEST_RASTER_NS.store(16_666_666 + 5 * 33_333 + 10, Relaxed);
            assert_eq!(raster_status(480), (5, false));
        },
    );
}
