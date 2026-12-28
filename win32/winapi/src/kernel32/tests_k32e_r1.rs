//! ReadDirectoryChangesW requests that stay pending: GetOverlappedResult waiting for them,
//! CancelIo/CancelIoEx, CloseHandle with requests outstanding, completion packets for statuses
//! other than STATUS_SUCCESS, and the file operations that must complete a request before they
//! return. Expected values are Wine's checks (kernel32/tests change.c, pipe.c; ntdll/tests
//! change.c) and Windows' NTSTATUS to Win32 mapping (Wine's dlls/ntdll/error.h table).
// provenance: wine-data dlls/kernel32/tests/change.c, dlls/kernel32/tests/pipe.c,
// dlls/ntdll/tests/change.c (LGPL-2.1-or-later; test expectations)

use std::sync::Mutex;

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const OV: u32 = 0x9000;
const OV2: u32 = 0x9040;
const BUF: u32 = 0xa000;
const BUF_LEN: u32 = 0x1000;
const NAMES: u32 = 0x9100;
const COUNT: u32 = 0x9800;
const STATUS_PENDING: u32 = 0x103;
const STATUS_NOTIFY_CLEANUP: u32 = 0x10b;
const STATUS_NOTIFY_ENUM_DIR: u32 = 0x10c;
const STATUS_CANCELLED: u32 = 0xc000_0120;
const ERROR_OPERATION_ABORTED: u32 = 995;
const ERROR_NOTIFY_CLEANUP: u32 = 745;
const ERROR_NOTIFY_ENUM_DIR: u32 = 1022;
const FILE_NAME: u32 = 0x1;
const DIR_NAME: u32 = 0x2;
const LAST_WRITE: u32 = 0x10;

fn name(ctx: &mut runtime::Context, slot: u32, s: &str) -> u32 {
    let at = NAMES + slot * 0x80;
    for (i, c) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
    at
}

fn open_dir(ctx: &mut runtime::Context, path: u32) -> HANDLE {
    let h = CreateFileW(
        ctx,
        Ptr::new(path),
        0x8000_0000 | 0x10_0000 | 1, // GENERIC_READ | SYNCHRONIZE | FILE_LIST_DIRECTORY
        1 | 2 | 4,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        0x0200_0000 | 0x4000_0000, // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED
        0,
    );
    assert!(!h.is_invalid(), "failed to open directory");
    h
}

/// An OVERLAPPED at `ov` with hEvent `event`, zeroed otherwise.
fn overlapped(ctx: &mut runtime::Context, ov: u32, event: u32) {
    for i in 0..4 {
        ctx.memory.write::<u32>(ov + 4 * i, 0);
    }
    ctx.memory.write::<u32>(ov + 16, event);
}

fn rdc(ctx: &mut runtime::Context, h: HANDLE, len: u32, filter: u32, ov: u32) -> bool {
    ReadDirectoryChangesW(ctx, h, BUF, len, false, filter, 0, ov, 0)
}

/// A directory "w" in a fresh current directory, and an overlapped handle to it.
fn setup(ctx: &mut runtime::Context, tag: &str) -> (std::path::PathBuf, HANDLE) {
    let dir = super::test_tmpdir::fresh_dir(tag);
    let w = name(ctx, 0, "w");
    assert!(CreateDirectoryW(ctx, Ptr::new(w), 0));
    (dir, open_dir(ctx, w))
}

