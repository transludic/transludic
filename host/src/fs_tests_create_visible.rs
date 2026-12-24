//! A file is there from the moment it is created, and a handle opened while another one that can
//! change it is open shares its bytes with it (issue 3002): timberwolf writes bench.wat through a
//! FILE it never closes and opens the file by name again at exit, to read back what the C runtime
//! had flushed. Under Wine that prints "bench.wat: 4096 bytes"; the in-memory file system kept the file to its first handle
//! until that closed, so the second open found nothing.
//!
//! Expected values: deusex-web tools/wineprobe/kernel32_open_file_shared.c, recorded under Wine 12
//! (.wine.txt; the lines quoted below are its), and timberwolf's reference output (bench-wasm
//! stage/timberwolf/reference_output). What the page is given, and when, has no counterpart on
//! Windows: those expectations are issue 3070's (a save the page holds stays whole until the
//! program that rewrites it stores the new one) and 3072's (at the program's end it has them all).
//!
//! Two differences from Windows, both logged by kernel32 (faked!, issue 3071), are the native
//! hosts' behaviour, which this file system keeps: a deleted open file's name is free at once
//! (a_deleted_open_file_keeps_its_bytes_to_itself), and a rename replaces an open target. A third
//! is not covered here: a reader opened before the first writer keeps the bytes it opened (see
//! Live).
use super::mem::{self, page};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;

fn options() -> super::OpenOptions {
    super::OpenOptions::new()
}

fn open(path: &str, options: &super::OpenOptions) -> std::io::Result<mem::File> {
    mem::open(Path::new(path), *options)
}

fn len_in_dir(dir: &str, name: &str) -> Option<u64> {
    mem::read_dir(Path::new(dir))
        .unwrap()
        .into_iter()
        .find(|e| e.name == name)
        .map(|e| e.len)
}

fn page_file(path: &str) -> Option<Vec<u8>> {
    page::FILES.lock().unwrap().get(path).cloned()
}

/// What the C runtime's first flush of bench.wat holds: one 4096-byte buffer.
fn flushed() -> Vec<u8> {
    (0..4096u32).map(|i| (i * 7 + 3) as u8).collect()
}

/// timberwolf's sequence: fopen "w", one flushed buffer, no fclose, then fopen "rb" by name.
/// Its reference output: "bench.wat: 4096 bytes". Wine: "created: there=1 length=0",
/// "reader: length=5", "reader, more: r=1 " tail"", "closed: r=1 "first tail!"".
#[test]
fn a_second_open_reads_what_an_open_writer_wrote() {
    let (dir, path) = ("/t_create_visible", "/t_create_visible/bench.wat");
    let mut w = open(path, options().write(true).create(true).truncate(true)).unwrap();
    // The file exists as soon as it is created, empty.
    assert!(mem::exists(Path::new(path)));
    assert_eq!(len_in_dir(dir, "bench.wat"), Some(0));
    w.write_all(&flushed()).unwrap();
    assert_eq!(len_in_dir(dir, "bench.wat"), Some(4096));

    let mut r = open(path, options().read(true)).unwrap();
    assert_eq!(r.seek(SeekFrom::End(0)).unwrap(), 4096);
    r.seek(SeekFrom::Start(0)).unwrap();
    let mut read = Vec::new();
    r.read_to_end(&mut read).unwrap();
    assert_eq!(read, flushed());

    // What the writer adds afterwards is there for the reader too, at its own position.
    w.write_all(b"tail").unwrap();
    read.clear();
    r.read_to_end(&mut read).unwrap();
    assert_eq!(read, b"tail");

    // Closing the reader first leaves the writer's file whole; the page has it all once both
    // are closed.
    drop(r);
    w.write_all(b"!").unwrap();
    drop(w);
    let mut all = flushed();
    all.extend(b"tail!");
    assert_eq!(page_file(path), Some(all.clone()));
    let mut again = Vec::new();
    open(path, options().read(true))
        .unwrap()
        .read_to_end(&mut again)
        .unwrap();
    assert_eq!(again, all);
}

