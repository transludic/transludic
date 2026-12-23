//! The code epoch (code_epoch.rs) with threads in parallel (interrupt::atomic_locked): bumps
//! don't move it then, and turning parallel on or off does (deusex-web issue 2419).
//!
//! Run alone in a fresh process (issue 2723). The interpreter's serial lock covers mode
//! changes but not every bump. A thread that read atomic_locked() as false before the switch
//! can still do its fetch_add after the switch, right between two reads here.

use crate::code_epoch::{Site, bump, get};
use crate::interrupt::set_atomic_locked;

#[test]
fn parallel_mode_changes_move_the_code_epoch() {
    const CHILD: &str = "THESEUS_EPOCH_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = concat!(
            module_path!(),
            "::parallel_mode_changes_move_the_code_epoch"
        );
        let test = name.strip_prefix("runtime::").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{test} ({}): {stdout}{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }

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