/// GetOverlappedResult(bWait) on a pending request waits for it (Wine: kernelbase
/// GetOverlappedResultEx waits on hEvent, or on the file when hEvent is NULL): a directory
/// another thread makes 200 ms later completes it, TRUE with the record's 0x12 bytes (change.c
/// 525-535: a 3-letter name is 0x12 bytes).
fn gor_waits(event: bool, tag: &str) {
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    let (_dir, hdir) = setup(&mut ctx, tag);
    let ev = if event {
        CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0)).to_raw()
    } else {
        0
    };
    overlapped(&mut ctx, OV, ev);
    assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
    let sub = name(&mut ctx, 1, "w\\sub");
    let (changer, _) = lock().create_thread(&mut ctx, "changer".into(), false, move |ctx| {
        Sleep(ctx, 200);
        assert!(CreateDirectoryW(ctx, Ptr::new(sub), 0));
    });
    ctx.memory.write::<u32>(COUNT, 0xdead_beef);
    assert!(GetOverlappedResult(
        &mut ctx,
        hdir.to_raw(),
        OV,
        COUNT,
        true
    ));
    assert_eq!(ctx.memory.read::<u32>(OV), 0);
    assert_eq!(ctx.memory.read::<u32>(COUNT), 0x12);
    assert_eq!(WaitForSingleObject(&mut ctx, changer, 5000), 0);
    assert!(CloseHandle(&mut ctx, hdir));
}

#[test]
fn get_overlapped_result_waits_on_event() {
    in_own_process(
        concat!(module_path!(), "::get_overlapped_result_waits_on_event"),
        || gor_waits(true, "winapi-k32r1-gorev"),
    );
}

#[test]
fn get_overlapped_result_waits_without_event() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_overlapped_result_waits_without_event"
        ),
        || gor_waits(false, "winapi-k32r1-gornull"),
    );
}

/// As above, the other thread held between taking the request off the directory and writing its
/// result: the wait isn't over before the result is there.
#[test]
fn get_overlapped_result_waits_for_a_result_being_written() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_overlapped_result_waits_for_a_result_being_written"
        ),
        || {
            *super::dirchanges::BEFORE_FINISH.lock().unwrap() = Some(|| {
                crate::gil::blocking(|| {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                })
            });
            gor_waits(false, "winapi-k32r1-gorlate");
        },
    );
}

/// A buffer too small for the changes: Internal STATUS_NOTIFY_ENUM_DIR, InternalHigh 0 (change.c
/// 545-574); GetOverlappedResult is FALSE with RtlNtStatusToDosError's ERROR_NOTIFY_ENUM_DIR
/// (kernelbase GetOverlappedResultEx; ntdll/error.h 0x10c). A completion port associated with
/// the handle gets the packet, which GetQueuedCompletionStatus returns as TRUE: the status is not
/// an error (kernelbase/sync.c, iosb.Status >= 0).
#[test]
fn enum_dir_maps_and_posts() {
    in_own_process(concat!(module_path!(), "::enum_dir_maps_and_posts"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-enum");
        let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
        overlapped(&mut ctx, OV, ev.to_raw());
        assert!(rdc(&mut ctx, hdir, 0x10, DIR_NAME, OV));
        let sub = name(&mut ctx, 1, "w\\a_long_name");
        assert!(CreateDirectoryW(&mut ctx, Ptr::new(sub), 0));
        assert_eq!(ctx.memory.read::<u32>(OV), STATUS_NOTIFY_ENUM_DIR);
        assert_eq!(ctx.memory.read::<u32>(OV + 4), 0);
        set_last_error(0);
        assert!(!GetOverlappedResult(
            &mut ctx,
            hdir.to_raw(),
            OV,
            COUNT,
            false
        ));
        assert_eq!(GetLastError(&mut ctx), ERROR_NOTIFY_ENUM_DIR);

        // The same through a completion port.
        let port = CreateIoCompletionPort(&mut ctx, hdir, HANDLE::null(), crate::Uptr(7), 0);
        assert!(!port.is_null());
        overlapped(&mut ctx, OV, ev.to_raw());
        assert!(rdc(&mut ctx, hdir, 0x10, DIR_NAME, OV));
        let sub2 = name(&mut ctx, 2, "w\\b_long_name");
        assert!(CreateDirectoryW(&mut ctx, Ptr::new(sub2), 0));
        assert_eq!(ctx.memory.read::<u32>(OV), STATUS_NOTIFY_ENUM_DIR);
        for a in [0x9a00u32, 0x9a04, 0x9a08] {
            ctx.memory.write::<u32>(a, 0xdead_beef);
        }
        let got = GetQueuedCompletionStatus(
            &mut ctx,
            port,
            Ptr::new(0x9a00),
            Ptr::new(0x9a04),
            Ptr::new(0x9a08),
            0,
        );
        assert!(got, "a packet, TRUE");
        assert_eq!(ctx.memory.read::<u32>(0x9a00), 0);
        assert_eq!(ctx.memory.read::<u32>(0x9a04), 7);
        assert_eq!(ctx.memory.read::<u32>(0x9a08), OV);

        // A queued change read without an OVERLAPPED: TRUE, last error 0 (kernelbase
        // ReadDirectoryChangesW's CreateEventW sets it, set_ntstatus leaves it).
        assert!(RemoveDirectoryW(&mut ctx, Ptr::new(sub)));
        set_last_error(0xdead_beef);
        assert!(ReadDirectoryChangesW(
            &mut ctx, hdir, BUF, BUF_LEN, false, DIR_NAME, COUNT, 0, 0
        ));
        assert_eq!(GetLastError(&mut ctx), 0);
        assert!(CloseHandle(&mut ctx, hdir));
    });
}