/// Two handles that write: each reads the other's bytes, and the file ends as the two left it,
/// whichever closes last.
/// Wine: "first writer reads: r=1 "aaBBBB"", "two writers left: r=1 "aaBBBB"".
#[test]
fn two_writers_share_one_file() {
    let path = "/t_create_visible2/shared.dat";
    let mut a = open(path, options().read(true).write(true).create(true)).unwrap();
    let mut b = open(path, options().read(true).write(true)).unwrap();
    a.write_all(b"aaaa").unwrap();
    b.seek(SeekFrom::Start(2)).unwrap();
    b.write_all(b"BBBB").unwrap();
    let mut read = Vec::new();
    a.seek(SeekFrom::Start(0)).unwrap();
    a.read_to_end(&mut read).unwrap();
    assert_eq!(read, b"aaBBBB");
    // The second handle closes first: the first one's close doesn't put its own copy back.
    drop(b);
    assert_eq!(page_file(path).as_deref(), Some(&b"aaBBBB"[..]));
    drop(a);
    assert_eq!(page_file(path).as_deref(), Some(&b"aaBBBB"[..]));
}

/// CREATE_NEW on a file whose creator still has it open: it exists.
/// Wine: "create new again: opened=0 error=80" (ERROR_FILE_EXISTS).
#[test]
fn create_new_sees_an_unclosed_new_file() {
    let path = "/t_create_visible3/once.tmp";
    let _w = open(path, options().write(true).create_new(true)).unwrap();
    let e = open(path, options().write(true).create_new(true))
        .err()
        .expect("the file is there");
    assert_eq!(e.kind(), ErrorKind::AlreadyExists);
}

/// A second open that truncates empties the file for the handle that is still open.
/// Wine: "truncated under the first handle: length=0".
#[test]
fn truncating_open_empties_the_open_file() {
    let path = "/t_create_visible4/log.txt";
    let mut a = open(path, options().read(true).write(true).create(true)).unwrap();
    a.write_all(b"old contents").unwrap();
    let b = open(path, options().write(true).create(true).truncate(true)).unwrap();
    assert_eq!(a.seek(SeekFrom::End(0)).unwrap(), 0);
    drop(b);
    drop(a);
    assert_eq!(page_file(path), Some(Vec::new()));
}

/// A large file the page holds, opened for writing and then, while that handle is open, for
/// reading: the reader gets the writer's bytes, not the page's older version read in parts.
/// (As a_second_open_reads_what_an_open_writer_wrote, for a file longer than a block.)
#[test]
fn a_reader_of_a_large_file_shares_its_open_writer() {
    let path = "/t_create_visible5/big.sav";
    let len = 600 << 10;
    page::FILES
        .lock()
        .unwrap()
        .insert(path.to_string(), vec![1u8; len]);
    mem::mount_remote(path, len as u64);
    let mut w = open(path, options().read(true).write(true)).unwrap();
    w.seek(SeekFrom::Start(300 << 10)).unwrap();
    w.write_all(&[2u8; 16]).unwrap();
    let mut r = open(path, options().read(true)).unwrap();
    r.seek(SeekFrom::Start((300 << 10) - 1)).unwrap();
    let mut got = [0u8; 18];
    r.read_exact(&mut got).unwrap();
    let mut want = [2u8; 18];
    want[0] = 1;
    want[17] = 1;
    assert_eq!(got, want);
    assert_eq!(r.seek(SeekFrom::End(0)).unwrap(), len as u64);
}

