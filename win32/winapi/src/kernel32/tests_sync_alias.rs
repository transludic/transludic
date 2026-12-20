//! A handle Open{Mutex,Semaphore,WaitableTimer} returns carries the access it was granted, as on
//! Windows: Wine's kernel32 sync.c test_mutex 319-323 (GENERIC_READ | GENERIC_WRITE has no
//! SYNCHRONIZE, so the wait fails) and Microsoft's documentation of ReleaseSemaphore ("must have
//! the SEMAPHORE_MODIFY_STATE access right"), SetWaitableTimer and CancelWaitableTimer
//! ("TIMER_MODIFY_STATE"). Expected values are those (not our output). A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/sync.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const DEADBEEF: u32 = 0xdead_beef;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_OWNER: u32 = 288;
const WAIT_FAILED: u32 = 0xffff_ffff;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const SEMAPHORE_MODIFY_STATE: u32 = 0x0002;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// sync.c 319-323: the GENERIC_READ | GENERIC_WRITE handle can't wait (ERROR_ACCESS_DENIED)
/// and the wait takes no ownership; the creator's handle still waits. Its duplicate has the same
/// access, and each is closed once (a second close of one is ERROR_INVALID_HANDLE).
#[test]
fn read_write_mutex_handle_cannot_wait() {
    in_own_process(
        concat!(module_path!(), "::read_write_mutex_handle_cannot_wait"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "WineTestMutex");
            let created = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(name));
            assert!(!created.is_null());
            let opened = OpenMutexA(
                &mut ctx,
                GENERIC_READ | GENERIC_WRITE,
                false,
                Ptr::new(name),
            );
            assert!(!opened.is_null());
            assert_ne!(opened, created);
            set_last_error(DEADBEEF);
            assert_eq!(WaitForSingleObject(&mut ctx, opened, 0), WAIT_FAILED);
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            // Not owned: the failed wait took nothing.
            set_last_error(DEADBEEF);
            assert!(!ReleaseMutex(&mut ctx, created));
            assert_eq!(last_error(), ERROR_NOT_OWNER);

            let dup_at = 0x2100;
            let me = 0xffff_ffff; // GetCurrentProcess()
            assert!(DuplicateHandle(
                &mut ctx,
                me,
                opened.to_raw(),
                me,
                dup_at,
                0,
                false,
                2 // DUPLICATE_SAME_ACCESS
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(dup_at));
            set_last_error(DEADBEEF);
            assert_eq!(WaitForSingleObject(&mut ctx, dup, 0), WAIT_FAILED);
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);

            assert!(CloseHandle(&mut ctx, opened));
            set_last_error(DEADBEEF);
            assert!(!CloseHandle(&mut ctx, opened));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(CloseHandle(&mut ctx, dup));

            // The object lives on through the creator's handle, which can wait.
            assert_eq!(WaitForSingleObject(&mut ctx, created, 0), 0);
            assert!(ReleaseMutex(&mut ctx, created));
            assert!(CloseHandle(&mut ctx, created));
        },
    );
}

/// ReleaseSemaphore needs SEMAPHORE_MODIFY_STATE (Microsoft's ReleaseSemaphore documentation):
/// a SYNCHRONIZE-only handle can wait but not release; a SEMAPHORE_MODIFY_STATE one releases.
#[test]
fn semaphore_release_needs_modify_state() {
    in_own_process(
        concat!(module_path!(), "::semaphore_release_needs_modify_state"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "WineTestSemaphore");
            let created = CreateSemaphoreA(&mut ctx, Ptr::new(0), 1, 2, Ptr::new(name));
            assert!(!created.is_null());
            let sync = OpenSemaphoreA(&mut ctx, SYNCHRONIZE, false, Ptr::new(name));
            assert!(!sync.is_null());
            set_last_error(DEADBEEF);
            assert!(!ReleaseSemaphore(&mut ctx, sync, 1, Ptr::new(0)));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert_eq!(WaitForSingleObject(&mut ctx, sync, 0), 0);
            let modify = OpenSemaphoreA(&mut ctx, SEMAPHORE_MODIFY_STATE, false, Ptr::new(name));
            assert!(!modify.is_null());
            assert!(ReleaseSemaphore(&mut ctx, modify, 1, Ptr::new(0)));
            assert!(CloseHandle(&mut ctx, sync));
            assert!(CloseHandle(&mut ctx, modify));
            assert!(CloseHandle(&mut ctx, created));
        },
    );
}

/// SetWaitableTimer and CancelWaitableTimer need TIMER_MODIFY_STATE (Microsoft's documentation
/// of both): a SYNCHRONIZE-only handle is ERROR_ACCESS_DENIED.
#[test]
fn timer_set_needs_modify_state() {
    in_own_process(
        concat!(module_path!(), "::timer_set_needs_modify_state"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let name = put_a(&mut ctx, 0x2000, "WineTestTimer");
            let created = CreateWaitableTimerA(&mut ctx, 0, false, name);
            assert!(!created.is_null());
            let sync = OpenWaitableTimerA(&mut ctx, SYNCHRONIZE, false, Ptr::new(name));
            assert!(!sync.is_null());
            let due = 0x2100;
            ctx.memory.write::<i64>(due, -10_000);
            set_last_error(DEADBEEF);
            assert!(!SetWaitableTimer(&mut ctx, sync, due, 0, 0, 0, false));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            set_last_error(DEADBEEF);
            assert!(!CancelWaitableTimer(&mut ctx, sync));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert!(SetWaitableTimer(&mut ctx, created, due, 0, 0, 0, false));
            assert!(CloseHandle(&mut ctx, sync));
            assert!(CloseHandle(&mut ctx, created));
        },
    );
}
