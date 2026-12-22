//! The code epoch (code_epoch.rs) with threads in parallel (interrupt::atomic_locked): bumps
//! don't move it then, and turning parallel on or off does (deusex-web issue 2419). The
//! interpreter tests that turn atomic_locked on (tests_mfence, tests_operands) hold `serial`,
//! so while this one holds it no other test changes the mode; other tests' bumps are no-ops
//! while it is on.

use super::tests::serial;
use crate::code_epoch::{Site, bump, get};
use crate::interrupt::set_atomic_locked;

#[test]
fn parallel_mode_changes_move_the_code_epoch() {
    let _serial = serial();
    struct Turns;
    impl Drop for Turns {
        fn drop(&mut self) {
            set_atomic_locked(false);
        }
    }
    let _turns = Turns;
    let before = get();
    set_atomic_locked(true);
    let on = get();
    assert!(on > before, "turning parallel on didn't move the epoch");
    for site in [Site::Interp, Site::Builtin, Site::Enter, Site::Turn] {
        bump(site);
    }
    assert_eq!(get(), on, "a bump moved the epoch with threads in parallel");
    // The same mode again is no change.
    set_atomic_locked(true);
    assert_eq!(get(), on, "setting parallel again moved the epoch");
    set_atomic_locked(false);
    let off = get();
    assert!(off > on, "turning back to turns didn't move the epoch");
    bump(Site::Interp);
    assert!(get() > off, "a bump with turns didn't move the epoch");
}
