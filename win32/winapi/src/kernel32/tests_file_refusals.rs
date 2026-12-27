//! What Windows refuses to do to a file (issue 3504): DeleteFile's errors, deleting and renaming
//! a file that an open handle doesn't share for deletion, replacing one that is open, and what a
//! file mapping or view keeps from later opens, deletes and replaces.
//! tests_file_refusals_x64.rs has the 64-bit callers.
// Expected values: Wine's dlls/kernel32/tests/file.c (test_DeleteFileA 1874-1948,
// test_DeleteFileW 1950-1981, test_MoveFileA 2038-2067, test_file_sharing 2657-2718 with
// is_sharing_map_compatible 2558-2565, test_file_readonly_access 6325-6332, test_move_file
// 6543-6576); what a mapped file takes (truncate, delete, move, being replaced) is recorded in
// deusex-web's tools/wineprobe/file_mapped.wine.txt.

use super::test_tmpdir::fresh_dir;
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const DELETE: u32 = 0x1_0000;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const SHARE_DELETE: u32 = 4;
const SHARE_ALL: u32 = SHARE_READ | SHARE_WRITE | SHARE_DELETE;
const DELETE_ON_CLOSE: u32 = 0x0400_0000;
const REPLACE_EXISTING: u32 = 1;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_WRITECOPY: u32 = 0x08;
const SEC_IMAGE: u32 = 0x0100_0000;
const FILE_MAP_READ: u32 = 4;

const ACCESS_DENIED: u32 = 5;
const PATH_NOT_FOUND: u32 = 3;
const SHARING_VIOLATION: u32 = 32;
const USER_MAPPED_FILE: u32 = 1224;

const FROM: u32 = 0x2000;
const TO: u32 = 0x3000;

fn setup() -> Context {
    let ctx = context();
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx
}

fn put(ctx: &mut Context, addr: u32, name: &str) -> Ptr<u8> {
    for (i, b) in name.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    Ptr::new(addr)
}

fn put_wide(ctx: &mut Context, addr: u32, name: &str) -> Ptr<u16> {
    for (i, c) in name.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, c);
    }
    Ptr::new(addr)
}

fn file(name: &str) {
    std::fs::write(name, b"0123456789").unwrap();
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(name).unwrap_or_default()
}

fn open_as(
    ctx: &mut Context,
    name: &str,
    access: u32,
    share: u32,
    disposition: CreationDisposition,
    flags: u32,
) -> crate::HANDLE {
    let name = put(ctx, FROM, name);
    set_last_error(0xdead_beef);
    CreateFileA(
        ctx,
        name,
        access,
        share,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    )
}

fn open(ctx: &mut Context, name: &str, access: u32, share: u32) -> crate::HANDLE {
    open_as(
        ctx,
        name,
        access,
        share,
        CreationDisposition::OPEN_EXISTING,
        0x80,
    )
}

/// The error of an open that must fail.
#[track_caller]
fn refused(ctx: &mut Context, h: crate::HANDLE) -> u32 {
    if !h.is_invalid() {
        CloseHandle(ctx, h);
        panic!("the open succeeded");
    }
    last_error()
}

#[track_caller]
fn opens(ctx: &mut Context, h: crate::HANDLE) {
    assert!(!h.is_invalid(), "open refused with {}", last_error());
    assert!(CloseHandle(ctx, h));
}

fn delete(ctx: &mut Context, name: &str) -> Result<(), u32> {
    let name = put(ctx, FROM, name);
    set_last_error(0xdead_beef);
    DeleteFileA(ctx, name).then_some(()).ok_or_else(last_error)
}

fn rename(ctx: &mut Context, from: &str, to: &str, flags: u32) -> Result<(), u32> {
    let (from, to) = (put(ctx, FROM, from), put(ctx, TO, to));
    set_last_error(0xdead_beef);
    MoveFileExA(ctx, from, to, flags)
        .then_some(())
        .ok_or_else(last_error)
}

/// A mapping of `name` with `protect`, the file handle closed again.
fn mapping(ctx: &mut Context, name: &str, protect: u32) -> crate::HANDLE {
    let access = if protect == PAGE_READWRITE {
        GENERIC_READ | GENERIC_WRITE
    } else {
        GENERIC_READ
    };
    let h = open(ctx, name, access, 0);
    assert!(!h.is_invalid());
    let m = CreateFileMappingA(ctx, h, 0, protect, 0, 0, 0);
    assert!(!m.is_null(), "mapping refused with {}", last_error());
    assert!(CloseHandle(ctx, h));
    m
}

