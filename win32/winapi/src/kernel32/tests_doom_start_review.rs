//! LockFileEx, UnlockFileEx, GetModuleHandleEx and SystemTimeToTzSpecificLocalTime beside
//! tests_lockfileex.rs and tests_handle_find_time.rs. A test marked "waits for" is ignored
//! until the named probe has run; its value is then taken from the recording.
//!
//! UNCOMPILED: written while no build was allowed (review of 72d820dea), never run.

use super::tests_handle_find_time::{BASE, LOCAL, UTC, ZONE, Zone, date, put_zone, with_image};
use super::tests_overlapped::{event, signaled};
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const OV: u32 = 0x2000;
const MODULE: u32 = 0x2800;
const FROM_ADDRESS: u32 = 4;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// A nonzero reserved argument ("must be set to zero") together with a handle that is none.
#[test]
#[ignore = "waits for probe/k32_review.c, rows \"reserved 1, closed handle\""]
fn a_reserved_argument_with_a_bad_handle() {
    in_own_process(
        concat!(module_path!(), "::a_reserved_argument_with_a_bad_handle"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(BASE, 0..0);
            ctx.memory.write::<[u8; 20]>(OV, [0; 20]);
            set_last_error(0xdead_beef);
            assert!(!LockFileEx(&mut ctx, 0x1234, 1, 1, 10, 0, OV));
            assert_eq!(
                GetLastError(&mut ctx),
                ERROR_INVALID_PARAMETER,
                "LockFileEx"
            );
            set_last_error(0xdead_beef);
            assert!(!UnlockFileEx(&mut ctx, 0x1234, 1, 10, 0, OV));
            assert_eq!(
                GetLastError(&mut ctx),
                ERROR_INVALID_PARAMETER,
                "UnlockFileEx"
            );
        },
    );
}

/// GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS with a NULL address.
#[test]
#[ignore = "waits for probe/k32_review.c, rows \"FROM_ADDRESS NULL\""]
fn a_null_address_names_the_program() {
    in_own_process(
        concat!(module_path!(), "::a_null_address_names_the_program"),
        || {
            let mut ctx = with_image();
            for wide in [false, true] {
                // UNCHANGED_REFCOUNT is 2.
                for flags in [FROM_ADDRESS, FROM_ADDRESS | 2] {
                    ctx.memory.write::<u32>(MODULE, 0xdead_beef);
                    let ok = if wide {
                        GetModuleHandleExW(&mut ctx, flags, Ptr::new(0), MODULE)
                    } else {
                        GetModuleHandleExA(&mut ctx, flags, Ptr::new(0), MODULE)
                    };
                    assert_eq!(
                        (ok, ctx.memory.read::<u32>(MODULE)),
                        (true, BASE),
                        "wide {wide} flags {flags}"
                    );
                }
            }
        },
    );
}

/// The biases are the program's numbers: none of them may end the program. DaylightBias is
/// the largest LONG and the date near the end of SYSTEMTIME's range (year 30827: Microsoft's
/// "SYSTEMTIME structure"). In January the standard time applies, with both of its biases 0,
/// so the local time is the UTC one (Microsoft's "TIME_ZONE_INFORMATION structure": UTC =
/// local time + bias). Fails in a build with overflow checks (the dev profile), not in the
/// fast one.
#[test]
fn a_huge_bias_in_a_late_year() {
    let mut ctx = context();
    let zone = Zone {
        bias: 0,
        standard: date(10, 5, 3),
        standard_bias: 0,
        daylight: date(3, 5, 2),
        daylight_bias: i32::MAX,
    };
    put_zone(&mut ctx, &zone);
    let utc: [u16; 8] = [30827, 1, 0, 10, 12, 30, 0, 0];
    ctx.memory.write::<[u16; 8]>(UTC, utc);
    ctx.memory.write::<[u16; 8]>(LOCAL, [0xcccc; 8]);
    assert!(SystemTimeToTzSpecificLocalTime(&mut ctx, ZONE, UTC, LOCAL));
    let mut local = ctx.memory.read::<[u16; 8]>(LOCAL);
    local[2] = 0; // the day of the week, which the input leaves out
    assert_eq!(local, utc);
}

