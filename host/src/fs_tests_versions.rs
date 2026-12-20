//! A file rewritten while another thread opens it (issue 974): the reader reads one version,
//! the old or the new, never the old one's first block and the new one's rest.
use super::mem::{self, page};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Larger than a block (256 KB): read in parts, through the block cache.
const LEN: usize = 3 * (256 << 10);

fn options() -> super::OpenOptions {
    super::OpenOptions::new()
}

#[test]
fn a_reader_opened_during_a_rewrite_reads_one_version() {
    let path = "/versions974/pkg.u";
    page::FILES
        .lock()
        .unwrap()
        .insert(path.to_string(), vec![1u8; LEN]);
    mem::mount_remote(path, LEN as u64);

    // As the writer gives the page its new version: a reader opens the file on another thread
    // and reads its first bytes, while the page still has the old version.
    let reader = Arc::new(Mutex::new(None));
    let (stored_tx, stored_rx) = mpsc::channel::<()>();
    let hook_reader = reader.clone();
    *page::ON_PERSIST.lock().unwrap() = Some((
        path.to_string(),
        Box::new(move || {
            let (opened_tx, opened_rx) = mpsc::channel::<()>();
            let thread = std::thread::spawn(move || {
                let mut f = mem::open(Path::new(path), *options().read(true)).unwrap();
                let mut first = vec![0u8; 1024];
                f.read_exact(&mut first).unwrap();
                let _ = opened_tx.send(());
                // The rest once the rewrite is done.
                let _ = stored_rx.recv_timeout(Duration::from_secs(5));
                let mut rest = Vec::new();
                f.read_to_end(&mut rest).unwrap();
                first.extend(rest);
                first
            });
            *hook_reader.lock().unwrap() = Some(thread);
            // (Blocked until the rewrite is done, as it should be, the reader can't say so.)
            let _ = opened_rx.recv_timeout(Duration::from_millis(300));
        }),
    ));

    let mut w = mem::open(Path::new(path), *options().write(true).truncate(true)).unwrap();
    w.write_all(&vec![2u8; LEN]).unwrap();
    drop(w);
    stored_tx.send(()).unwrap();

    let read = reader.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!(read.len(), LEN);
    let ones = read.iter().filter(|&&b| b == 1).count();
    assert!(
        ones == 0 || ones == LEN,
        "{ones} bytes of the old version, {} of the new",
        LEN - ones
    );
}
