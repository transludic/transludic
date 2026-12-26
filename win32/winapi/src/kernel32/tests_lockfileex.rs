//! LockFileEx and UnlockFileEx (tests_lockfileex_x64.rs: through the Win64 wrappers). The
//! overlap rules are Microsoft's "LockFileEx function (fileapi.h)" and "UnlockFileEx function
//! (fileapi.h)" and Wine's dlls/kernel32/tests/file.c test_LockFile; the rows marked
//! `probe/lockfileex.c` are what only a run can tell. Locks here are per handle, so a second
//! handle's rows aren't ported.

use super::tests_overlapped::{event, open, signaled};
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const OV: u32 = 0x2000;
const FAIL_NOW: u32 = 1;
const EXCLUSIVE: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_LOCK_VIOLATION: u32 = 33;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_LOCKED: u32 = 158;

/// The OVERLAPPED at OV for a range at `offset`, Internal and InternalHigh filled.
fn at(ctx: &mut Context, offset: u64, event: u32) {
    ctx.memory.write::<u32>(OV, 0xaaaa_aaaa);
    ctx.memory.write::<u32>(OV + 4, 0xaaaa_aaaa);
    ctx.memory.write::<u32>(OV + 8, offset as u32);
    ctx.memory.write::<u32>(OV + 12, (offset >> 32) as u32);
    ctx.memory.write::<u32>(OV + 16, event);
}

/// LockFileEx of `count` bytes at `offset`: 0, or the last error.
fn lock_at(ctx: &mut Context, h: crate::HANDLE, flags: u32, offset: u64, count: u64) -> u32 {
    at(ctx, offset, 0);
    let (low, high) = (count as u32, (count >> 32) as u32);
    match LockFileEx(ctx, h.to_raw(), flags, 0, low, high, OV) {
        true => 0,
        false => GetLastError(ctx),
    }
}

fn unlock_at(ctx: &mut Context, h: crate::HANDLE, offset: u64, count: u64) -> u32 {
    at(ctx, offset, 0);
    let (low, high) = (count as u32, (count >> 32) as u32);
    match UnlockFileEx(ctx, h.to_raw(), 0, low, high, OV) {
        true => 0,
        false => GetLastError(ctx),
    }
}

/// A test in a process of its own, with a file open.
fn with_file(test: &str, name: &str, f: impl FnOnce(&mut Context, crate::HANDLE)) {
    in_own_process(test, || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open(name, b"0123456789");
        f(&mut ctx, h);
        CloseHandle(&mut ctx, h);
        std::fs::remove_file(path).unwrap();
    });
}

/// "Shared locks can overlap a locked region provided locks held on that region are shared
/// locks"; "Exclusive locks cannot overlap an existing locked region of a file".
#[test]
fn shared_and_exclusive() {
    with_file(
        concat!(module_path!(), "::shared_and_exclusive"),
        "shared",
        |ctx, h| {
            // Wine: test_LockFile (past the end of the file: "not an error").
            assert_eq!(lock_at(ctx, h, 0, 100, 100), 0);
            assert_eq!(lock_at(ctx, h, 0, 100, 100), 0);
            assert_eq!(lock_at(ctx, h, 0, 150, 100), 0);
            assert_eq!(
                lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 150, 50),
                ERROR_LOCK_VIOLATION // probe/lockfileex.c "exclusive again, fail immediately"
            );
            // LockFile's locks are exclusive, and in the same table.
            assert!(!LockFile(ctx, h.to_raw(), 150, 0, 50, 0));
            assert_eq!(GetLastError(ctx), ERROR_LOCK_VIOLATION);
            // Next to them, not over them.
            assert_eq!(lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 250, 50), 0);
            assert!(LockFile(ctx, h.to_raw(), 400, 0, 10, 0));
            assert_eq!(
                lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 405, 10),
                ERROR_LOCK_VIOLATION
            );
        },
    );
}

