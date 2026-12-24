//! A file is there from the moment it is created, and every handle to it reads what any handle
//! wrote (issue 3002): timberwolf writes bench.wat through a FILE it never closes and opens the
//! file by name again at exit, to read back what the C runtime had flushed. Under Wine that
//! prints "bench.wat: 4096 bytes"; the in-memory file system kept the file to its first handle
//! until that closed, so the second open found nothing.
//!
//! Wine: dlls/kernel32/tests/file.c test_file_sharing (a file opened by name while a first
//! handle is open) and test_CopyFileA ("copying from an r+w opened and r shared file": the bytes
//! written through a handle that is still open are the file's contents).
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
/// Wine: dlls/kernel32/tests/file.c test_CreateFileA (CREATE_NEW on an existing file fails
/// with ERROR_FILE_EXISTS).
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
/// Wine: dlls/ntdll/tests/file.c test_file_rename_information (a file renamed through an open
/// handle that goes on being used).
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

/// A file deleted while a handle is open: the handle still reads and writes its bytes, the
/// name is free for a new, empty file, and closing the old handle brings nothing back.
/// Wine: dlls/ntdll/tests/file.c test_file_disposition_information (a deleted file's open
/// handle stays usable; the file is gone once it closes).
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
