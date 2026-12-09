//! Configuration variables under the project's new name, with the old one still read.
//!
//! The project is now Utsushi (it began as a fork of Evan Martin's Theseus), so a setting
//! `THESEUS_X` can also be given as `UTSUSHI_X`. Every read of such a variable goes through
//! [`lookup`]: the new name first, then the old one. A new name that is set, even to "", wins
//! over the old one. Keys without either prefix are read as they are.
//!
//! Callers keep naming the old key ("THESEUS_INTERP"), so a grep for it still finds every reader;
//! the old names keep working until nothing sets them (plans/RENAME_UTSUSHI.md in deusex-web,
//! phase 5).
//!
//! - [`var`] and [`var_os`]: the process environment, as `std::env::var` and `std::env::var_os`.
//! - host::env_var: the same lookup over the page's variables on the web (host/src/lib.rs).

use std::env::VarError;
use std::ffi::OsString;

/// The new prefix, read first.
pub const PREFIX: &str = "UTSUSHI_";
/// The old prefix, read when the new name isn't set.
pub const OLD_PREFIX: &str = "THESEUS_";

/// The names to try for `key`, in order: for "THESEUS_X" or "UTSUSHI_X", ["UTSUSHI_X",
/// "THESEUS_X"]; any other key is only itself.
pub fn names(key: &str) -> [Option<String>; 2] {
    let rest = key
        .strip_prefix(PREFIX)
        .or_else(|| key.strip_prefix(OLD_PREFIX));
    match rest {
        Some(rest) => [
            Some(format!("{PREFIX}{rest}")),
            Some(format!("{OLD_PREFIX}{rest}")),
        ],
        None => [Some(key.to_string()), None],
    }
}

/// `key`'s value from `get` (a lookup by exact name that returns None for an unset name): the
/// first of [`names`] that is set.
pub fn lookup<T>(key: &str, mut get: impl FnMut(&str) -> Option<T>) -> Option<T> {
    names(key).into_iter().flatten().find_map(|name| get(&name))
}

/// The name of `key` that is set in the process environment, if any (see [`names`]).
fn set_name(key: &str) -> Option<String> {
    lookup(key, |name| std::env::var_os(name).map(|_| name.to_string()))
}

/// As `std::env::var(key)`, with the new name first: the value of the first of [`names`] that
/// is set (an error if that one isn't Unicode), else `VarError::NotPresent`.
pub fn var(key: &str) -> Result<String, VarError> {
    match set_name(key) {
        Some(name) => std::env::var(name),
        None => Err(VarError::NotPresent),
    }
}

/// As `std::env::var_os(key)`, with the new name first.
pub fn var_os(key: &str) -> Option<OsString> {
    lookup(key, |name| std::env::var_os(name))
}

/// The names a build script should rerun on for `key` (`cargo:rerun-if-env-changed`).
pub fn rerun_names(key: &str) -> impl Iterator<Item = String> + use<> {
    names(key).into_iter().flatten()
}

/// The spellings of `key` other than `key` itself ("THESEUS_X": ["UTSUSHI_X"]): what a test or a
/// harness that sets `key` for itself or a child process removes, so that an `UTSUSHI_X` exported
/// in the user's shell doesn't shadow the value it sets (`Command::env_remove`).
pub fn other_names(key: &str) -> impl Iterator<Item = String> + use<> {
    let key = key.to_string();
    rerun_names(&key)
        .collect::<Vec<_>>()
        .into_iter()
        .filter(move |n| *n != key)
}

/// As `std::env::set_var(key, value)`, and the other spellings of `key` removed, so every read of
/// it sees `value` (tests that set a variable for the code under test).
///
/// # Safety
/// As `std::env::set_var`: no other thread may read or write the environment meanwhile.
pub unsafe fn set_var(key: &str, value: impl AsRef<std::ffi::OsStr>) {
    for other in other_names(key) {
        // SAFETY: the caller's.
        unsafe { std::env::remove_var(other) };
    }
    // SAFETY: the caller's.
    unsafe { std::env::set_var(key, value) };
}

