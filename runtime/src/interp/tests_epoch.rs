//! The code epoch (code_epoch.rs) with threads in parallel (interrupt::atomic_locked): bumps
//! don't move it then, and turning parallel on or off does (deusex-web issue 2419).
//!
//! Run alone in a fresh process (issue 2723). The interpreter's serial lock covers mode
//! changes but not every bump. A thread that read atomic_locked() as false before the switch
//! can still do its fetch_add after the switch, right between two reads here.

use crate::code_epoch::{Site, bump, get, raw, read};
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

/// Run `name` (a test of this module) alone in a fresh process; true in that process.
fn in_child(var: &str, name: &str) -> bool {
    if std::env::var_os(var).is_some() {
        return true;
    }
    let test = name.strip_prefix("runtime::").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env(var, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{test} ({}): {stdout}{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

const SITES: [Site; 7] = [
    Site::Interp,
    Site::Builtin,
    Site::Enter,
    Site::Turn,
    Site::JitFallback,
    Site::JitStore,
    Site::JitPush,
];

/// Nothing has read the epoch (a program of translated code, without a JIT): a bump is no
/// locked add, and the count stays. The first `get` turns the bumps on, and every bump after
/// it moves the epoch: no reader can hold a value that a bump left alone.
#[test]
fn bumps_move_the_epoch_only_once_it_is_read() {
    let name = concat!(
        module_path!(),
        "::bumps_move_the_epoch_only_once_it_is_read"
    );
    if !in_child("THESEUS_EPOCH_READ_TEST_CHILD", name) {
        return;
    }

    assert!(!read(), "something read the epoch before the test");
    let start = raw();
    for site in SITES {
        bump(site);
    }
    {
        let _g = crate::code_epoch::BumpOnDrop(Site::Builtin);
    }
    assert_eq!(raw(), start, "a bump moved the epoch nobody has read");
    assert!(!read(), "a bump turned the bumps on");

    // The first read: the value a reader records.
    let recorded = get();
    assert!(read());
    assert_eq!(recorded, start);
    // Every site moves it from now on, by one each: the recorded value never matches again.
    let mut last = recorded;
    for site in SITES {
        bump(site);
        let now = get();
        assert_eq!(now, last + 1, "{site:?} didn't move the epoch by one");
        last = now;
    }
    {
        let _g = crate::code_epoch::BumpOnDrop(Site::Builtin);
    }
    assert_eq!(get(), last + 1, "a builtin's return didn't move the epoch");
    // A builtin that unwinds moves it too.
    let before = get();
    let r = std::panic::catch_unwind(|| {
        let _g = crate::code_epoch::BumpOnDrop(Site::Builtin);
        panic!("a builtin that unwinds");
    });
    assert!(r.is_err());
    assert_eq!(
        get(),
        before + 1,
        "an unwinding builtin didn't move the epoch"
    );
}

/// The parallel switch still moves the epoch before anything has read it (`moved`), and doesn't
/// turn the bumps on.
#[test]
fn a_mode_change_moves_an_unread_epoch() {
    let name = concat!(module_path!(), "::a_mode_change_moves_an_unread_epoch");
    if !in_child("THESEUS_EPOCH_MODE_TEST_CHILD", name) {
        return;
    }
    assert!(!read());
    let start = raw();
    set_atomic_locked(true);
    assert_eq!(raw(), start + 1);
    set_atomic_locked(false);
    assert_eq!(raw(), start + 2);
    assert!(!read());
    bump(Site::Builtin);
    assert_eq!(raw(), start + 2);
    assert_eq!(get(), start + 2);
    bump(Site::Builtin);
    assert_eq!(get(), start + 3);
}