macro_rules! own_process {
    ($name:ident, $dir:literal, |$ctx:ident| $body:block) => {
        #[test]
        fn $name() {
            in_own_process(concat!(module_path!(), "::", stringify!($name)), || {
                let dir = fresh_dir($dir);
                let mut context = setup();
                let $ctx = &mut context;
                $body
                std::env::set_current_dir(std::env::temp_dir()).unwrap();
                let _ = std::fs::remove_dir_all(dir);
            });
        }
    };
}

own_process!(delete_file_errors, "winapi-refuse-delete", |ctx| {
    // 1880-1890: DeleteFileA of NULL and of an empty name.
    set_last_error(0xdead_beef);
    assert!(!DeleteFileA(ctx, Ptr::new(0)));
    assert_eq!(last_error(), PATH_NOT_FOUND);
    assert_eq!(delete(ctx, ""), Err(PATH_NOT_FOUND));
    // 1965-1969: the same through DeleteFileW.
    set_last_error(0xdead_beef);
    assert!(!DeleteFileW(ctx, Ptr::new(0)));
    assert_eq!(last_error(), PATH_NOT_FOUND);
    let empty = put_wide(ctx, FROM, "");
    set_last_error(0xdead_beef);
    assert!(!DeleteFileW(ctx, empty));
    assert_eq!(last_error(), PATH_NOT_FOUND);
    // 1919-1923, and 1976-1979 for a directory with something in it.
    std::fs::create_dir_all("testdir").unwrap();
    assert_eq!(delete(ctx, "testdir"), Err(ACCESS_DENIED));
    std::fs::create_dir_all("testdir/sub").unwrap();
    assert_eq!(delete(ctx, "testdir"), Err(ACCESS_DENIED));
    assert!(std::path::Path::new("testdir/sub").is_dir());
    assert_eq!(delete(ctx, "nonexist.txt"), Err(2));
});

own_process!(a_handle_without_share_delete, "winapi-refuse-held", |ctx| {
    file("held");
    let h = open(
        ctx,
        "held",
        GENERIC_READ | GENERIC_WRITE,
        SHARE_READ | SHARE_WRITE,
    );
    assert!(!h.is_invalid());
    assert_eq!(delete(ctx, "held"), Err(SHARING_VIOLATION));
    assert_eq!(rename(ctx, "held", "moved", 0), Err(SHARING_VIOLATION));
    assert_eq!(
        rename(ctx, "held", "moved", REPLACE_EXISTING),
        Err(SHARING_VIOLATION)
    );
    // A NULL target deletes.
    let name = put(ctx, FROM, "held");
    set_last_error(0xdead_beef);
    assert!(!MoveFileExA(ctx, name, Ptr::new(0), 0));
    assert_eq!(last_error(), SHARING_VIOLATION);
    assert_eq!(read("held"), b"0123456789");
    assert!(!std::path::Path::new("moved").exists());
    // Gone with the last handle: the file can be deleted at once.
    assert!(CloseHandle(ctx, h));
    assert_eq!(delete(ctx, "held"), Ok(()));
    assert!(!std::path::Path::new("held").exists());
});

// 6543-6553: DELETE access that shares nothing refuses the move; a handle with no data access
// shares everything.
own_process!(
    the_access_of_the_holder_counts,
    "winapi-refuse-access",
    |ctx| {
        file("a");
        let h = open(ctx, "a", DELETE, 0);
        assert_eq!(rename(ctx, "a", "b", 0), Err(SHARING_VIOLATION));
        assert!(CloseHandle(ctx, h));
        let h = open(ctx, "a", 0, 0);
        assert!(!h.is_invalid());
        assert_eq!(rename(ctx, "a", "b", 0), Ok(()));
        assert!(CloseHandle(ctx, h));
        assert_eq!(read("b"), b"0123456789");
    }
);

// 6562-6569: an open target is not replaced, though it shares everything.
own_process!(replacing_an_open_file, "winapi-refuse-replace", |ctx| {
    std::fs::write("target", b"target").unwrap();
    std::fs::write("source", b"source").unwrap();
    let h = open(ctx, "target", GENERIC_ALL, SHARE_ALL);
    assert!(!h.is_invalid());
    assert_eq!(
        rename(ctx, "source", "target", REPLACE_EXISTING),
        Err(ACCESS_DENIED)
    );
    assert_eq!(read("target"), b"target");
    assert_eq!(read("source"), b"source");
    assert!(CloseHandle(ctx, h));
    assert_eq!(rename(ctx, "source", "target", REPLACE_EXISTING), Ok(()));
    assert_eq!(read("target"), b"source");
});

