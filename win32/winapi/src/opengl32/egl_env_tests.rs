//! egl.rs's environment defaults (issue 2302): NVIDIA's threaded GL on unless the user chose.

use super::threaded_opt_default;
use std::ffi::OsStr;

#[test]
fn threaded_opt_set_when_unset() {
    assert_eq!(threaded_opt_default(None), Some("1"));
}

#[test]
fn threaded_opt_kept_when_set() {
    assert_eq!(threaded_opt_default(Some(OsStr::new("0"))), None);
    assert_eq!(threaded_opt_default(Some(OsStr::new(""))), None);
    assert_eq!(threaded_opt_default(Some(OsStr::new("1"))), None);
}

/// Program startup's call sets the default and records it; create/create_core's later call
/// (the same OnceLock) doesn't run the setenv again. Own process: it changes the environment.
#[test]
fn startup_defaults_threaded_opt() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::startup_defaults_threaded_opt"),
        || {
            // SAFETY: this test alone in its process; its watchdog reads no environment.
            unsafe { std::env::remove_var(super::THREADED_OPT) };
            super::init_env_defaults();
            assert_eq!(std::env::var(super::THREADED_OPT).as_deref(), Ok("1"));
            let d = super::env_defaults();
            assert_eq!(d.threaded_opt.as_deref(), Some("1"));
            assert!(d.threaded_opt_defaulted);
            // A later change isn't overwritten: the defaults ran once.
            unsafe { std::env::set_var(super::THREADED_OPT, "0") };
            super::init_env_defaults();
            assert_eq!(std::env::var(super::THREADED_OPT).as_deref(), Ok("0"));
        },
    );
}

/// A value set at launch is kept and logged as the user's.
#[test]
fn startup_keeps_launch_threaded_opt() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::startup_keeps_launch_threaded_opt"),
        || {
            // SAFETY: as above.
            unsafe { std::env::set_var(super::THREADED_OPT, "0") };
            super::init_env_defaults();
            assert_eq!(std::env::var(super::THREADED_OPT).as_deref(), Ok("0"));
            let d = super::env_defaults();
            assert_eq!(d.threaded_opt.as_deref(), Some("0"));
            assert!(!d.threaded_opt_defaulted);
        },
    );
}
