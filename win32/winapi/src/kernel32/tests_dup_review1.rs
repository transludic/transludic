//! What outlives CloseHandle of the first handle while a duplicate is open (issue 3590), and a
//! failed ReadFileEx's OVERLAPPED (issue 3560). The rows named are those of
//! testdata/dup_review.wine.txt (32-bit; dup_review.w64.wine.txt has the same), a run of probe
//! code against Wine.

use super::*;
use crate::test_util::{context_of, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;

const ME: u32 = 0xffff_ffff; // GetCurrentProcess()
const OUT: u32 = 0x2100;
const PATH: u32 = 0x2200;
const DATA: u32 = 0x2300;
const COUNT: u32 = 0x2400;
const OV: u32 = 0x2500;
const RECORDS: u32 = 0x3000;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const DUPLICATE_SAME_ACCESS: u32 = 2;
const PAGE_READWRITE: u32 = 4;
const FILE_MAP_READ: u32 = 4;
const CHANGE_FILE_NAME: u32 = 1; // FILE_NOTIFY_CHANGE_FILE_NAME
const WAIT_TIMEOUT_RESULT: u32 = 258;

/// A context with room for views, in an empty current directory.
fn start(name: &str) -> (Context, std::path::PathBuf) {
    let ctx = context_of(0x40_0000);
    let dir = super::test_tmpdir::fresh_dir(name);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x40_0000);
        assert!(m.reserve_at("low".into(), 0, 0x1_0000));
    }
    (ctx, dir)
}

fn put(ctx: &mut Context, addr: u32, s: &str) {
    for (at, b) in (addr..).zip(s.bytes().chain([0])) {
        ctx.memory.write::<u8>(at, b);
    }
}

fn open(
    ctx: &mut Context,
    name: &str,
    access: u32,
    disposition: CreationDisposition,
    flags: u32,
) -> HANDLE {
    put(ctx, PATH, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(PATH),
        access,
        SHARE_ALL,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    );
    assert!(!h.is_invalid(), "setup: open {name}: {}", last_error());
    h
}

/// The new file `name`, holding "abcdef".
fn abcdef(ctx: &mut Context, name: &str, flags: u32) -> HANDLE {
    let access = GENERIC_READ | GENERIC_WRITE;
    let f = open(ctx, name, access, CreationDisposition::CREATE_ALWAYS, flags);
    put(ctx, DATA, "abcdef");
    let wrote = WriteFile(
        ctx,
        f.to_raw(),
        Ptr::new(DATA),
        6,
        Ptr::new(COUNT),
        Ptr::new(0),
    );
    assert_eq!(wrote, 1, "setup: write {name}: {}", last_error());
    f
}

fn dup(ctx: &mut Context, h: HANDLE) -> HANDLE {
    ctx.memory.write::<u32>(OUT, 0);
    let made = DuplicateHandle(
        ctx,
        ME,
        h.to_raw(),
        ME,
        OUT,
        0,
        false,
        DUPLICATE_SAME_ACCESS,
    );
    assert!(made, "setup: duplicate: {}", last_error());
    HANDLE::from_raw(ctx.memory.read::<u32>(OUT))
}

/// The new directory "w", its name left at PATH.
fn new_dir(ctx: &mut Context) {
    put(ctx, PATH, "w");
    let made = CreateDirectoryA(ctx, Ptr::new(PATH), 0);
    assert!(made, "setup: directory: {}", last_error());
}

/// A row of the recording's `view`: the view is there and shows the file.
fn view(ctx: &mut Context, row: &str, mapping: HANDLE) {
    set_last_error(0);
    let v = MapViewOfFile(ctx, mapping, FILE_MAP_READ, 0, 0, 0);
    assert_ne!(v, 0, "{row}: no view, error {}", last_error());
    assert_eq!(&ctx.memory.read::<[u8; 6]>(v), b"abcdef", "{row}");
    assert!(UnmapViewOfFile(ctx, v), "{row}: unmapped");
}

