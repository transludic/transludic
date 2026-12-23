//! same_file (kernel32's loader: a DLL loaded through one hard-link name is found through the
//! other, as Wine's find_fileid_module finds it by file id): two names of one file are the same
//! file, two files with the same bytes aren't, a missing name is none.

#[test]
fn hard_link_names_are_one_file() {
    let dir = std::env::temp_dir().join(format!("theseus-same-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
    std::fs::write(&a, b"one").unwrap();
    std::fs::write(&c, b"one").unwrap();
    // A copy with the same bytes is another file; a missing name is no file.
    assert!(!super::same_file(&a, &c));
    assert!(!super::same_file(&a, &b));
    if envvar::var("THESEUS_FS_OVERLAY").is_ok_and(|v| v == "1") {
        // The overlay has no second names (hard_link refuses), so no identities either.
        assert!(!super::same_file(&a, &a));
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert!(super::same_file(&a, &a));
    std::fs::hard_link(&a, &b).unwrap();
    assert!(super::same_file(&a, &b) && super::same_file(&b, &a));
    let _ = std::fs::remove_dir_all(&dir);
}
