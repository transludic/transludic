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