/// CancelIo completes this thread's requests on the handle: Internal STATUS_CANCELLED,
/// InternalHigh 0 (ntdll/tests/change.c 283-310), the event set (server/async.c
/// async_set_result), and GetOverlappedResult FALSE with ERROR_OPERATION_ABORTED (pipe.c
/// test_overlapped_failure, 2948). A completion port gets the packet, which
/// GetQueuedCompletionStatus returns as FALSE with that error and the OVERLAPPED.
#[test]
fn cancel_io_cancels_pending_requests() {
    in_own_process(
        concat!(module_path!(), "::cancel_io_cancels_pending_requests"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-cancel");
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let ev2 = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            overlapped(&mut ctx, OV, ev.to_raw());
            overlapped(&mut ctx, OV2, ev2.to_raw());
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV2));
            assert!(CancelIo(&mut ctx, hdir));
            for (ov, e) in [(OV, ev), (OV2, ev2)] {
                assert_eq!(ctx.memory.read::<u32>(ov), STATUS_CANCELLED);
                assert_eq!(ctx.memory.read::<u32>(ov + 4), 0);
                assert_eq!(WaitForSingleObject(&mut ctx, e, 0), 0);
            }
            set_last_error(0);
            assert!(!GetOverlappedResult(
                &mut ctx,
                hdir.to_raw(),
                OV,
                COUNT,
                true
            ));
            assert_eq!(GetLastError(&mut ctx), ERROR_OPERATION_ABORTED);

            // The same through a completion port.
            let port = CreateIoCompletionPort(&mut ctx, hdir, HANDLE::null(), crate::Uptr(9), 0);
            assert!(!port.is_null());
            overlapped(&mut ctx, OV, ev.to_raw());
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            assert!(CancelIo(&mut ctx, hdir));
            ctx.memory.write::<u32>(0x9a08, 0);
            set_last_error(0);
            let got = GetQueuedCompletionStatus(
                &mut ctx,
                port,
                Ptr::new(0x9a00),
                Ptr::new(0x9a04),
                Ptr::new(0x9a08),
                0,
            );
            assert!(!got);
            assert_eq!(GetLastError(&mut ctx), ERROR_OPERATION_ABORTED);
            assert_eq!(ctx.memory.read::<u32>(0x9a08), OV);
            // Nothing pending: CancelIo still succeeds (server/async.c cancel_async).
            assert!(CancelIo(&mut ctx, hdir));
            assert!(CloseHandle(&mut ctx, hdir));
        },
    );
}

/// CancelIoEx cancels the request with the given OVERLAPPED only; a second cancel of it is
/// FALSE with ERROR_NOT_FOUND (pipe.c 3091-3098).
#[test]
fn cancel_io_ex_cancels_one_request() {
    in_own_process(
        concat!(module_path!(), "::cancel_io_ex_cancels_one_request"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-cancelex");
            overlapped(&mut ctx, OV, 0);
            overlapped(&mut ctx, OV2, 0);
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV2));
            assert!(CancelIoEx(&mut ctx, hdir, OV2));
            assert_eq!(ctx.memory.read::<u32>(OV2), STATUS_CANCELLED);
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_PENDING);
            set_last_error(0xdead_beef);
            assert!(!CancelIoEx(&mut ctx, hdir, OV2));
            assert_eq!(GetLastError(&mut ctx), 1168); // ERROR_NOT_FOUND
            assert!(CloseHandle(&mut ctx, hdir));
        },
    );
}

