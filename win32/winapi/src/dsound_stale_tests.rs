//! Issue 1394: dsound.c:1961, reached once the suite stopped crashing. (1108 is left open: see
//! the issue; a heard-until status broke dsound.c:1786, where Windows reads stopped once the
//! end notification fired.)
//!
//! Adapted from Wine's dlls/dsound/tests/dsound.c (LGPL, attribution only: test expectations,
//! Windows' values).

use super::dsound_lock_regions_tests::{lock_one, unlock_one, with_buffer};
use super::*;

const OK: u32 = DS_OK;
const INVAL: u32 = DSERR_INVALIDPARAM;
const NONE: DSBLOCK = DSBLOCK::empty();

/// dsound.c:1912 then 1957-1967 in one buffer, as test_lock runs them: the zero-length Lock at
/// 24000 is refused and locks nothing, so once the real regions are unlocked an Unlock at 24000
/// is DSERR_INVALIDPARAM (dsound.c:1961), and 1966's 0-byte Unlock at 24000 takes the real region.
#[test]
fn zero_length_lock_does_not_outlive_a_real_lock() {
    with_buffer(
        concat!(
            module_path!(),
            "::zero_length_lock_does_not_outlive_a_real_lock"
        ),
        |c| {
            lock_one(c, 1912, 24000, 0, NONE, INVAL, -1, 0, -1, 0);
            lock_one(c, 1957, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
            unlock_one(c, 1958, 24000, 48000, -1, 0, OK);
            unlock_one(c, 1959, 0, 0xDEAD_BEEF, -1, 0, OK);
            unlock_one(c, 1961, 24000, 24000, -1, 0, INVAL);
            unlock_one(c, 1962, 0, 24000, -1, 0, INVAL);
            lock_one(c, 1965, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
            unlock_one(c, 1966, -1, 0, 24000, 0, OK);
            unlock_one(c, 1967, -1, 0, 0, 0, OK);
            assert!(lock().buffers[&0x7100_0001].locks.is_empty());
        },
    );
}
