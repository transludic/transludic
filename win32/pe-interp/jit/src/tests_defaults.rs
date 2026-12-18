//! The tuning defaults the measurements chose (traces/jit-NOTES.md), so a change is deliberate.

use std::sync::atomic::Ordering::Relaxed;

use crate::{HOT, HOT_DEFAULT};

/// THESEUS_JIT_HOT unset: 1000 entries (Abe at f90c446f: fastest wall time and least CPU of
/// 50, 200 and 1000 in every run). The tests never call `install`, so HOT is its default.
#[test]
fn hot_default_is_1000() {
    assert_eq!(HOT_DEFAULT, 1000);
    assert_eq!(HOT.load(Relaxed), HOT_DEFAULT);
}