/// The waiting thread's ReadDirectoryChangesW result: (returned, last error).
static SYNC_READER: Mutex<Option<(bool, u32)>> = Mutex::new(None);

/// Closing the directory handle completes its outstanding requests with STATUS_NOTIFY_CLEANUP:
/// an overlapped one's Internal and event, and a call without an OVERLAPPED blocked on another
/// thread wakes, FALSE with ERROR_NOTIFY_CLEANUP (Windows; ntdll/error.h 0x10b, kernelbase
/// ReadDirectoryChangesW set_ntstatus).
#[test]
fn close_completes_outstanding_requests() {
    in_own_process(
        concat!(module_path!(), "::close_completes_outstanding_requests"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-close");
            let ev = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            overlapped(&mut ctx, OV, ev.to_raw());
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            let (reader, _) = lock().create_thread(&mut ctx, "reader".into(), false, move |ctx| {
                let ok = ReadDirectoryChangesW(
                    ctx, hdir, 0xb000, BUF_LEN, false, DIR_NAME, 0x9c00, 0, 0,
                );
                *SYNC_READER.lock().unwrap() = Some((ok, GetLastError(ctx)));
            });
            Sleep(&mut ctx, 200);
            assert_eq!(*SYNC_READER.lock().unwrap(), None, "the reader is waiting");
            assert!(CloseHandle(&mut ctx, hdir));
            assert_eq!(WaitForSingleObject(&mut ctx, reader, 5000), 0);
            assert_eq!(
                *SYNC_READER.lock().unwrap(),
                Some((false, ERROR_NOTIFY_CLEANUP))
            );
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_NOTIFY_CLEANUP);
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 0);
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), 0);
        },
    );
}

/// A request pending on directory "w" (FILE_NAME | LAST_WRITE) when `op` runs is complete when
/// it returns (Windows: the change notification completes the request as the change happens;
/// change.c 525-528 sees a change done by the call that made it at once).
fn completes_request(
    test: &str,
    tag: &str,
    setup_op: fn(&mut runtime::Context),
    op: fn(&mut runtime::Context),
) {
    in_own_process(test, || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let (_dir, hdir) = setup(&mut ctx, tag);
        setup_op(&mut ctx);
        overlapped(&mut ctx, OV, 0);
        assert!(rdc(&mut ctx, hdir, BUF_LEN, FILE_NAME | LAST_WRITE, OV));
        op(&mut ctx);
        assert_eq!(
            ctx.memory.read::<u32>(OV),
            0,
            "complete when the call returns"
        );
        assert!(CloseHandle(&mut ctx, hdir));
    });
}

/// WritePrivateProfileStringW rewriting an existing ini.
#[test]
fn write_profile_completes_request() {
    fn write(ctx: &mut runtime::Context, v: &str) {
        let ini = name(ctx, 1, "w\\a.ini");
        let (sec, key, val) = (name(ctx, 2, "s"), name(ctx, 3, "k"), name(ctx, 4, v));
        assert!(WritePrivateProfileStringW(ctx, sec, key, val, ini));
    }
    completes_request(
        concat!(module_path!(), "::write_profile_completes_request"),
        "winapi-k32r1-ini",
        |ctx| write(ctx, "v"),
        |ctx| write(ctx, "v2"),
    );
}