// ReplaceFile is made to replace a file that is in use: what MoveFileEx refuses, it does.
own_process!(
    replace_file_of_an_open_file,
    "winapi-refuse-replacefile",
    |ctx| {
        std::fs::write("target", b"target").unwrap();
        std::fs::write("source", b"source").unwrap();
        let h = open(ctx, "target", GENERIC_READ, SHARE_ALL);
        assert!(!h.is_invalid());
        let target = put_wide(ctx, FROM, "target");
        let source = put_wide(ctx, TO, "source");
        assert!(
            ReplaceFileW(ctx, target, source, Ptr::new(0), 0, 0, 0),
            "refused with {}",
            last_error()
        );
        assert_eq!(read("target"), b"source");
        assert!(CloseHandle(ctx, h));
    }
);

// 6325-6332.
own_process!(
    delete_on_close_of_a_read_only_file,
    "winapi-refuse-ro",
    |ctx| {
        file("ro");
        let name = put(ctx, FROM, "ro");
        assert!(SetFileAttributesA(ctx, name, 1)); // FILE_ATTRIBUTE_READONLY
        let h = open_as(
            ctx,
            "ro",
            DELETE,
            SHARE_ALL,
            CreationDisposition::OPEN_EXISTING,
            DELETE_ON_CLOSE | 0x80,
        );
        assert_eq!(refused(ctx, h), ACCESS_DENIED);
        let h = open(ctx, "ro", DELETE, SHARE_ALL);
        opens(ctx, h);
        assert_eq!(read("ro"), b"0123456789");
        let name = put(ctx, FROM, "ro");
        assert!(SetFileAttributesA(ctx, name, 0x80));
    }
);

// test_DeleteFileA 1928-1945, and test_file_sharing 2657-2718 for SEC_IMAGE.
own_process!(an_image_mapping, "winapi-refuse-image", |ctx| {
    file("image");
    let h = open(ctx, "image", GENERIC_READ, SHARE_READ | SHARE_DELETE);
    let m = CreateFileMappingA(ctx, h, 0, PAGE_READONLY | SEC_IMAGE, 0, 0, 0);
    assert!(!m.is_null());
    assert_eq!(delete(ctx, "image"), Err(ACCESS_DENIED));
    assert!(CloseHandle(ctx, h));
    assert_eq!(delete(ctx, "image"), Err(ACCESS_DENIED));

    let overwrite = open_as(
        ctx,
        "image",
        GENERIC_WRITE,
        SHARE_READ | SHARE_WRITE,
        CreationDisposition::CREATE_ALWAYS,
        0x80,
    );
    assert_eq!(refused(ctx, overwrite), SHARING_VIOLATION);
    let write = open(ctx, "image", GENERIC_WRITE, SHARE_ALL);
    assert_eq!(refused(ctx, write), SHARING_VIOLATION);
    // tools/wineprobe/file_mapped.wine.txt
    let truncate = open_as(
        ctx,
        "image",
        GENERIC_WRITE,
        SHARE_ALL,
        CreationDisposition::TRUNCATE_EXISTING,
        0x80,
    );
    assert_eq!(refused(ctx, truncate), SHARING_VIOLATION);
    let unlink = open_as(
        ctx,
        "image",
        GENERIC_READ,
        SHARE_READ | SHARE_WRITE,
        CreationDisposition::OPEN_EXISTING,
        DELETE_ON_CLOSE,
    );
    assert_eq!(refused(ctx, unlink), ACCESS_DENIED);
    let reader = open(ctx, "image", GENERIC_READ, 0);
    opens(ctx, reader);
    assert_eq!(read("image"), b"0123456789");

    assert!(CloseHandle(ctx, m));
    assert_eq!(delete(ctx, "image"), Ok(()));
});

