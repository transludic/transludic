//! OpenMutexA/W, OpenSemaphoreA/W and OpenWaitableTimerA/W as Wine's kernel32 sync tests check
//! them (dlls/kernel32/tests/sync.c test_temporary_objects 215-258, test_mutex 285-376,
//! test_semaphore 730-755, test_waitable_timer 776-801). Expected values are those tests'
//! (Windows' behaviour). A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/sync.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const DEADBEEF: u32 = 0xdead_beef;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_OWNER: u32 = 288;
const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
const READ_CONTROL: u32 = 0x0002_0000;
const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const SEMAPHORE_ALL_ACCESS: u32 = 0x001f_0003;
const TIMER_ALL_ACCESS: u32 = 0x001f_0003;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
    addr
}

/// sync.c 215-258: an object whose last handle is closed has lost its name.
#[test]
fn closed_objects_are_not_found() {
    in_own_process(
        concat!(module_path!(), "::closed_objects_are_not_found"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "WineTestMutex2");
            let h = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(name));
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            set_last_error(DEADBEEF);
            assert!(OpenMutexA(&mut ctx, READ_CONTROL, false, Ptr::new(name)).is_null());
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);

            let name = put_a(&mut ctx, 0x2000, "WineTestSemaphore2");
            let h = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(name));
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            set_last_error(DEADBEEF);
            assert!(OpenSemaphoreA(&mut ctx, READ_CONTROL, false, Ptr::new(name)).is_null());
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);

            let name = put_a(&mut ctx, 0x2000, "WineTestWaitableTimer2");
            let h = CreateWaitableTimerA(&mut ctx, 0, false, name);
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            set_last_error(DEADBEEF);
            assert!(OpenWaitableTimerA(&mut ctx, READ_CONTROL, false, Ptr::new(name)).is_null());
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
        },
    );
}

