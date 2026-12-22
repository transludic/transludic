//! hard_link (issue 2539: kernel32's CreateHardLink): natively a second name for the same file,
//! so a write through one name is read through the other; the browser's store has none.
use std::io::Write;

#[test]
fn native_link_names_the_same_file() {
    let dir = std::env::temp_dir().join(format!("theseus-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a"), dir.join("b"));
    std::fs::write(&a, b"one").unwrap();
    // An exported THESEUS_FS_OVERLAY=1 (the test bots) puts this process on the in-memory
    // overlay, which has no second names: the refusal, and no name made.
    if envvar::var("THESEUS_FS_OVERLAY").is_ok_and(|v| v == "1") {
        let e = super::hard_link(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
        assert!(!b.exists());
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    super::hard_link(&a, &b).unwrap();
    assert_eq!(super::read(&b).unwrap(), b"one");
    // A write through the new name shows through the old one (a copy wouldn't).
    let mut f = super::OpenOptions::new().write(true).open(&b).unwrap();
    f.write_all(b"two").unwrap();
    drop(f);
    assert_eq!(super::read(&a).unwrap(), b"two");
    // Linking onto an existing name fails and leaves it alone.
    std::fs::write(dir.join("c"), b"c").unwrap();
    assert!(super::hard_link(&a, &dir.join("c")).is_err());
    assert_eq!(super::read(dir.join("c")).unwrap(), b"c");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn browser_store_refuses_links() {
    let e =
        super::mem::hard_link(std::path::Path::new("/a"), std::path::Path::new("/b")).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::Unsupported);
}
