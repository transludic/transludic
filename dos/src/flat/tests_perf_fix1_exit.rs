//! P27: DOS exit paths must store open files before ending the run.

use std::sync::atomic::Ordering;

struct Stopped(i32);

fn stop(code: i32) -> ! {
    std::panic::resume_unwind(Box::new(Stopped(code)))
}

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("theseus-dos-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Write a file through DOS `Files` without closing the handle, then end via `end_web_run`:
/// `store_open_files` runs before stopping and the bytes are present on disk.
#[test]
fn dos_web_exit_stores_open_files() {
    let tmp = TempDir::new("p27-web-exit");
    let mut files = super::files::Files::new();
    files.root = tmp.0.clone();
    let h = files
        .open("UNCLOSED.DAT", 2, true)
        .expect("create DOS file");
    assert_eq!(
        files.get(h).unwrap().write(b"saved before exit").unwrap(),
        17
    );

    let before = host::fs::open_stores_counted();
    crate::ENDED.store(false, Ordering::Relaxed);
    let r = std::panic::catch_unwind(|| super::end_web_run(0, stop));
    let code = r
        .err()
        .and_then(|e| e.downcast_ref::<Stopped>().map(|s| s.0));
    assert_eq!(code, Some(0));
    assert!(crate::ENDED.load(Ordering::Relaxed));
    assert!(
        host::fs::open_stores_counted() > before,
        "end_web_run/report_exit must call host::fs::store_open_files()"
    );
    assert_eq!(
        std::fs::read(tmp.0.join("UNCLOSED.DAT")).unwrap(),
        b"saved before exit"
    );
    files.close(h);
}

/// Write a file through DOS `Files` without closing the handle, then finish an entry-point
/// return: `store_open_files` runs and the bytes are present on disk.
#[test]
fn dos_entry_return_stores_open_files() {
    let tmp = TempDir::new("p27-entry-return");
    let mut files = super::files::Files::new();
    files.root = tmp.0.clone();
    let h = files.open("RETFILE.DAT", 2, true).expect("create DOS file");
    assert_eq!(
        files.get(h).unwrap().write(b"returned from entry").unwrap(),
        19
    );

    let before = host::fs::open_stores_counted();
    super::finish_entry_return(0);
    assert!(
        host::fs::open_stores_counted() > before,
        "entry return path must call host::fs::store_open_files()"
    );
    assert_eq!(
        std::fs::read(tmp.0.join("RETFILE.DAT")).unwrap(),
        b"returned from entry"
    );
    files.close(h);
}