fn put_a(ctx: &mut Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// "The LockFileEx function operates asynchronously if the file handle was opened for
/// asynchronous I/O, unless the LOCKFILE_FAIL_IMMEDIATELY flag is specified. If an exclusive
/// lock is requested for a range of a file that already has a shared or exclusive lock, the
/// function returns the error ERROR_IO_PENDING. The system will signal the event specified in
/// the OVERLAPPED structure after the lock is granted." (Microsoft's "LockFileEx function
/// (fileapi.h)"). A program with one thread unlocks only after the call has returned.
///
/// The other thread's unlock only ends a call that waits, so that this fails and doesn't hang.
#[test]
fn an_overlapped_handle_gets_io_pending() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    in_own_process(
        concat!(module_path!(), "::an_overlapped_handle_gets_io_pending"),
        || {
            const EXCLUSIVE: u32 = 2;
            const FIRST: u32 = 0x2040;
            const ERROR_IO_PENDING: u32 = 997;
            const STATUS_PENDING: u32 = 0x103;
            let mut ctx = context();
            crate::kernel32::init_state(BASE, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-lockpending");
            put_a(&mut ctx, 0x3000, "locked");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(0x3000),
                0xc000_0000, // GENERIC_READ | GENERIC_WRITE
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x4000_0000, // FILE_FLAG_OVERLAPPED
                0,
            );
            assert!(!h.is_invalid());
            let raw = h.to_raw();
            ctx.memory.write::<[u8; 20]>(FIRST, [0; 20]);
            assert!(LockFileEx(&mut ctx, raw, EXCLUSIVE, 0, 10, 0, FIRST));

            let returned = std::sync::Arc::new(AtomicBool::new(false));
            let rescue = {
                let returned = returned.clone();
                std::thread::spawn(move || {
                    for _ in 0..100 {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        if returned.load(SeqCst) {
                            return;
                        }
                    }
                    UnlockFile(&mut context(), raw, 0, 0, 10, 0);
                })
            };
            let ev = event(&mut ctx);
            ctx.memory.write::<[u8; 20]>(OV, [0; 20]);
            ctx.memory.write::<u32>(OV + 16, ev);
            set_last_error(0xdead_beef);
            let ok = LockFileEx(&mut ctx, raw, EXCLUSIVE, 0, 10, 0, OV);
            let error = GetLastError(&mut ctx);
            returned.store(true, SeqCst);
            rescue.join().unwrap();
            assert_eq!((ok, error), (false, ERROR_IO_PENDING));
            assert_eq!(ctx.memory.read::<u32>(OV), STATUS_PENDING);
            assert!(!signaled(&mut ctx, ev), "not granted yet");

            assert!(UnlockFileEx(&mut ctx, raw, 0, 10, 0, FIRST));
            assert!(signaled(&mut ctx, ev), "granted by the unlock");
            assert!(GetOverlappedResult(&mut ctx, raw, OV, 0x3100, false));
            // The second lock is held now, once.
            assert!(UnlockFileEx(&mut ctx, raw, 0, 10, 0, OV));
            assert!(!UnlockFileEx(&mut ctx, raw, 0, 10, 0, OV));
            CloseHandle(&mut ctx, h);
            std::fs::remove_dir_all(dir).unwrap();
        },
    );
}

/// ReadDirectoryChangesW of a 64-bit program and GetOverlappedResult see one OVERLAPPED:
/// hEvent at +24, InternalHigh at +8 (Microsoft's "OVERLAPPED structure (minwinbase.h)"). The
/// count is that of one FILE_NOTIFY_INFORMATION with the name "sub": 12 bytes and 6
/// (Microsoft's "FILE_NOTIFY_INFORMATION structure (winnt.h)"). The setup is
/// tests_dirchanges_latch.rs's. (Ticket 3498's code; it fails since GetOverlappedResult has
/// the 64-bit layout.)
#[cfg(feature = "x64")]
#[test]
fn directory_changes_of_a_64_bit_program() {
    use crate::test_util::call_win64;
    in_own_process(
        concat!(module_path!(), "::directory_changes_of_a_64_bit_program"),
        || {
            const COUNT: u32 = 0x2ff0;
            let mut ctx = context();
            let _dir = super::test_tmpdir::fresh_dir("winapi-dirchanges-x64");
            crate::kernel32::init_state(BASE, 0..0);
            put_a(&mut ctx, 0x2100, "C:\\watchdir");
            put_a(&mut ctx, 0x2200, "C:\\watchdir\\sub");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2100), 0));
            let dir = CreateFileA(
                &mut ctx,
                Ptr::new(0x2100),
                1, // FILE_LIST_DIRECTORY
                7,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x4200_0000, // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED
                0,
            );
            assert!(!dir.is_invalid());
            let ev = event(&mut ctx);
            ctx.memory.write::<[u8; 32]>(OV, [0; 32]);
            ctx.memory.write::<u64>(OV + 24, u64::from(ev));
            // FILE_NOTIFY_CHANGE_DIR_NAME is 2.
            let args = [dir.to_raw(), 0x3000, 0x1000, 0, 2, 0, OV, 0].map(u64::from);
            assert_eq!(call_win64(&mut ctx, ReadDirectoryChangesW_win64, &args), 1);
            assert!(!signaled(&mut ctx, ev));

            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2200), 0));
            // (No wait on the event before this: it would never end where the event isn't set.)
            assert!(signaled(&mut ctx, ev), "hEvent at +24");
            let args = [dir.to_raw(), OV, COUNT, 0].map(u64::from);
            assert_eq!(call_win64(&mut ctx, GetOverlappedResult_win64, &args), 1);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 18);
            assert_eq!(ctx.memory.read::<u64>(OV + 8), 18, "InternalHigh");
        },
    );
}
