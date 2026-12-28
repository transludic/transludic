//! DuplicateHandle gives every object a new handle value (issue 3590). The rows named are those
//! of testdata/overlapped_apc.wine.txt (32-bit; overlapped_apc.w64.wine.txt has the same), a
//! run of probe code against Wine.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr, Uptr};
use runtime::Context;

const ME: u32 = 0xffff_ffff; // GetCurrentProcess()
const OUT: u32 = 0x2100;
const PATH: u32 = 0x2200;
const DATA: u32 = 0x2300;
const COUNT: u32 = 0x2400;
const OV: u32 = 0x2500;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const DUPLICATE_CLOSE_SOURCE: u32 = 1;
const DUPLICATE_SAME_ACCESS: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_LOCK_VIOLATION: u32 = 33;
const ERROR_BROKEN_PIPE: u32 = 109;

fn start(name: &str) -> (Context, std::path::PathBuf) {
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    let dir = std::env::temp_dir().join(format!("winapi-dup-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    ctx.memory.write::<[u8; 6]>(PATH, *b"f.bin\0");
    (ctx, dir.join("f.bin"))
}

fn dup_with(ctx: &mut Context, h: HANDLE, access: u32, inherit: bool, options: u32) -> HANDLE {
    ctx.memory.write::<u32>(OUT, 0);
    assert!(DuplicateHandle(
        ctx,
        ME,
        h.to_raw(),
        ME,
        OUT,
        access,
        inherit,
        options
    ));
    HANDLE::from_raw(ctx.memory.read::<u32>(OUT))
}

fn dup(ctx: &mut Context, h: HANDLE) -> HANDLE {
    dup_with(ctx, h, 0, false, DUPLICATE_SAME_ACCESS)
}

fn open(ctx: &mut Context, disposition: CreationDisposition, flags: u32) -> HANDLE {
    let h = CreateFileA(
        ctx,
        Ptr::new(PATH),
        GENERIC_READ | GENERIC_WRITE,
        SHARE_ALL,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    );
    assert!(!h.is_invalid());
    h
}

fn write(ctx: &mut Context, h: HANDLE, data: [u8; 6]) -> u32 {
    ctx.memory.write::<[u8; 6]>(DATA, data);
    WriteFile(
        ctx,
        h.to_raw(),
        Ptr::new(DATA),
        6,
        Ptr::new(COUNT),
        Ptr::new(0),
    )
}

fn valid(ctx: &mut Context, h: HANDLE) -> bool {
    GetHandleInformation(ctx, h.to_raw(), OUT + 0x10)
}

/// The recording's dup_row: three values, each closed on its own.
fn row(ctx: &mut Context, what: &str, h: HANDLE) {
    let a = dup(ctx, h);
    let b = dup(ctx, h);
    assert!(a != h && b != h && a != b, "{what}: {h:?} {a:?} {b:?}");
    assert!(CloseHandle(ctx, h), "{what}");
    assert!(!valid(ctx, h), "{what}: the closed one");
    assert!(valid(ctx, a) && valid(ctx, b), "{what}: the others");
    assert!(CloseHandle(ctx, a), "{what}");
    assert!(CloseHandle(ctx, b), "{what}");
    set_last_error(0xdead_beef);
    assert!(!CloseHandle(ctx, a), "{what}: a again");
    assert_eq!(last_error(), ERROR_INVALID_HANDLE, "{what}");
}

/// Rows "dup event", "dup mutex", "dup mapping", "dup pipe read end", "dup pipe write end",
/// "dup file" and "dup process".
#[test]
fn every_object_gets_a_handle_of_its_own() {
    in_own_process(
        concat!(module_path!(), "::every_object_gets_a_handle_of_its_own"),
        || {
            let (mut ctx, path) = start("rows");
            let ctx = &mut ctx;
            let e = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            row(ctx, "event", e);
            let m = CreateMutexA(ctx, Ptr::new(0), false, Ptr::new(0));
            row(ctx, "mutex", m);
            let map = CreateFileMappingA(ctx, HANDLE::invalid(), 0, 4, 0, 4096, 0);
            assert!(!map.is_null());
            row(ctx, "mapping", map);
            assert!(CreatePipe(ctx, OUT, OUT + 4, 0, 0));
            let r = HANDLE::from_raw(ctx.memory.read::<u32>(OUT));
            let w = HANDLE::from_raw(ctx.memory.read::<u32>(OUT + 4));
            row(ctx, "pipe read end", r);
            row(ctx, "pipe write end", w);
            let f = open(
                ctx,
                CreationDisposition::CREATE_ALWAYS,
                FILE_FLAG_DELETE_ON_CLOSE,
            );
            row(ctx, "file", f);
            assert!(!path.exists(), "deleted with its last handle");
            let p = dup(ctx, HANDLE::from_raw(ME));
            row(ctx, "process", p);
        },
    );
}

/// A context whose memory can hold a new thread's stack.
fn thread_context() -> Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    ctx
}

/// Row "dup thread". A thread created suspended stays so when its first handle is closed, and
/// is resumed through a duplicate.
#[test]
fn a_thread_gets_a_handle_of_its_own_too() {
    in_own_process(
        concat!(module_path!(), "::a_thread_gets_a_handle_of_its_own_too"),
        || {
            use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            let (t, _) = lock().create_thread(ctx, "row".into(), false, |_| {});
            row(ctx, "thread", t);

            let ran = std::sync::Arc::new(AtomicBool::new(false));
            let seen = ran.clone();
            let (t, _) = lock().create_thread(ctx, "suspended".into(), true, move |_| {
                seen.store(true, SeqCst)
            });
            let d = dup(ctx, t);
            assert!(CloseHandle(ctx, t));
            Sleep(ctx, 20);
            assert!(!ran.load(SeqCst), "it started while suspended");
            assert_eq!(ResumeThread(ctx, d), 1);
            assert_eq!(WaitForSingleObject(ctx, d, 0xffff_ffff), 0);
            assert!(ran.load(SeqCst));
            assert!(CloseHandle(ctx, d));
        },
    );
}

/// Rows "position through the duplicate: 6" and "read after the duplicate moved it: [cd]".
#[test]
fn duplicates_share_the_file_position() {
    in_own_process(
        concat!(module_path!(), "::duplicates_share_the_file_position"),
        || {
            let (mut ctx, _) = start("position");
            let ctx = &mut ctx;
            let f = open(ctx, CreationDisposition::CREATE_ALWAYS, 0);
            let h = dup(ctx, f);
            assert_ne!(write(ctx, f, *b"abcdef"), 0);
            let current = Ok(MoveMethod::FILE_CURRENT);
            assert_eq!(SetFilePointer(ctx, h, 0, Ptr::new(0), current), 6);
            SetFilePointer(ctx, h, 2, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
            assert!(ReadFile(
                ctx,
                f,
                Ptr::new(DATA),
                2,
                Ptr::new(COUNT),
                Ptr::new(0)
            ));
            assert_eq!(&ctx.memory.read::<[u8; 2]>(DATA), b"cd");
            assert!(CloseHandle(ctx, h));
            assert!(CloseHandle(ctx, f));
        },
    );
}

/// Rows "close source: 1, ... write through a read-only one 0 error 5, through the other 1" and
/// "flags: source 0, duplicate 1". The row's "source valid 1" is its printf evaluating
/// GetHandleInformation out of order; Microsoft's DuplicateHandle page: DUPLICATE_CLOSE_SOURCE
/// closes the source handle.
#[test]
fn close_source_access_and_flags_belong_to_the_value() {
    in_own_process(
        concat!(
            module_path!(),
            "::close_source_access_and_flags_belong_to_the_value"
        ),
        || {
            let (mut ctx, _) = start("access");
            let ctx = &mut ctx;
            let f = open(ctx, CreationDisposition::CREATE_ALWAYS, 0);
            let h = dup(ctx, f);
            let r = dup_with(ctx, f, GENERIC_READ, false, DUPLICATE_CLOSE_SOURCE);
            assert!(!valid(ctx, f), "the source was closed");
            set_last_error(0);
            assert_eq!(write(ctx, r, *b"xxxxxx"), 0);
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert_ne!(write(ctx, h, *b"xxxxxx"), 0);

            let w = dup_with(ctx, h, 0, true, DUPLICATE_SAME_ACCESS);
            assert!(valid(ctx, h));
            assert_eq!(ctx.memory.read::<u32>(OUT + 0x10), 0, "source");
            assert!(valid(ctx, w));
            assert_eq!(ctx.memory.read::<u32>(OUT + 0x10), 1, "duplicate");
            for h in [r, h, w] {
                assert!(CloseHandle(ctx, h));
            }
        },
    );
}

/// Microsoft's CloseHandle page: the object goes after its last handle is closed. A pipe end
/// breaks then, and the locks of LockFile go then.
#[test]
fn a_pipe_end_and_locks_go_with_the_last_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_pipe_end_and_locks_go_with_the_last_handle"
        ),
        || {
            let (mut ctx, _) = start("last");
            let ctx = &mut ctx;
            assert!(CreatePipe(ctx, OUT, OUT + 4, 0, 0));
            let r = HANDLE::from_raw(ctx.memory.read::<u32>(OUT));
            let w = HANDLE::from_raw(ctx.memory.read::<u32>(OUT + 4));
            let w2 = dup(ctx, w);
            assert!(CloseHandle(ctx, w));
            assert_ne!(write(ctx, w2, *b"abcdef"), 0, "the writer is still there");
            assert!(CloseHandle(ctx, w2));
            assert!(ReadFile(
                ctx,
                r,
                Ptr::new(DATA),
                6,
                Ptr::new(COUNT),
                Ptr::new(0)
            ));
            set_last_error(0);
            assert!(!ReadFile(
                ctx,
                r,
                Ptr::new(DATA),
                6,
                Ptr::new(COUNT),
                Ptr::new(0)
            ));
            assert_eq!(last_error(), ERROR_BROKEN_PIPE);
            assert!(CloseHandle(ctx, r));

            let f = open(ctx, CreationDisposition::CREATE_ALWAYS, 0);
            // (A second open of the file would not see the lock: winapi keeps them per open
            // file, LockFile's faked! mark.)
            assert!(LockFile(ctx, f.to_raw(), 0, 0, 4, 0));
            let d = dup(ctx, f);
            assert!(CloseHandle(ctx, f));
            set_last_error(0);
            assert!(!LockFile(ctx, d.to_raw(), 0, 0, 4, 0));
            assert_eq!(last_error(), ERROR_LOCK_VIOLATION);
            assert!(UnlockFile(ctx, d.to_raw(), 0, 0, 4, 0));
            assert!(LockFile(ctx, d.to_raw(), 0, 0, 4, 0));
            assert!(!super::file::no_file_locks());
            assert!(CloseHandle(ctx, d));
            assert!(super::file::no_file_locks(), "the last handle takes them");
        },
    );
}