/// ReplaceFileW of one file by another.
#[test]
fn replace_file_completes_request() {
    completes_request(
        concat!(module_path!(), "::replace_file_completes_request"),
        "winapi-k32r1-replace",
        |ctx| {
            for (slot, n) in [(5, "w\\r1"), (6, "w\\r2")] {
                let p = name(ctx, slot, n);
                let h = CreateFileW(
                    ctx,
                    Ptr::new(p),
                    0xc000_0000,
                    0,
                    Ptr::new(0),
                    Ok(CreationDisposition::CREATE_ALWAYS),
                    0,
                    0,
                );
                assert!(!h.is_invalid());
                assert!(CloseHandle(ctx, h));
            }
        },
        |ctx| {
            let (r1, r2) = (NAMES + 5 * 0x80, NAMES + 6 * 0x80);
            assert!(ReplaceFileW(
                ctx,
                Ptr::new(r1),
                Ptr::new(r2),
                Ptr::new(0),
                0,
                0,
                0
            ));
        },
    );
}

/// GetTempFileNameW with uUnique 0 makes the file.
#[test]
fn temp_file_name_completes_request() {
    completes_request(
        concat!(module_path!(), "::temp_file_name_completes_request"),
        "winapi-k32r1-temp",
        |_| {},
        |ctx| {
            let (w, pre) = (name(ctx, 0, "w"), name(ctx, 7, "tmp"));
            assert_ne!(
                GetTempFileNameW(ctx, Ptr::new(w), Ptr::new(pre), 0, Ptr::new(0x9e00)),
                0
            );
        },
    );
}

/// Closing a directory handle associated with a completion port posts its outstanding request's
/// STATUS_NOTIFY_CLEANUP completion: GetQueuedCompletionStatus is TRUE (the status is not an
/// error: kernelbase/sync.c 1266, iosb.Status >= 0) with 0 bytes, the key and the OVERLAPPED.
/// The handle's port association has to outlive that completion (CloseHandle's order).
#[test]
fn close_posts_cleanup_packet() {
    in_own_process(
        concat!(module_path!(), "::close_posts_cleanup_packet"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-closeport");
            let port = CreateIoCompletionPort(&mut ctx, hdir, HANDLE::null(), crate::Uptr(5), 0);
            assert!(!port.is_null());
            overlapped(&mut ctx, OV, 0);
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_PENDING);
            assert!(CloseHandle(&mut ctx, hdir));
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_NOTIFY_CLEANUP);
            for a in [0x9a00u32, 0x9a04, 0x9a08] {
                ctx.memory.write::<u32>(a, 0xdead_beef);
            }
            set_last_error(0);
            let got = GetQueuedCompletionStatus(
                &mut ctx,
                port,
                Ptr::new(0x9a00),
                Ptr::new(0x9a04),
                Ptr::new(0x9a08),
                0,
            );
            let error = GetLastError(&mut ctx);
            assert!(got, "a packet, TRUE (last error {error})");
            assert_eq!(ctx.memory.read::<u32>(0x9a00), 0);
            assert_eq!(ctx.memory.read::<u32>(0x9a04), 5);
            assert_eq!(ctx.memory.read::<u32>(0x9a08), OV);
        },
    );
}

/// The flag that lets `record` and `deliver` skip the watch list stays set while any watch is
/// left and is cleared when the last one goes with its handle.
#[test]
fn last_close_clears_watch_flag() {
    in_own_process(
        concat!(module_path!(), "::last_close_clears_watch_flag"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (_dir, hdir) = setup(&mut ctx, "winapi-k32r1-anyflag");
            let v = name(&mut ctx, 1, "v");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(v), 0));
            let hv = open_dir(&mut ctx, v);
            assert!(!super::dirchanges::any_watch());
            overlapped(&mut ctx, OV, 0);
            overlapped(&mut ctx, OV2, 0);
            assert!(rdc(&mut ctx, hdir, BUF_LEN, DIR_NAME, OV));
            assert!(rdc(&mut ctx, hv, BUF_LEN, DIR_NAME, OV2));
            assert!(super::dirchanges::any_watch());
            assert!(CloseHandle(&mut ctx, hdir));
            assert!(super::dirchanges::any_watch(), "v's watch is left");
            assert!(CloseHandle(&mut ctx, hv));
            assert!(!super::dirchanges::any_watch());
        },
    );
}