/// Renaming or copying a file that is open takes the bytes written so far, and the open file
/// moves with its name: what the handle writes afterwards is the renamed file's, and the old
/// name doesn't come back when the handle closes.
/// Wine: "copy: r=1 "written"", "old name: not opened, error 2", "new name: r=1 "written"",
/// "new name, written on: r=1 "written more"", and the same two once closed.
#[test]
fn an_open_file_moves_with_its_name() {
    let dir = "/t_create_visible6";
    let (path, moved, copied) = (
        format!("{dir}/a.dat"),
        format!("{dir}/b.dat"),
        format!("{dir}/c.dat"),
    );
    let mut w = open(&path, options().write(true).create(true)).unwrap();
    w.write_all(b"written").unwrap();
    mem::copy(Path::new(&path), Path::new(&copied)).unwrap();
    assert_eq!(page_file(&copied).as_deref(), Some(&b"written"[..]));
    mem::rename(Path::new(&path), Path::new(&moved)).unwrap();
    assert_eq!(page_file(&moved).as_deref(), Some(&b"written"[..]));
    assert!(!mem::exists(Path::new(&path)));

    w.write_all(b" more").unwrap();
    let mut read = Vec::new();
    open(&moved, options().read(true))
        .unwrap()
        .read_to_end(&mut read)
        .unwrap();
    assert_eq!(read, b"written more");
    drop(w);
    assert_eq!(page_file(&moved).as_deref(), Some(&b"written more"[..]));
    assert!(!mem::exists(Path::new(&path)));
    assert_eq!(page_file(&path), None);
}

/// A file deleted while a handle is open: the handle still reads and writes its bytes (Wine:
/// "deleted file's handle: r=1 "old bytes, still""), and closing it brings nothing back.
///
/// The name is free for a new, empty file at once, as on the native hosts (POSIX unlink: the link
/// goes before unlink returns, the contents stay until the last reference closes). That differs
/// from Windows, where opening the name fails with ERROR_ACCESS_DENIED until the last handle
/// closes (Wine: dlls/ntdll/tests/file.c 3312-3319 test_file_disposition_information, todo_wine;
/// Wine 12 itself opens the old file: "deleted name: r=1 "old bytes""): logged, kernel32
/// wide.rs delete_file.
#[test]
fn a_deleted_open_file_keeps_its_bytes_to_itself() {
    let path = "/t_create_visible7/gone.tmp";
    let mut old = open(path, options().read(true).write(true).create(true)).unwrap();
    old.write_all(b"old bytes").unwrap();
    mem::remove_file(Path::new(path)).unwrap();
    assert!(!mem::exists(Path::new(path)));

    let mut new = open(path, options().read(true).write(true).create(true)).unwrap();
    assert_eq!(new.seek(SeekFrom::End(0)).unwrap(), 0);
    new.write_all(b"new").unwrap();
    old.write_all(b", still").unwrap();
    old.seek(SeekFrom::Start(0)).unwrap();
    let mut read = Vec::new();
    old.read_to_end(&mut read).unwrap();
    assert_eq!(read, b"old bytes, still");
    drop(old);
    assert_eq!(page_file(path), None, "the deleted file isn't stored");
    drop(new);
    assert_eq!(page_file(path).as_deref(), Some(&b"new"[..]));
}

/// What GetFileAttributesEx, _stat and winapi's prefetch do: open to read, look, close.
fn look(path: &str) -> u64 {
    let mut f = open(path, options().read(true)).unwrap();
    let len = f.seek(SeekFrom::End(0)).unwrap();
    f.flush().unwrap();
    len
}

/// The page holds a save of 1000 bytes that the program is rewriting: looking at the file, by a
/// handle that can't change it, doesn't give the page the unfinished one in the old one's place
/// (issue 3070: a page closed then loses the save). The writer's own flush does, and its close.
#[test]
fn a_look_at_a_half_written_file_stores_nothing() {
    let path = "/t_create_visible8/save.dat";
    let old = vec![1u8; 1000];
    page::FILES
        .lock()
        .unwrap()
        .insert(path.to_string(), old.clone());
    mem::mount_remote(path, 1000);
    let mut w = open(path, options().write(true).create(true).truncate(true)).unwrap();
    w.write_all(&[2; 10]).unwrap();
    assert_eq!(look(path), 10);
    assert_eq!(page_file(path), Some(old.clone()));
    // Nor does a handle that could write and didn't.
    drop(open(path, options().read(true).write(true)).unwrap());
    assert_eq!(page_file(path), Some(old));

    w.flush().unwrap();
    assert_eq!(page_file(path), Some(vec![2; 10]));
    w.write_all(&[3; 5]).unwrap();
    assert_eq!(look(path), 15);
    assert_eq!(page_file(path), Some(vec![2; 10]));
    // The writer closes while a reader is open: its close stores, the reader's has nothing to.
    let r = open(path, options().read(true)).unwrap();
    drop(w);
    let new = [vec![2u8; 10], vec![3; 5]].concat();
    assert_eq!(page_file(path), Some(new.clone()));
    drop(r);
    assert_eq!(page_file(path), Some(new));
}