/// A completion port association belongs to the file object (Microsoft's
/// CreateIoCompletionPort page: a duplicated handle's operations are queued too).
#[test]
fn a_port_association_stays_with_the_file() {
    in_own_process(
        concat!(module_path!(), "::a_port_association_stays_with_the_file"),
        || {
            let (mut ctx, path) = start("port");
            std::fs::write(&path, b"0123456789").unwrap();
            let ctx = &mut ctx;
            let f = open(
                ctx,
                CreationDisposition::OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
            );
            let port = CreateIoCompletionPort(ctx, f, HANDLE::null(), Uptr(42), 0);
            assert!(!port.is_null());
            let d = dup(ctx, f);
            assert!(CloseHandle(ctx, f));
            ctx.memory.write::<[u8; 20]>(OV, [0; 20]);
            ReadFile(ctx, d, Ptr::new(DATA), 3, Ptr::new(0), Ptr::new(OV));
            assert!(GetQueuedCompletionStatus(
                ctx,
                port,
                Ptr::new(COUNT),
                Ptr::new(COUNT + 8),
                Ptr::new(COUNT + 16),
                1000
            ));
            assert_eq!(ctx.memory.read::<u32>(COUNT), 3);
            assert_eq!(ctx.memory.read::<u32>(COUNT + 8), 42);
            assert_eq!(ctx.memory.read::<u32>(COUNT + 16), OV);
            assert!(CloseHandle(ctx, d));
            assert!(CloseHandle(ctx, port));
        },
    );
}