/// "A shared lock can overlap an exclusive lock if both locks were created using the same file
/// handle"; then "two unlock operations are necessary to unlock the region".
#[test]
fn shared_over_own_exclusive() {
    with_file(
        concat!(module_path!(), "::shared_over_own_exclusive"),
        "own",
        |ctx, h| {
            assert_eq!(lock_at(ctx, h, EXCLUSIVE, 300, 100), 0);
            assert_eq!(lock_at(ctx, h, FAIL_NOW, 300, 100), 0);
            assert_eq!(unlock_at(ctx, h, 300, 100), 0);
            assert_eq!(
                lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 300, 100),
                ERROR_LOCK_VIOLATION
            );
            assert_eq!(unlock_at(ctx, h, 300, 100), 0);
            assert_eq!(unlock_at(ctx, h, 300, 100), ERROR_NOT_LOCKED);
            assert_eq!(lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 300, 100), 0);
        },
    );
}

/// "The region to unlock must correspond exactly to an existing locked region"; adjacent
/// regions aren't unlocked as one. The offset and the length have 64 bits.
#[test]
fn unlock_exactly() {
    with_file(
        concat!(module_path!(), "::unlock_exactly"),
        "exact",
        |ctx, h| {
            assert_eq!(lock_at(ctx, h, EXCLUSIVE, 10, 10), 0);
            assert_eq!(lock_at(ctx, h, EXCLUSIVE, 20, 10), 0);
            assert_eq!(unlock_at(ctx, h, 10, 20), ERROR_NOT_LOCKED);
            assert_eq!(unlock_at(ctx, h, 10, 10), 0);
            assert!(UnlockFile(ctx, h.to_raw(), 20, 0, 10, 0));

            let high = 1 << 32;
            assert_eq!(lock_at(ctx, h, EXCLUSIVE, high, 1), 0);
            assert_eq!(lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 0, 1), 0);
            assert_eq!(lock_at(ctx, h, EXCLUSIVE | FAIL_NOW, 1, high), 0);
            assert_eq!(unlock_at(ctx, h, 0, 1), 0);
            assert_eq!(unlock_at(ctx, h, high, 1), ERROR_NOT_LOCKED);
            assert_eq!(unlock_at(ctx, h, 1, high), 0);
            assert_eq!(unlock_at(ctx, h, high, 1), 0);
        },
    );
}

/// A lock that is granted completes its OVERLAPPED like any I/O: Internal and InternalHigh 0,
/// the event signaled. A refused one leaves it.
#[test]
fn overlapped_completion() {
    with_file(
        concat!(module_path!(), "::overlapped_completion"),
        "done",
        |ctx, h| {
            let ev = event(ctx);
            at(ctx, 0, ev);
            assert!(LockFileEx(ctx, h.to_raw(), EXCLUSIVE, 0, 10, 0, OV));
            // probe/lockfileex.c "exclusive"
            assert_eq!(ctx.memory.read::<u32>(OV), 0); // to be recorded: probe/lockfileex.c
            assert_eq!(ctx.memory.read::<u32>(OV + 4), 0); // to be recorded: probe/lockfileex.c
            assert!(signaled(ctx, ev)); // to be recorded: probe/lockfileex.c

            let ev = event(ctx);
            at(ctx, 0, ev);
            assert!(!LockFileEx(
                ctx,
                h.to_raw(),
                EXCLUSIVE | FAIL_NOW,
                0,
                10,
                0,
                OV
            ));
            assert_eq!(ctx.memory.read::<u32>(OV), 0xaaaa_aaaa); // to be recorded: probe/lockfileex.c
            assert!(!signaled(ctx, ev)); // to be recorded: probe/lockfileex.c

            at(ctx, 0, ev);
            assert!(UnlockFileEx(ctx, h.to_raw(), 0, 10, 0, OV));
            assert_eq!(ctx.memory.read::<u32>(OV), 0xaaaa_aaaa); // to be recorded: probe/lockfileex.c
            assert!(!signaled(ctx, ev)); // to be recorded: probe/lockfileex.c
        },
    );
}