/// A program that looks at its log's length after every line: the page isn't given the whole log
/// each time (issue 3070: 200 looks at a 1 MB log stored 100 MB), but once, at the close.
#[test]
fn looks_at_a_growing_file_store_nothing() {
    let path = "/t_create_visible9/log.txt";
    let mut w = open(path, options().write(true).create(true)).unwrap();
    for i in 1..=200 {
        w.write_all(&[3; 5000]).unwrap();
        assert_eq!(look(path), i * 5000);
        // (Never stored, so the page has no such file.)
        assert_eq!(page_file(path), None);
    }
    drop(w);
    assert_eq!(page_file(path).map(|f| f.len()), Some(1_000_000));
}

/// A handle that empties the file as it opens it changed it, though it can't write (kernel32's
/// CREATE_ALWAYS with read access): its close stores the empty file, also when a writer that
/// changed nothing has the file open.
#[test]
fn a_truncating_open_without_write_access_stores() {
    let path = "/t_create_visible10/empty.dat";
    for with_writer in [false, true] {
        page::FILES
            .lock()
            .unwrap()
            .insert(path.to_string(), vec![1; 100]);
        mem::mount_remote(path, 100);
        let w = with_writer.then(|| open(path, options().write(true)).unwrap());
        let t = open(path, options().read(true).truncate(true)).unwrap();
        assert_eq!(page_file(path), Some(vec![1; 100]));
        drop(t);
        assert_eq!(page_file(path), Some(Vec::new()));
        drop(w);
        assert_eq!(page_file(path), Some(Vec::new()));
    }
}

/// A program that ends without closing its files (timberwolf's bench.wat): the page gets every
/// file a handle changed, once, and nothing of one that was only looked at or was deleted
/// (issue 3072). Windows closes a process's handles when it ends (Microsoft: ExitProcess).
#[test]
fn an_exit_stores_the_files_left_open() {
    let (a, b, gone, seen) = (
        "/t_create_visible11/bench.wat",
        "/t_create_visible11/new.txt",
        "/t_create_visible11/gone.tmp",
        "/t_create_visible11/seen.dat",
    );
    page::FILES
        .lock()
        .unwrap()
        .insert(seen.to_string(), vec![1; 10]);
    mem::mount_remote(seen, 10);
    let mut wa = open(a, options().write(true).create(true)).unwrap();
    wa.write_all(&flushed()).unwrap();
    let _wb = open(b, options().write(true).create(true)).unwrap();
    let mut wg = open(gone, options().write(true).create(true)).unwrap();
    wg.write_all(b"temporary").unwrap();
    mem::remove_file(Path::new(gone)).unwrap();
    let _seen = open(seen, options().read(true).write(true)).unwrap();
    assert_eq!((page_file(a), page_file(b)), (None, None));

    mem::store_open("/t_create_visible11");
    assert_eq!(page_file(a), Some(flushed()));
    assert_eq!(page_file(b), Some(Vec::new()));
    assert_eq!(page_file(gone), None);
    assert_eq!(page_file(seen), Some(vec![1; 10]));

    // Once: nothing changed since, so nothing is given again.
    page::FILES.lock().unwrap().remove(a);
    mem::store_open("/t_create_visible11");
    assert_eq!(page_file(a), None);
}