/// A wait holds its objects from its start, so a handle closed during it still counts (msvcrt's
/// _endthread closes the handle _beginthread's caller waits on; issue 0670). Here the handle is
/// closed between the registration and the wait, as MsgWaitForMultipleObjects' pump could.
#[test]
fn a_wait_outlives_the_handle_it_was_given() {
    in_own_process(
        concat!(module_path!(), "::a_wait_outlives_the_handle_it_was_given"),
        || {
            let (mut ctx, _) = start("wait");
            let ctx = &mut ctx;
            let e = CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            let d = dup(ctx, e);
            let keys = keys_for_wait(&[d]).unwrap();
            let registered = wait_registration(ctx.thread_id, &keys, 1000).unwrap();
            assert!(CloseHandle(ctx, e));
            assert!(CloseHandle(ctx, d));
            assert_eq!(
                wait_handles_registered(ctx, &keys, 0, &registered, &|| false),
                0
            );
            drop(registered);
            assert!(lock().objects.object(keys[0]).is_none(), "then it goes");
        },
    );
}

/// Microsoft's DuplicateHandle page: a file handle made with GENERIC_READ can't be duplicated to
/// have both GENERIC_READ and GENERIC_WRITE. Less than the source has is granted.
#[test]
fn a_file_duplicate_gets_no_access_its_source_has_not() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_file_duplicate_gets_no_access_its_source_has_not"
        ),
        || {
            let (mut ctx, _) = start("more");
            let ctx = &mut ctx;
            let f = open(ctx, CreationDisposition::CREATE_ALWAYS, 0);
            let r = dup_with(ctx, f, GENERIC_READ, false, 0);
            for (access, ok) in [
                (GENERIC_READ | GENERIC_WRITE, false),
                (GENERIC_WRITE, false),
                (GENERIC_READ, true),
            ] {
                ctx.memory.write::<u32>(OUT, 0);
                set_last_error(0);
                let r = r.to_raw();
                let made = DuplicateHandle(ctx, ME, r, ME, OUT, access, false, 0);
                assert_eq!(made, ok, "{access:#x}");
                assert_eq!(last_error(), if ok { 0 } else { ERROR_ACCESS_DENIED });
                assert_eq!(ctx.memory.read::<u32>(OUT) != 0, ok, "{access:#x}");
            }
        },
    );
}
