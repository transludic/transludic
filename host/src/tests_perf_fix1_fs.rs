//! P30: a failed write to an in-memory file must not mark it dirty or changed.

use super::OpenOptions;
use super::mem::{self, page};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

fn page_len(path: &str) -> Option<usize> {
    page::FILES.lock().unwrap().get(path).map(|d| d.len())
}

#[test]
fn failed_write_does_not_mark_file_dirty_or_changed() {
    let dir = "/t_p30_failed_write";
    let path = "/t_p30_failed_write/cfg.ini";
    mem::mount(path, vec![1, 2, 3, 4]);
    assert_eq!(page_len(path), None);

    let mut f = mem::open(Path::new(path), *OpenOptions::new().read(true).write(true)).unwrap();
    // Seek past MEM_FILE_MAX (4 GiB) so mem_write_at fails with StorageFull.
    f.seek(SeekFrom::Start(1 << 33)).unwrap();
    let err = f.write(b"abc").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::StorageFull);

    // Neither store_open (live.dirty) nor flush/drop (self.changed) should persist the unchanged file.
    mem::store_open(dir);
    assert_eq!(
        page_len(path),
        None,
        "failed write marked live.dirty and stored unchanged file"
    );
    f.flush().unwrap();
    assert_eq!(
        page_len(path),
        None,
        "failed write marked self.changed and flushed unchanged file"
    );
    drop(f);
    assert_eq!(
        page_len(path),
        None,
        "failed write caused Drop to store unchanged file"
    );

    // A write that actually succeeds must still mark dirty/changed and persist on close.
    let mut f = mem::open(Path::new(path), *OpenOptions::new().read(true).write(true)).unwrap();
    f.write_all(b"ok").unwrap();
    drop(f);
    assert_eq!(page_len(path), Some(4));
}
