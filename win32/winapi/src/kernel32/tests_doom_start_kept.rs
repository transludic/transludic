//! Pending LockFileEx requests and NotifyWinEvent's last error, beside
//! tests_doom_start_review.rs.

use super::tests_overlapped::{event, signaled};
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const NAME: u32 = 0x3000;
const EXCLUSIVE: u32 = 2;
const ERROR_IO_PENDING: u32 = 997;

/// NotifyWinEvent returns nothing; what it leaves in the last error: Wine 12.0-rc1,
/// testdata/kept_x86.wine.txt.
#[test]
fn notify_win_event_and_the_last_error() {
    in_own_process(
        concat!(module_path!(), "::notify_win_event_and_the_last_error"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            // (row, window, last error after a call with 0xdeadbeef before it)
            for (row, hwnd, after) in [
                ("a handle that is none", 0x1234, 0xdead_beef),
                ("no window", 0, 1400), // ERROR_INVALID_WINDOW_HANDLE
            ] {
                set_last_error(0xdead_beef);
                let hwnd = crate::user32::HWND::from_raw(hwnd);
                crate::user32::NotifyWinEvent(&mut ctx, 0x8005, hwnd, -4, 0);
                assert_eq!(GetLastError(&mut ctx), after, "{row}");
            }
        },
    );
}

/// A new file opened with FILE_FLAG_OVERLAPPED.
fn overlapped_file(ctx: &mut Context) -> crate::HANDLE {
    ctx.memory.write::<[u8; 8]>(NAME, *b"pending\0");
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME),
        0xc000_0000, // GENERIC_READ | GENERIC_WRITE
        0,
        Ptr::new(0),
        Ok(CreationDisposition::CREATE_ALWAYS),
        0x4000_0000,
        0,
    );
    assert!(!h.is_invalid());
    h
}

/// Every pending request gets its own lock, and only when its whole range is free: "The system
/// will signal the event specified in the OVERLAPPED structure after the lock is granted"
/// (Microsoft's "LockFileEx function (fileapi.h)"; no recording has this case).
#[test]
fn pending_locks_are_granted_as_their_ranges_get_free() {
    in_own_process(
        concat!(
            module_path!(),
            "::pending_locks_are_granted_as_their_ranges_get_free"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-pendinglocks");
            let h = overlapped_file(ctx);
            let raw = h.to_raw();
            // (OVERLAPPED, offset, count): 10 bytes at 0, at 5 and at 20; the last over all.
            let ranges = [
                (0x2000, 0, 10),
                (0x2040, 5, 10),
                (0x2080, 20, 10),
                (0x20c0, 0, 30),
            ];
            let mut events = Vec::new();
            let mut results = Vec::new();
            for (ov, offset, count) in ranges {
                let ev = event(ctx);
                ctx.memory.write::<[u32; 5]>(ov, [0, 0, offset, 0, ev]);
                set_last_error(0);
                let ok = LockFileEx(ctx, raw, EXCLUSIVE, 0, count, 0, ov);
                results.push((ok, GetLastError(ctx)));
                events.push(ev);
            }
            let pending = (false, ERROR_IO_PENDING);
            assert_eq!(results, [(true, 0), pending, (true, 0), pending]);
            let state = |ctx: &mut Context| [1, 3].map(|i: usize| signaled(ctx, events[i]));
            let unlock = |ctx: &mut Context, i: usize| {
                let (ov, _, count) = ranges[i];
                UnlockFileEx(ctx, raw, 0, count, 0, ov)
            };
            assert_eq!(state(ctx), [false, false]);
            assert!(unlock(ctx, 2));
            assert_eq!(state(ctx), [false, false], "20..30 is free");
            assert!(unlock(ctx, 0));
            assert_eq!(state(ctx), [true, false], "0..10 is free, 5..15 held");
            assert!(unlock(ctx, 1));
            assert_eq!(state(ctx), [true, true], "all is free");
            assert!(unlock(ctx, 3));
            assert!(!unlock(ctx, 3), "each is held once");
            CloseHandle(ctx, h);
            std::fs::remove_dir_all(dir).unwrap();
        },
    );
}

/// A 64-bit program's pending request: Offset at +16 and hEvent at +24 (Microsoft's
/// "OVERLAPPED structure (minwinbase.h)"), read when it is made and when it is granted.
#[cfg(feature = "x64")]
#[test]
fn a_pending_lock_of_a_64_bit_program() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::a_pending_lock_of_a_64_bit_program"),
        || {
            const FIRST: u32 = 0x2000;
            const SECOND: u32 = 0x2040;
            const COUNT: u32 = 0x2f00;
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-pendinglock64");
            let h = overlapped_file(ctx);
            let raw = u64::from(h.to_raw());
            let offset = (1u64 << 32) + 5;
            let ev = u64::from(event(ctx));
            let result = |ctx: &mut Context| {
                let args = [raw, u64::from(SECOND), u64::from(COUNT), 0];
                call_win64(ctx, GetOverlappedResult_win64, &args)
            };
            ctx.memory.write::<[u64; 5]>(FIRST, [0, 0, offset, 0, 0]);
            // The word after the structure stays as it is.
            let second = [0, 0, offset, ev, 0x5555_5555_5555_5555];
            ctx.memory.write::<[u64; 5]>(SECOND, second);
            let lock = |ov: u32| [raw, u64::from(EXCLUSIVE), 0, 10, 0, u64::from(ov)];
            let unlock = |ov: u32| [raw, 0, 10, 0, u64::from(ov)];
            assert_eq!(call_win64(ctx, LockFileEx_win64, &lock(FIRST)), 1);
            assert_eq!(call_win64(ctx, LockFileEx_win64, &lock(SECOND)), 0);
            assert_eq!(GetLastError(ctx), ERROR_IO_PENDING);
            assert!(!signaled(ctx, ev as u32));
            assert_eq!(result(ctx), 0);
            assert_eq!(GetLastError(ctx), 996); // ERROR_IO_INCOMPLETE
            assert_eq!(call_win64(ctx, UnlockFileEx_win64, &unlock(FIRST)), 1);
            assert!(signaled(ctx, ev as u32));
            assert_eq!(result(ctx), 1);
            assert_eq!(ctx.memory.read::<[u64; 3]>(SECOND + 16), second[2..]);
            assert_eq!(call_win64(ctx, UnlockFileEx_win64, &unlock(SECOND)), 1);
            CloseHandle(ctx, h);
            std::fs::remove_dir_all(dir).unwrap();
        },
    );
}