#[test]
fn bad_arguments() {
    with_file(
        concat!(module_path!(), "::bad_arguments"),
        "bad",
        |ctx, h| {
            let raw = h.to_raw();
            at(ctx, 0, 0);
            // "Reserved parameter; must be set to zero."
            assert!(!LockFileEx(ctx, raw, FAIL_NOW, 1, 10, 0, OV));
            assert_eq!(GetLastError(ctx), ERROR_INVALID_PARAMETER); // to be recorded: probe/lockfileex.c
            assert!(!UnlockFileEx(ctx, raw, 1, 10, 0, OV));
            assert_eq!(GetLastError(ctx), ERROR_INVALID_PARAMETER); // to be recorded: probe/lockfileex.c
            assert!(!LockFileEx(ctx, raw, FAIL_NOW, 0, 10, 0, 0));
            assert_eq!(GetLastError(ctx), ERROR_INVALID_PARAMETER); // to be recorded: probe/lockfileex.c
            assert!(!UnlockFileEx(ctx, raw, 0, 10, 0, 0));
            assert_eq!(GetLastError(ctx), ERROR_INVALID_PARAMETER); // to be recorded: probe/lockfileex.c
            // A range that wraps, as for LockFile.
            assert_eq!(
                lock_at(ctx, h, FAIL_NOW, u64::MAX - 15, 0x100),
                ERROR_INVALID_PARAMETER // to be recorded: probe/lockfileex.c
            );
            let bad = crate::HANDLE::from_raw(0x1234);
            assert_eq!(lock_at(ctx, bad, FAIL_NOW, 0, 10), ERROR_INVALID_HANDLE);
            assert_eq!(unlock_at(ctx, bad, 0, 10), ERROR_INVALID_HANDLE);
            // "must have been created with either the GENERIC_READ or GENERIC_WRITE access
            // right".
            let dir = super::test_tmpdir::fresh_dir("winapi-lockex");
            ctx.memory.write::<[u8; 8]>(0x3000, *b"noacc\0\0\0");
            let none = CreateFileA(
                ctx,
                Ptr::new(0x3000),
                0,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert_eq!(
                lock_at(ctx, none, FAIL_NOW, 0, 10),
                ERROR_ACCESS_DENIED // to be recorded: probe/lockfileex.c
            );
            CloseHandle(ctx, none);
            std::fs::remove_dir_all(dir).unwrap();
        },
    );
}

/// Without LOCKFILE_FAIL_IMMEDIATELY the call returns once the range is free ("this call waits
/// until the lock is granted or an error occurs").
#[test]
fn waits_for_the_unlock() {
    with_file(
        concat!(module_path!(), "::waits_for_the_unlock"),
        "wait",
        |ctx, h| {
            assert_eq!(lock_at(ctx, h, 0, 0, 10), 0);
            let unlocked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let other = {
                let unlocked = unlocked.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                    let mut ctx = context();
                    unlocked.store(true, std::sync::atomic::Ordering::SeqCst);
                    assert!(UnlockFile(&mut ctx, h.to_raw(), 0, 0, 10, 0));
                })
            };
            assert_eq!(lock_at(ctx, h, EXCLUSIVE, 0, 10), 0);
            assert!(unlocked.load(std::sync::atomic::Ordering::SeqCst));
            other.join().unwrap();
        },
    );
}

/// A handle closed under a waiting call: the call fails rather than lock a closed handle.
#[test]
fn close_ends_the_wait() {
    in_own_process(concat!(module_path!(), "::close_ends_the_wait"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open("closed", b"0123456789");
        assert_eq!(lock_at(&mut ctx, h, EXCLUSIVE, 0, 10), 0);
        let other = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let mut ctx = context();
            assert!(CloseHandle(&mut ctx, h));
        });
        assert_eq!(lock_at(&mut ctx, h, EXCLUSIVE, 0, 10), ERROR_INVALID_HANDLE);
        other.join().unwrap();
        std::fs::remove_file(path).unwrap();
    });
}