// test_file_sharing 2657-2704: data mappings.
own_process!(a_data_mapping, "winapi-refuse-data", |ctx| {
    for protect in [PAGE_READONLY, PAGE_WRITECOPY, PAGE_READWRITE] {
        file("data");
        let m = mapping(ctx, "data", protect);
        let overwrite = open_as(
            ctx,
            "data",
            GENERIC_WRITE,
            SHARE_READ | SHARE_WRITE,
            CreationDisposition::CREATE_ALWAYS,
            0x80,
        );
        assert_eq!(refused(ctx, overwrite), USER_MAPPED_FILE, "{protect:#x}");
        // tools/wineprobe/file_mapped.wine.txt
        let truncate = open_as(
            ctx,
            "data",
            GENERIC_WRITE,
            SHARE_ALL,
            CreationDisposition::TRUNCATE_EXISTING,
            0x80,
        );
        assert_eq!(refused(ctx, truncate), USER_MAPPED_FILE, "{protect:#x}");
        assert_eq!(read("data"), b"0123456789", "{protect:#x}");
        let write = open(ctx, "data", GENERIC_WRITE, SHARE_ALL);
        opens(ctx, write);
        // 2558-2561: a writable mapping refuses an open that doesn't share writing.
        let reader = open(ctx, "data", GENERIC_READ, SHARE_READ | SHARE_DELETE);
        if protect == PAGE_READWRITE {
            assert_eq!(refused(ctx, reader), SHARING_VIOLATION);
        } else {
            opens(ctx, reader);
        }
        // 2709-2718: delete-on-close goes over a data mapping.
        let unlink = open_as(
            ctx,
            "data",
            GENERIC_READ,
            SHARE_READ | SHARE_WRITE,
            CreationDisposition::OPEN_EXISTING,
            DELETE_ON_CLOSE,
        );
        opens(ctx, unlink);
        assert!(!std::path::Path::new("data").exists(), "{protect:#x}");
        // The mapping is of the deleted file, not of the next one of its name.
        file("data");
        let overwrite = open_as(
            ctx,
            "data",
            GENERIC_WRITE,
            0,
            CreationDisposition::CREATE_ALWAYS,
            0x80,
        );
        opens(ctx, overwrite);
        assert!(CloseHandle(ctx, m));
    }
    // tools/wineprobe/file_mapped.wine.txt: a data-mapped file is moved and deleted, and not
    // replaced.
    for protect in [PAGE_READONLY, PAGE_WRITECOPY, PAGE_READWRITE] {
        file("data");
        let m = mapping(ctx, "data", protect);
        assert_eq!(rename(ctx, "data", "moved", 0), Ok(()), "{protect:#x}");
        std::fs::write("other", b"other").unwrap();
        assert_eq!(
            rename(ctx, "other", "moved", REPLACE_EXISTING),
            Err(ACCESS_DENIED),
            "{protect:#x}"
        );
        assert_eq!(read("moved"), b"0123456789", "{protect:#x}");
        assert_eq!(read("other"), b"other", "{protect:#x}");
        assert_eq!(delete(ctx, "moved"), Ok(()), "{protect:#x}");
        assert!(CloseHandle(ctx, m));
    }
});

own_process!(a_view_holds_the_file, "winapi-refuse-view", |ctx| {
    // Memory for the view.
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    {
        let mut m = super::state::mappings();
        m.set_limit(0x40_0000);
        assert!(m.reserve_at("low".into(), 0, 0x10000));
    }
    file("viewed");
    let m = mapping(ctx, "viewed", PAGE_READONLY);
    let view = MapViewOfFile(ctx, m, FILE_MAP_READ, 0, 0, 0);
    assert_ne!(view, 0);
    assert!(CloseHandle(ctx, m));
    let overwrite = open_as(
        ctx,
        "viewed",
        GENERIC_WRITE,
        SHARE_ALL,
        CreationDisposition::CREATE_ALWAYS,
        0x80,
    );
    assert_eq!(refused(ctx, overwrite), USER_MAPPED_FILE);
    assert!(UnmapViewOfFile(ctx, view));
    let overwrite = open_as(
        ctx,
        "viewed",
        GENERIC_WRITE,
        SHARE_ALL,
        CreationDisposition::CREATE_ALWAYS,
        0x80,
    );
    opens(ctx, overwrite);
});

// A mapping goes with its file: renamed, it holds the new name and frees the old.
own_process!(a_mapped_file_renamed, "winapi-refuse-renamed", |ctx| {
    file("old");
    let m = mapping(ctx, "old", PAGE_READONLY | SEC_IMAGE);
    // tools/wineprobe/file_mapped.wine.txt
    assert_eq!(rename(ctx, "old", "new", 0), Ok(()));
    assert_eq!(delete(ctx, "new"), Err(ACCESS_DENIED));
    file("old");
    assert_eq!(delete(ctx, "old"), Ok(()));
    // tools/wineprobe/file_mapped.wine.txt
    std::fs::write("other", b"other").unwrap();
    assert_eq!(
        rename(ctx, "other", "new", REPLACE_EXISTING),
        Err(ACCESS_DENIED)
    );
    assert!(CloseHandle(ctx, m));
    assert_eq!(rename(ctx, "other", "new", REPLACE_EXISTING), Ok(()));
});

// A handle goes with its file too: after a rename it keeps the new name from others.
own_process!(
    an_open_file_renamed,
    "winapi-refuse-handle-renamed",
    |ctx| {
        file("old");
        let h = open(ctx, "old", GENERIC_READ, SHARE_READ | SHARE_DELETE);
        assert!(!h.is_invalid());
        assert_eq!(rename(ctx, "old", "new", 0), Ok(()));
        let write = open(ctx, "new", GENERIC_WRITE, SHARE_ALL);
        assert_eq!(refused(ctx, write), SHARING_VIOLATION);
        file("old");
        let write = open(ctx, "old", GENERIC_WRITE, SHARE_ALL);
        opens(ctx, write);
        assert!(CloseHandle(ctx, h));
    }
);
