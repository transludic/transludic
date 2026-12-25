//! Sending a second command buffer must not make the first recorder's storage
//! reusable. The page clears only the word it was handed (Host::run_gl).
use super::Rec;
use std::sync::atomic::Ordering;

#[test]
fn two_recorders_do_not_share_completion_flags() {
    let a = Rec::new();
    let b = Rec::new();
    a.busy.flag(false).store(1, Ordering::Release);
    b.busy.flag(false).store(0, Ordering::Release);
    assert_eq!(a.busy.flag(false).swap(0, Ordering::AcqRel), 1);
}