/// Rows "mapping of a file, its handle closed, a duplicate open" and "then the duplicate
/// closed too".
#[test]
fn a_mapping_works_with_its_files_first_handle_closed() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_mapping_works_with_its_files_first_handle_closed"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-map");
            let ctx = &mut ctx;
            let f = abcdef(ctx, "f.bin", 0);
            let m = CreateFileMappingA(ctx, f, 0, PAGE_READWRITE, 0, 0, 0);
            assert!(!m.is_null(), "setup: mapping: {}", last_error());
            let d = dup(ctx, f);
            view(ctx, "both handles open", m);
            assert!(CloseHandle(ctx, f), "setup: close the first handle");
            view(
                ctx,
                "mapping of a file, its handle closed, a duplicate open",
                m,
            );
            assert!(CloseHandle(ctx, d), "setup: close the duplicate");
            view(ctx, "then the duplicate closed too", m);
            assert!(CloseHandle(ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Rows "notification: the duplicate after a change", "notification: FindNext of the
/// duplicate" and "notification: FindClose of the duplicate".
#[test]
fn a_change_notification_is_used_through_a_duplicate() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_change_notification_is_used_through_a_duplicate"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-notify");
            let ctx = &mut ctx;
            new_dir(ctx);
            let n = FindFirstChangeNotificationA(ctx, PATH, false, CHANGE_FILE_NAME);
            assert_ne!(n, u32::MAX, "setup: notification: {}", last_error());
            let d = dup(ctx, HANDLE::from_raw(n));
            assert_eq!(WaitForSingleObject(ctx, d, 0), WAIT_TIMEOUT_RESULT);
            let a = open(
                ctx,
                "w\\a",
                GENERIC_WRITE,
                CreationDisposition::CREATE_ALWAYS,
                0,
            );
            assert!(CloseHandle(ctx, a));
            assert_eq!(WaitForSingleObject(ctx, d, 0), 0, "after a change");
            set_last_error(0);
            let next = FindNextChangeNotification(ctx, d.to_raw());
            assert!(next, "FindNext of the duplicate: error {}", last_error());
            set_last_error(0);
            let closed = FindCloseChangeNotification(ctx, d.to_raw());
            assert!(closed, "FindClose of the duplicate: error {}", last_error());
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// ReadDirectoryChangesW for new files in `dir`, its OVERLAPPED at OV with `event`.
fn watch(ctx: &mut Context, dir: HANDLE, event: u32) -> bool {
    ctx.memory.write::<[u32; 5]>(OV, [0, 0, 0, 0, event]);
    set_last_error(0);
    ReadDirectoryChangesW(ctx, dir, RECORDS, 0x400, false, CHANGE_FILE_NAME, 0, OV, 0)
}

fn open_dir(ctx: &mut Context) -> HANDLE {
    new_dir(ctx);
    open(
        ctx,
        "w",
        GENERIC_READ,
        CreationDisposition::OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
    )
}

/// Rows "its event through a duplicate, before" and "its event through a duplicate, hEvent
/// closed, after a change": the pending request keeps the event itself, not its handle value.
#[test]
fn a_pending_requests_event_outlives_its_first_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_pending_requests_event_outlives_its_first_handle"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-pending");
            let ctx = &mut ctx;
            let w = open_dir(ctx);
            let e = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let d = dup(ctx, e);
            assert!(watch(ctx, w, e.to_raw()), "setup: {}", last_error());
            assert!(CloseHandle(ctx, e), "setup: close hEvent");
            assert_eq!(WaitForSingleObject(ctx, d, 0), WAIT_TIMEOUT_RESULT);
            let a = open(
                ctx,
                "w\\a",
                GENERIC_WRITE,
                CreationDisposition::CREATE_ALWAYS,
                0,
            );
            assert_eq!(ctx.memory.read::<u32>(OV), 0, "setup: request completed");
            let got = WaitForSingleObject(ctx, d, 0);
            assert_eq!(got, 0, "the event through its duplicate");
            for h in [a, d, w] {
                assert!(CloseHandle(ctx, h));
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Row "ReadDirectoryChangesW of a closed handle, a duplicate open".
#[test]
fn a_closed_directory_handle_takes_no_request() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_closed_directory_handle_takes_no_request"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-closed");
            let ctx = &mut ctx;
            let w = open_dir(ctx);
            let d = dup(ctx, w);
            assert!(CloseHandle(ctx, w), "setup: close the first handle");
            assert!(!watch(ctx, w, 0), "through the closed handle");
            assert_eq!(last_error(), 6, "ERROR_INVALID_HANDLE");
            let through = watch(ctx, d, 0);
            assert!(through, "through the duplicate: {}", last_error());
            assert!(CloseHandle(ctx, d));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Row "ReadFileEx at the end, synchronous handle": the call fails, and the OVERLAPPED says
