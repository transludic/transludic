//! The waits (issue 3503): handles with their two tag bits set, a bad handle behind a signalled
//! one, the pseudo- and standard handles, ntdll's NtWaitForSingleObject and
//! NtWaitForMultipleObjects.
//!
//! Expected values:
//! - Wine's dlls/kernel32/tests/sync.c test_WaitForSingleObject (1340-1443) and
//!   test_WaitForMultipleObjects (1464-1579): the tagged handles, the failing handles, which
//!   pseudo- and standard handles each function takes, the NTSTATUS values;
//! - Microsoft's page of ZwWaitForSingleObject
//!   (https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-zwwaitforsingleobject):
//!   a negative Timeout is relative to now, in 100 ns units, else absolute; a zero one polls; none:
//!   no time limit; STATUS_ACCESS_DENIED;
//! - Wine's include/ntdef.h WAIT_TYPE (WaitAll, WaitAny).
//!
//! Every test runs in its own process: the handle table is the process's.

use super::*;
use crate::HANDLE;
use crate::Ptr;
use crate::ntdll::{NtWaitForMultipleObjects, NtWaitForSingleObject};
use crate::test_util::{context_of, in_own_process};
use runtime::Context;

const DEADBEEF: u32 = 0xdead_beef;
const ERROR_INVALID_HANDLE: u32 = 6;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = 0xffff_ffff;
const STATUS_TIMEOUT: u32 = 0x102;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_ACCESS_DENIED: u32 = 0xc000_0022;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_INVALID_PARAMETER_1: u32 = 0xc000_00ef;
const WAIT_ALL: u32 = 0;
const WAIT_ANY: u32 = 1;
/// sync.c 1327: (HANDLE)0xdeadbee0, no handle.
const INVALID: u32 = 0xdead_bee0;
const CURRENT_PROCESS: u32 = -1i32 as u32;
const CURRENT_THREAD: u32 = -2i32 as u32;
/// ~2 (no pseudo-handle of a waitable object) and the three token pseudo-handles.
const NOT_WAITABLE: [u32; 4] = [-3i32 as u32, -4i32 as u32, -5i32 as u32, -6i32 as u32];
const STD: [u32; 3] = [-10i32 as u32, -11i32 as u32, -12i32 as u32];
/// The handle array and the LARGE_INTEGER the tests pass.
const ARRAY: u32 = 0x3100;
const TIMEOUT: u32 = 0x3000;

fn process() -> Context {
    let ctx = context_of(0x2_0000);
    init_state(0x40_0000, 0..0);
    ctx
}

fn event(ctx: &mut Context, manual: bool, set: bool) -> u32 {
    let h = CreateEventA(ctx, Ptr::new(0), manual, set, Ptr::new(0));
    assert!(!h.is_null());
    h.to_raw()
}

/// WaitForSingleObject(h, 0) and the last error it left (DEADBEEF: none).
fn single(ctx: &mut Context, h: u32) -> (u32, u32) {
    set_last_error(DEADBEEF);
    let r = WaitForSingleObject(ctx, HANDLE::from_raw(h), 0);
    (r, last_error())
}

fn put(ctx: &mut Context, handles: &[u32]) {
    for (i, &h) in (0u32..).zip(handles) {
        ctx.memory
            .write::<u32>(ARRAY.wrapping_add(i.wrapping_mul(4)), h);
    }
}

/// WaitForMultipleObjects(handles, all, 0) and the last error it left.
fn multiple(ctx: &mut Context, handles: &[u32], all: bool) -> (u32, u32) {
    put(ctx, handles);
    set_last_error(DEADBEEF);
    let count = handles.len() as u32;
    let r = WaitForMultipleObjects(ctx, count, Ptr::new(ARRAY), all, 0);
    (r, last_error())
}

fn nt_single(ctx: &mut Context, h: u32) -> u32 {
    ctx.memory.write::<u64>(TIMEOUT, 0);
    set_last_error(DEADBEEF);
    let status = NtWaitForSingleObject(ctx, HANDLE::from_raw(h), 0, TIMEOUT);
    assert_eq!(last_error(), DEADBEEF, "an NT call leaves the last error");
    status
}