/// sync.c test_mutex 292-376: no access is ERROR_ACCESS_DENIED; GENERIC_EXECUTE opens one that
/// can be waited for; of the 32 single access bits Windows refuses 0x0de0fffe (bits the mutant
/// type doesn't define: ERROR_ACCESS_DENIED; ACCESS_SYSTEM_SECURITY: ERROR_PRIVILEGE_NOT_HELD)
/// and an opened handle can release the mutex; names are case-sensitive; NULL is
/// ERROR_INVALID_PARAMETER.
#[test]
fn open_mutex() {
    in_own_process(concat!(module_path!(), "::open_mutex"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let name = put_a(&mut ctx, 0x2000, "WineTestMutex");
        set_last_error(DEADBEEF);
        assert!(OpenMutexA(&mut ctx, 0, false, Ptr::new(name)).is_null());
        assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);

        let created = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(name));
        assert!(!created.is_null());
        set_last_error(DEADBEEF);
        assert!(OpenMutexA(&mut ctx, 0, false, Ptr::new(name)).is_null());
        assert_eq!(last_error(), ERROR_ACCESS_DENIED);

        let opened = OpenMutexA(&mut ctx, GENERIC_EXECUTE, false, Ptr::new(name));
        assert!(!opened.is_null());
        assert_eq!(WaitForSingleObject(&mut ctx, opened, u32::MAX), 0);
        assert!(CloseHandle(&mut ctx, opened));
        for _ in 0..31 {
            assert_eq!(WaitForSingleObject(&mut ctx, created, u32::MAX), 0);
        }

        let mut failed = 0u32;
        for i in 0..32 {
            set_last_error(DEADBEEF);
            let opened = OpenMutexA(&mut ctx, 1 << i, false, Ptr::new(name));
            if !opened.is_null() {
                assert!(ReleaseMutex(&mut ctx, opened), "access {:#x}", 1u32 << i);
                assert!(CloseHandle(&mut ctx, opened));
            } else {
                let want = if 1 << i == ACCESS_SYSTEM_SECURITY {
                    ERROR_PRIVILEGE_NOT_HELD
                } else {
                    ERROR_ACCESS_DENIED
                };
                assert_eq!(last_error(), want, "access {:#x}", 1u32 << i);
                ReleaseMutex(&mut ctx, created);
                failed |= 1 << i;
            }
        }
        assert_eq!(failed, 0x0de0_fffe);
        set_last_error(DEADBEEF);
        assert!(!ReleaseMutex(&mut ctx, created));
        assert_eq!(last_error(), ERROR_NOT_OWNER);

        for other in ["WINETESTMUTEX", "winetestmutex"] {
            let n = put_a(&mut ctx, 0x2100, other);
            set_last_error(DEADBEEF);
            assert!(OpenMutexA(&mut ctx, READ_CONTROL, false, Ptr::new(n)).is_null());
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
        }
        set_last_error(DEADBEEF);
        assert!(OpenMutexA(&mut ctx, READ_CONTROL, false, Ptr::new(0)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        set_last_error(DEADBEEF);
        assert!(OpenMutexW(&mut ctx, READ_CONTROL, false, Ptr::new(0)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

        let wname = put_w(&mut ctx, 0x2200, "WineTestMutex");
        let opened = OpenMutexW(&mut ctx, READ_CONTROL, false, Ptr::new(wname));
        assert!(!opened.is_null());
        assert!(CloseHandle(&mut ctx, opened));
        assert!(CloseHandle(&mut ctx, created));
    });
}

/// sync.c test_semaphore 730-755 and test_waitable_timer 776-801: ALL_ACCESS opens the named
/// object, names are case-sensitive, NULL is ERROR_INVALID_PARAMETER for both A and W; an object
/// of another type under the name is ERROR_INVALID_HANDLE (as OpenEvent, sync.c 660-675).
#[test]
fn open_semaphore_and_timer() {
    in_own_process(
        concat!(module_path!(), "::open_semaphore_and_timer"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "sync.c: Test Semaphore");
            let sem = CreateSemaphoreA(&mut ctx, Ptr::new(0), 0, 1, Ptr::new(name));
            assert!(!sem.is_null());
            let h = OpenSemaphoreA(&mut ctx, SEMAPHORE_ALL_ACCESS, false, Ptr::new(name));
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            let upper = put_a(&mut ctx, 0x2100, "sync.c: TEST SEMAPHORE");
            set_last_error(DEADBEEF);
            assert!(
                OpenSemaphoreA(&mut ctx, SEMAPHORE_ALL_ACCESS, false, Ptr::new(upper)).is_null()
            );
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            set_last_error(DEADBEEF);
            assert!(OpenSemaphoreA(&mut ctx, SEMAPHORE_ALL_ACCESS, false, Ptr::new(0)).is_null());
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(DEADBEEF);
            assert!(OpenSemaphoreW(&mut ctx, SEMAPHORE_ALL_ACCESS, false, Ptr::new(0)).is_null());
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(DEADBEEF);
            assert!(OpenMutexA(&mut ctx, READ_CONTROL, false, Ptr::new(name)).is_null());
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(DEADBEEF);
            assert!(OpenSemaphoreA(&mut ctx, 0, false, Ptr::new(name)).is_null());
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);

            let name = put_a(&mut ctx, 0x2000, "sync.c: Test WaitableTimer");
            let timer = CreateWaitableTimerA(&mut ctx, 0, false, name);
            assert!(!timer.is_null());
            let h = OpenWaitableTimerA(&mut ctx, TIMER_ALL_ACCESS, false, Ptr::new(name));
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            let wname = put_w(&mut ctx, 0x2400, "sync.c: Test WaitableTimer");
            let h = OpenWaitableTimerW(&mut ctx, TIMER_ALL_ACCESS, false, Ptr::new(wname));
            assert!(!h.is_null());
            assert!(CloseHandle(&mut ctx, h));
            let upper = put_a(&mut ctx, 0x2100, "sync.c: TEST WAITABLETIMER");
            set_last_error(DEADBEEF);
            assert!(
                OpenWaitableTimerA(&mut ctx, TIMER_ALL_ACCESS, false, Ptr::new(upper)).is_null()
            );
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            set_last_error(DEADBEEF);
            assert!(OpenWaitableTimerA(&mut ctx, TIMER_ALL_ACCESS, false, Ptr::new(0)).is_null());
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(DEADBEEF);
            assert!(OpenWaitableTimerW(&mut ctx, TIMER_ALL_ACCESS, false, Ptr::new(0)).is_null());
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(CloseHandle(&mut ctx, timer));
            assert!(CloseHandle(&mut ctx, sem));
        },
    );
}

/// sync.c test_mutex 320-323: a handle opened with GENERIC_READ | GENERIC_WRITE has no
/// SYNCHRONIZE, so Windows fails the wait on it. Handles alias objects here, so the wait
/// succeeds: the open names the "differs" site (never silent). GENERIC_ALL doesn't.
#[test]
fn open_with_less_access_is_logged() {
    in_own_process(
        concat!(module_path!(), "::open_with_less_access_is_logged"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "WineTestMutex");
            let created = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(name));
            assert!(!created.is_null());
            let hits = |kind: &str| {
                crate::faked::snapshot()
                    .into_iter()
                    .filter(|(k, area, what, _)| {
                        *k == kind && *area == "kernel32" && what.contains("per-handle access")
                    })
                    .count()
            };
            let h = OpenMutexA(&mut ctx, 0x1000_0000, false, Ptr::new(name)); // GENERIC_ALL
            assert!(!h.is_null());
            assert_eq!(hits("differs"), 0);
            let h = OpenMutexA(&mut ctx, 0x8000_0000 | 0x4000_0000, false, Ptr::new(name));
            assert!(!h.is_null());
            assert_eq!(hits("differs"), 1);
        },
    );
}
