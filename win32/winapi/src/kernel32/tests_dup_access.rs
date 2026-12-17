//! DuplicateHandle without DUPLICATE_SAME_ACCESS grants dwDesiredAccess, generic rights mapped
//! through the object type's mapping (issue 1654). Expected values: Microsoft's DuplicateHandle
//! documentation ("dwDesiredAccess: the access requested for the new handle ... ignored if
//! dwOptions specifies DUPLICATE_SAME_ACCESS"; in-process duplicates may ask for more than the
//! source has), the mutex's WaitForSingleObject needing SYNCHRONIZE and ReleaseSemaphore's
//! SEMAPHORE_MODIFY_STATE, as Wine's sync.c test_mutex 319-323 checks for OpenMutex.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const ME: u32 = 0xffff_ffff; // GetCurrentProcess()
const DUP_AT: u32 = 0x2100;
const ERROR_ACCESS_DENIED: u32 = 5;
const WAIT_FAILED: u32 = 0xffff_ffff;
const GENERIC_READ: u32 = 0x8000_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const SEMAPHORE_MODIFY_STATE: u32 = 0x0002;

fn dup(ctx: &mut runtime::Context, h: HANDLE, access: u32, options: u32) -> HANDLE {
    assert!(DuplicateHandle(
        ctx,
        ME,
        h.to_raw(),
        ME,
        DUP_AT,
        access,
        false,
        options
    ));
    HANDLE::from_raw(ctx.memory.read::<u32>(DUP_AT))
}

#[test]
fn duplicate_handle_grants_the_requested_access() {
    in_own_process(
        concat!(
            module_path!(),
            "::duplicate_handle_grants_the_requested_access"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);

            // A mutex duplicated with GENERIC_READ only (no SYNCHRONIZE) can't wait.
            let m = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(0));
            assert!(!m.is_null());
            let read = dup(&mut ctx, m, GENERIC_READ, 0);
            set_last_error(0xdead_beef);
            assert_eq!(WaitForSingleObject(&mut ctx, read, 0), WAIT_FAILED);
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            // SYNCHRONIZE alone waits (and owns it: the creator's release works too).
            let sync = dup(&mut ctx, read, SYNCHRONIZE, 0);
            assert_eq!(WaitForSingleObject(&mut ctx, sync, 0), 0);
            assert!(ReleaseMutex(&mut ctx, m));
            // DUPLICATE_SAME_ACCESS keeps the source's access whatever is asked.
            let same = dup(&mut ctx, read, SYNCHRONIZE, 2);
            assert_eq!(WaitForSingleObject(&mut ctx, same, 0), WAIT_FAILED);
            for h in [read, sync, same, m] {
                assert!(CloseHandle(&mut ctx, h));
            }

            // A semaphore duplicated with SYNCHRONIZE can wait but not release; one with
            // SEMAPHORE_MODIFY_STATE releases.
            let s = CreateSemaphoreA(&mut ctx, Ptr::new(0), 1, 2, Ptr::new(0));
            assert!(!s.is_null());
            let wait_only = dup(&mut ctx, s, SYNCHRONIZE, 0);
            assert_eq!(WaitForSingleObject(&mut ctx, wait_only, 0), 0);
            set_last_error(0xdead_beef);
            assert!(!ReleaseSemaphore(&mut ctx, wait_only, 1, Ptr::new(0)));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            let modify = dup(&mut ctx, wait_only, SEMAPHORE_MODIFY_STATE, 0);
            assert!(ReleaseSemaphore(&mut ctx, modify, 1, Ptr::new(0)));
            for h in [wait_only, modify, s] {
                assert!(CloseHandle(&mut ctx, h));
            }
        },
    );
}