/// why: Internal STATUS_END_OF_FILE, InternalHigh 0.
#[test]
fn a_failed_read_file_ex_writes_its_status() {
    in_own_process(
        concat!(module_path!(), "::a_failed_read_file_ex_writes_its_status"),
        || {
            let (mut ctx, dir) = start("winapi-duprev-eof");
            let ctx = &mut ctx;
            let f = abcdef(ctx, "f.bin", 0);
            ctx.memory.write::<[u32; 5]>(OV, [0x1234, 0x1234, 6, 0, 0]);
            set_last_error(0);
            assert!(!ReadFileEx(ctx, f, DATA, 4, OV, 0), "at the end");
            assert_eq!(last_error(), 38, "ERROR_HANDLE_EOF");
            let result = ctx.memory.read::<[u32; 2]>(OV);
            assert_eq!(result, [0xc000_0011, 0], "Internal, InternalHigh");
            assert!(CloseHandle(ctx, f));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Rows "duplicated mapping handle" and "opened mapping handle": a view made through either
/// keeps the file from being cut, once every mapping handle is closed, until it is unmapped.
#[test]
fn a_view_through_another_mapping_handle_holds_the_file() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_view_through_another_mapping_handle_holds_the_file"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-hold");
            let ctx = &mut ctx;
            const NAME: u32 = 0x2280;
            put(ctx, NAME, "dup_review_file_map");
            for row in ["duplicated mapping handle", "opened mapping handle"] {
                let f = abcdef(ctx, "f.bin", 0);
                let m = CreateFileMappingA(ctx, f, 0, PAGE_READWRITE, 0, 0, NAME);
                assert!(!m.is_null(), "setup: {row}: {}", last_error());
                let other = if row.starts_with("dup") {
                    dup(ctx, m)
                } else {
                    HANDLE::from_raw(OpenFileMappingA(ctx, FILE_MAP_READ, false, NAME))
                };
                let v = MapViewOfFile(ctx, other, FILE_MAP_READ, 0, 0, 0);
                assert_ne!(v, 0, "{row}: view: {}", last_error());
                assert!(CloseHandle(ctx, m), "setup: {row}");
                assert!(CloseHandle(ctx, other), "setup: {row}");
                let begin = Ok(MoveMethod::FILE_BEGIN);
                assert_eq!(SetFilePointer(ctx, f, 3, Ptr::new(0), begin), 3);
                set_last_error(0);
                assert!(!SetEndOfFile(ctx, f), "{row}: cut under the view");
                assert_eq!(last_error(), 1224, "{row}: ERROR_USER_MAPPED_FILE");
                assert!(UnmapViewOfFile(ctx, v), "{row}");
                let begin = Ok(MoveMethod::FILE_BEGIN);
                assert_eq!(SetFilePointer(ctx, f, 6, Ptr::new(0), begin), 6);
                assert!(SetEndOfFile(ctx, f), "{row}: unmapped");
                assert!(CloseHandle(ctx, f));
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// However many handles a program has made, a new object's isn't one that is still open
/// (Microsoft's "Handles and Objects" page: a handle names one object). The numbers between are
/// used up here as a program that makes and closes events for hours uses them.
#[test]
fn a_new_objects_handle_is_never_an_open_duplicates() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_new_objects_handle_is_never_an_open_duplicates"
        ),
        || {
            let (mut ctx, dir) = start("winapi-duprev-many");
            let ctx = &mut ctx;
            let e = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let d = dup(ctx, e);
            let before = d.to_raw().wrapping_sub(4);
            let reached = {
                let mut k = lock();
                (0..34_000_000u32).any(|_| k.objects.reserve().to_raw() >= before)
            };
            assert!(reached, "setup: the numbers up to the duplicate's are used");
            let new = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(!new.is_null(), "setup: {}", last_error());
            assert_ne!(new, d, "the new event's handle is the open duplicate's");
            assert!(SetEvent(ctx, new));
            assert_eq!(WaitForSingleObject(ctx, new, 0), 0, "the new event");
            assert_eq!(WaitForSingleObject(ctx, d, 0), WAIT_TIMEOUT_RESULT);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