fn nt_multiple(ctx: &mut Context, handles: &[u32], wait_type: u32) -> u32 {
    put(ctx, handles);
    ctx.memory.write::<u64>(TIMEOUT, 0);
    set_last_error(DEADBEEF);
    let count = handles.len() as u32;
    let status = NtWaitForMultipleObjects(ctx, count, ARRAY, wait_type, 0, TIMEOUT);
    assert_eq!(last_error(), DEADBEEF, "an NT call leaves the last error");
    status
}

/// sync.c 1340-1401: the low two bits of a handle are not part of its name; with them set it is
/// the same event, or still no handle.
#[test]
fn tagged_handles_wait_as_untagged_ones() {
    in_own_process(
        concat!(module_path!(), "::tagged_handles_wait_as_untagged_ones"),
        || {
            let mut ctx = process();
            let signaled = event(&mut ctx, true, true);
            let nonsignaled = event(&mut ctx, true, false);
            assert_eq!((signaled & 3, nonsignaled & 3), (0, 0));
            for tag in 0..4 {
                assert_eq!(single(&mut ctx, signaled | tag), (0, DEADBEEF), "{tag}");
                let r = single(&mut ctx, nonsignaled | tag);
                assert_eq!(r, (WAIT_TIMEOUT, DEADBEEF), "{tag}");
                let r = single(&mut ctx, INVALID | tag);
                assert_eq!(r, (WAIT_FAILED, ERROR_INVALID_HANDLE), "{tag}");
                assert_eq!(nt_single(&mut ctx, signaled | tag), 0, "{tag}");
                assert_eq!(nt_single(&mut ctx, nonsignaled | tag), STATUS_TIMEOUT);
                let status = nt_single(&mut ctx, INVALID | tag);
                assert_eq!(status, STATUS_INVALID_HANDLE, "{tag}");
                let r = multiple(&mut ctx, &[nonsignaled | tag, signaled | tag], false);
                assert_eq!(r, (1, DEADBEEF), "{tag}");
            }
        },
    );
}

/// The tag names the same handle (above), so the other functions take it too: SetEvent sets its
/// event, DuplicateHandle duplicates it and CloseHandle closes it.
// to be recorded: probe/nt_wait.c (sync.c only waits on tagged handles)
#[test]
fn a_tagged_handle_sets_and_closes() {
    in_own_process(
        concat!(module_path!(), "::a_tagged_handle_sets_and_closes"),
        || {
            let mut ctx = process();
            let h = event(&mut ctx, true, false);
            assert!(SetEvent(&mut ctx, HANDLE::from_raw(h | 1)));
            assert_eq!(single(&mut ctx, h), (0, DEADBEEF));
            let process = CURRENT_PROCESS;
            let same_access = 2;
            let out = 0x2100;
            assert!(DuplicateHandle(
                &mut ctx,
                process,
                h | 1,
                process,
                out,
                0,
                false,
                same_access
            ));
            let duplicate = ctx.memory.read::<u32>(out);
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(duplicate)));
            assert_eq!(single(&mut ctx, h), (0, DEADBEEF));
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h | 2)));
            assert_eq!(single(&mut ctx, h), (WAIT_FAILED, ERROR_INVALID_HANDLE));
            set_last_error(DEADBEEF);
            assert!(!CloseHandle(&mut ctx, HANDLE::from_raw(h | 3)));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

/// A kernel table's handles are multiples of 4, and it looks behind the tag only for a value
/// that names nothing itself; other tables take each value for itself.
#[test]
fn only_a_kernel_table_has_tag_bits() {
    let mut kernel = crate::handle::Handles::<u8>::kernel(0x1000);
    let (a, b) = (kernel.add(1), kernel.add(2));
    assert_eq!((a.to_raw(), b.to_raw()), (0x1000, 0x1004));
    assert_eq!(kernel.get(HANDLE::from_raw(0x1003)), Some(&1));
    assert_eq!(kernel.resolve(HANDLE::from_raw(0x1005)), b);
    assert_eq!(kernel.get(HANDLE::from_raw(0x1009)), None);
    let mut other = crate::handle::Handles::<u8>::new(0x1000);
    let (a, b) = (other.add(1), other.add(2));
    assert_eq!((a.to_raw(), b.to_raw()), (0x1000, 0x1001));
    assert_eq!(other.get(HANDLE::from_raw(0x1002)), None);
    assert_eq!(other.get(b), Some(&2));
}