/// As `std::env::remove_var(key)`, for every spelling of `key`.
///
/// # Safety
/// As `std::env::remove_var`.
pub unsafe fn remove_var(key: &str) {
    for name in rerun_names(key) {
        // SAFETY: the caller's.
        unsafe { std::env::remove_var(name) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn get(env: &HashMap<String, String>, key: &str) -> Option<String> {
        lookup(key, |name| env.get(name).cloned())
    }

    #[test]
    fn names_of_either_spelling() {
        let both = [Some("UTSUSHI_X".to_string()), Some("THESEUS_X".to_string())];
        assert_eq!(names("THESEUS_X"), both);
        assert_eq!(names("UTSUSHI_X"), both);
        assert_eq!(names("PATH"), [Some("PATH".to_string()), None]);
        // A prefix alone: the empty suffix, as written.
        assert_eq!(
            names("THESEUS_"),
            [Some("UTSUSHI_".to_string()), Some("THESEUS_".to_string())]
        );
    }

    #[test]
    fn old_name_still_read() {
        let e = env(&[("THESEUS_INTERP", "0")]);
        assert_eq!(get(&e, "THESEUS_INTERP").as_deref(), Some("0"));
        assert_eq!(get(&e, "UTSUSHI_INTERP").as_deref(), Some("0"));
    }

    #[test]
    fn new_name_read() {
        let e = env(&[("UTSUSHI_INTERP", "0")]);
        assert_eq!(get(&e, "THESEUS_INTERP").as_deref(), Some("0"));
    }

    #[test]
    fn new_name_wins() {
        let e = env(&[("THESEUS_SCREEN", "640x480"), ("UTSUSHI_SCREEN", "800x600")]);
        assert_eq!(get(&e, "THESEUS_SCREEN").as_deref(), Some("800x600"));
        assert_eq!(get(&e, "UTSUSHI_SCREEN").as_deref(), Some("800x600"));
    }

    #[test]
    fn new_name_set_empty_wins() {
        let e = env(&[("THESEUS_TRACE", "+"), ("UTSUSHI_TRACE", "")]);
        assert_eq!(get(&e, "THESEUS_TRACE").as_deref(), Some(""));
    }

    #[test]
    fn unset() {
        let e = env(&[("THESEUS_OTHER", "1")]);
        assert_eq!(get(&e, "THESEUS_INTERP"), None);
    }

    #[test]
    fn dynamic_key() {
        // kernel32's GetEnvironmentVariable: THESEUS_ENV_<name> (winapi kernel32/env.rs).
        let e = env(&[("UTSUSHI_ENV_DXL_LOG_STDERR", "1")]);
        assert_eq!(
            get(&e, &format!("THESEUS_ENV_{}", "DXL_LOG_STDERR")).as_deref(),
            Some("1")
        );
    }

    #[test]
    fn other_keys_as_they_are() {
        let e = env(&[
            ("SDL_VIDEODRIVER", "dummy"),
            ("UTSUSHI_SDL_VIDEODRIVER", "x"),
        ]);
        assert_eq!(get(&e, "SDL_VIDEODRIVER").as_deref(), Some("dummy"));
    }

    #[test]
    fn rerun_on_both() {
        let v: Vec<String> = rerun_names("THESEUS_EXTERN_BUILTINS").collect();
        assert_eq!(v, ["UTSUSHI_EXTERN_BUILTINS", "THESEUS_EXTERN_BUILTINS"]);
    }

    #[test]
    fn other_spellings() {
        let v: Vec<String> = other_names("THESEUS_X").collect();
        assert_eq!(v, ["UTSUSHI_X"]);
        let v: Vec<String> = other_names("UTSUSHI_X").collect();
        assert_eq!(v, ["THESEUS_X"]);
        assert_eq!(other_names("PATH").count(), 0);
    }

    /// A test's set_var wins over the other spelling already set (an UTSUSHI_X exported in the
    /// shell, with the test setting THESEUS_X); remove_var removes both.
    #[test]
    fn set_and_remove_every_spelling() {
        // SAFETY: only this test touches these names.
        unsafe {
            std::env::set_var("UTSUSHI_ENVVAR_SELFTEST_SET", "shell");
            set_var("THESEUS_ENVVAR_SELFTEST_SET", "test");
        }
        assert_eq!(var("THESEUS_ENVVAR_SELFTEST_SET").as_deref(), Ok("test"));
        assert_eq!(std::env::var_os("UTSUSHI_ENVVAR_SELFTEST_SET"), None);
        unsafe {
            std::env::set_var("UTSUSHI_ENVVAR_SELFTEST_SET", "shell");
            remove_var("THESEUS_ENVVAR_SELFTEST_SET");
        }
        assert_eq!(var_os("THESEUS_ENVVAR_SELFTEST_SET"), None);
    }

    // The process environment: names no other test uses (tests run in parallel threads).
    #[test]
    fn process_environment() {
        // SAFETY: only this test touches these names.
        unsafe {
            std::env::set_var("THESEUS_ENVVAR_SELFTEST_A", "old");
            std::env::set_var("THESEUS_ENVVAR_SELFTEST_B", "old");
            std::env::set_var("UTSUSHI_ENVVAR_SELFTEST_B", "new");
            std::env::set_var("UTSUSHI_ENVVAR_SELFTEST_C", "");
            std::env::set_var("THESEUS_ENVVAR_SELFTEST_C", "old");
        }
        assert_eq!(var("THESEUS_ENVVAR_SELFTEST_A").as_deref(), Ok("old"));
        assert_eq!(var("THESEUS_ENVVAR_SELFTEST_B").as_deref(), Ok("new"));
        assert_eq!(var("UTSUSHI_ENVVAR_SELFTEST_A").as_deref(), Ok("old"));
        assert_eq!(var("THESEUS_ENVVAR_SELFTEST_C").as_deref(), Ok(""));
        assert_eq!(var("THESEUS_ENVVAR_SELFTEST_D"), Err(VarError::NotPresent));
        assert_eq!(var_os("THESEUS_ENVVAR_SELFTEST_B"), Some("new".into()));
        assert_eq!(var_os("THESEUS_ENVVAR_SELFTEST_D"), None);
    }
}
