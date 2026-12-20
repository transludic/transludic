//! A per-process scratch directory for kernel32 tests that touch the host file system (issue 1420).

/// `$TMP/<name>-<pid>`, emptied first and made the current directory. A directory a crashed or
/// earlier run left under the same name would otherwise survive: pids are reused, and a test that
/// expects CreateDirectoryA("w") to succeed then fails because w\ is already there.
pub(super) fn fresh_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    // Nothing to remove is the usual case, so a NotFound error is expected.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

#[test]
fn fresh_dir_empties_a_dir_a_reused_pid_left() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::fresh_dir_empties_a_dir_a_reused_pid_left"
        ),
        || {
            let name = "winapi-k32tmpdir";
            let stale = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
            std::fs::create_dir_all(stale.join("w")).unwrap();
            let dir = fresh_dir(name);
            assert_eq!(dir, stale);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