/// sync.c 1526-1556: a handle that is none fails the wait for any of them, wherever it stands
/// in the list, and the signalled objects before it keep their signal.
#[test]
fn a_failing_wait_takes_no_signal() {
    in_own_process(
        concat!(module_path!(), "::a_failing_wait_takes_no_signal"),
        || {
            let mut ctx = process();
            let auto = event(&mut ctx, false, true);
            for bad in [INVALID, CURRENT_PROCESS, CURRENT_THREAD, STD[0], 0] {
                for all in [false, true] {
                    let r = multiple(&mut ctx, &[auto, bad], all);
                    assert_eq!(r.0 == WAIT_FAILED, bad != STD[0], "{bad:x} {all}");
                    if bad != STD[0] {
                        assert_eq!(r.1, ERROR_INVALID_HANDLE, "{bad:x} {all}");
                        assert_eq!(single(&mut ctx, auto).0, 0, "still set {bad:x} {all}");
                    }
                    assert!(SetEvent(&mut ctx, HANDLE::from_raw(auto)));
                }
                let status = nt_multiple(&mut ctx, &[auto, bad], WAIT_ANY);
                assert_eq!(status, STATUS_INVALID_HANDLE, "{bad:x}");
                assert_eq!(single(&mut ctx, auto).0, 0, "still set {bad:x}");
                assert!(SetEvent(&mut ctx, HANDLE::from_raw(auto)));
            }
        },
    );
}

/// sync.c 1404-1417 and 1521-1556: a wait for one object takes the current process's and
/// thread's pseudo-handles (never signalled while the caller waits) and no other; a wait for
/// several takes none, however many it has.
#[test]
fn pseudo_handles() {
    in_own_process(concat!(module_path!(), "::pseudo_handles"), || {
        let mut ctx = process();
        for h in [CURRENT_PROCESS, CURRENT_THREAD] {
            assert_eq!(single(&mut ctx, h), (WAIT_TIMEOUT, DEADBEEF), "{h:x}");
            set_last_error(DEADBEEF);
            let r = WaitForSingleObjectEx(&mut ctx, HANDLE::from_raw(h), 0, false);
            assert_eq!((r, last_error()), (WAIT_TIMEOUT, DEADBEEF), "{h:x}");
            assert_eq!(nt_single(&mut ctx, h), STATUS_TIMEOUT, "{h:x}");
        }
        for h in NOT_WAITABLE {
            let r = single(&mut ctx, h);
            assert_eq!(r, (WAIT_FAILED, ERROR_INVALID_HANDLE), "{h:x}");
            assert_eq!(nt_single(&mut ctx, h), STATUS_INVALID_HANDLE, "{h:x}");
        }
        let all_six = [CURRENT_PROCESS, CURRENT_THREAD]
            .into_iter()
            .chain(NOT_WAITABLE);
        for h in all_six {
            let r = multiple(&mut ctx, &[h], false);
            assert_eq!(r, (WAIT_FAILED, ERROR_INVALID_HANDLE), "{h:x}");
            assert_eq!(nt_multiple(&mut ctx, &[h], WAIT_ANY), STATUS_INVALID_HANDLE);
            assert_eq!(nt_multiple(&mut ctx, &[h], WAIT_ALL), STATUS_INVALID_HANDLE);
        }
    });
}

/// sync.c 1420-1438 and 1562-1574: STD_INPUT_HANDLE, STD_OUTPUT_HANDLE and STD_ERROR_HANDLE
/// stand for the standard handles in kernel32's waits (signalled or not) and are no handles to
/// ntdll.
#[test]
fn standard_handles() {
    in_own_process(concat!(module_path!(), "::standard_handles"), || {
        let mut ctx = process();
        for h in STD {
            let (r, error) = single(&mut ctx, h);
            assert!(r == 0 || r == WAIT_TIMEOUT, "{h:x}: {r:x} {error}");
            let (r, error) = multiple(&mut ctx, &[h], false);
            assert!(r == 0 || r == WAIT_TIMEOUT, "{h:x}: {r:x} {error}");
            assert_eq!(nt_single(&mut ctx, h), STATUS_INVALID_HANDLE, "{h:x}");
            for wait_type in [WAIT_ANY, WAIT_ALL] {
                let status = nt_multiple(&mut ctx, &[h], wait_type);
                assert_eq!(status, STATUS_INVALID_HANDLE, "{h:x}");
            }
        }
    });
}

/// sync.c 1486-1519: a wait for any of them takes the lowest signalled one and leaves the
/// others.
#[test]
fn nt_waits_for_the_lowest_signalled_object() {
    in_own_process(
        concat!(module_path!(), "::nt_waits_for_the_lowest_signalled_object"),
        || {
            let mut ctx = process();
            let events: Vec<u32> = (0..64).map(|_| event(&mut ctx, false, true)).collect();
            for i in 0..64 {
                assert_eq!(nt_multiple(&mut ctx, &events, WAIT_ANY), i);
            }
            assert_eq!(nt_multiple(&mut ctx, &events, WAIT_ANY), STATUS_TIMEOUT);
            for &h in &events {
                assert!(SetEvent(&mut ctx, HANDLE::from_raw(h)));
            }
            assert_eq!(nt_multiple(&mut ctx, &events, WAIT_ALL), 0);
            assert_eq!(nt_multiple(&mut ctx, &events, WAIT_ALL), STATUS_TIMEOUT);
        },
    );
}

/// The Timeout: NULL waits until signalled, a negative one is a time from now, any other the
/// system time to wait until (in 100 ns units). ZwWaitForSingleObject page.
#[test]
fn nt_timeouts() {
    in_own_process(concat!(module_path!(), "::nt_timeouts"), || {
        let mut ctx = process();
        let signaled = HANDLE::from_raw(event(&mut ctx, true, true));
        let nonsignaled = HANDLE::from_raw(event(&mut ctx, true, false));
        assert_eq!(NtWaitForSingleObject(&mut ctx, signaled, 0, 0), 0);
        // 30 ms from now.
        ctx.memory.write::<i64>(TIMEOUT, -300_000);
        let start = host::host().time();
        let status = NtWaitForSingleObject(&mut ctx, nonsignaled, 0, TIMEOUT);
        assert_eq!(status, STATUS_TIMEOUT);
        let took = host::host().time().wrapping_sub(start);
        assert!(took >= 20, "{took} ms");
        // A moment in 1601: long past. to be recorded: probe/nt_wait.c (the page says that a
        // negative value is relative, not in so many words that a positive one is absolute).
        ctx.memory.write::<i64>(TIMEOUT, 1);
        let status = NtWaitForSingleObject(&mut ctx, nonsignaled, 0, TIMEOUT);
        assert_eq!(status, STATUS_TIMEOUT);
        // 30 ms from the system time.
        GetSystemTimeAsFileTime(&mut ctx, TIMEOUT);
        let at = ctx.memory.read::<i64>(TIMEOUT).saturating_add(300_000);
        ctx.memory.write::<i64>(TIMEOUT, at);
        let start = host::host().time();
        let status = NtWaitForSingleObject(&mut ctx, nonsignaled, 0, TIMEOUT);
        assert_eq!(status, STATUS_TIMEOUT);
        let took = host::host().time().wrapping_sub(start);
        assert!(took >= 20, "{took} ms");
    });
}

/// A handle without SYNCHRONIZE can't be waited on (STATUS_ACCESS_DENIED, ZwWaitForSingleObject
/// page); counts of 0 and more than 64 and an unknown wait type are refused.
#[test]
fn nt_refusals() {
    in_own_process(concat!(module_path!(), "::nt_refusals"), || {
        let mut ctx = process();
        let name = 0x2000;
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            name,
            b"nt_refusals\0"
        ));
        assert!(!CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(name)).is_null());
        let read_write = 0xc000_0000; // GENERIC_READ | GENERIC_WRITE
        let opened = OpenMutexA(&mut ctx, read_write, false, Ptr::new(name)).to_raw();
        assert_eq!(nt_single(&mut ctx, opened), STATUS_ACCESS_DENIED);
        assert_eq!(nt_single(&mut ctx, opened | 1), STATUS_ACCESS_DENIED);
        let h = event(&mut ctx, true, true);
        put(&mut ctx, &[h; 65]);
        // to be recorded: probe/nt_wait.c (the statuses for the counts and the wait type)
        for (count, wait_type, status) in [
            (0, WAIT_ANY, STATUS_INVALID_PARAMETER_1),
            (65, WAIT_ANY, STATUS_INVALID_PARAMETER_1),
            (1, 7, STATUS_INVALID_PARAMETER),
        ] {
            let r = NtWaitForMultipleObjects(&mut ctx, count, ARRAY, wait_type, 0, 0);
            assert_eq!(r, status, "{count} {wait_type}");
        }
    });
}
