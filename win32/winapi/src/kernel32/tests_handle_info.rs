//! GetHandleInformation (it was missing: Wine's process.c child, doChild, calls it on its
//! standard handles, and the missing import jumped to address 0, crashing every "process dump"
//! child). Expected values: Wine's process.c test_DuplicateHandle 2527-2530 (a handle made
//! without inheritance: TRUE, flags 0) and dlls/kernelbase/process.c GetHandleInformation (a
//! NULL flags pointer is allowed; a handle that names nothing: NtQueryObject's
//! STATUS_INVALID_HANDLE, ERROR_INVALID_HANDLE), as Microsoft documents GetHandleInformation.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const FLAGS_AT: u32 = 0x2100;
const ERROR_INVALID_HANDLE: u32 = 6;

#[test]
fn get_handle_information_of_open_and_bad_handles() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_handle_information_of_open_and_bad_handles"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);

            // An event made with no security attributes: not inheritable, not protected.
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert!(!e.is_null());
            ctx.memory.write::<u32>(FLAGS_AT, 0xdead_beef);
            set_last_error(0xdead_beef);
            assert!(GetHandleInformation(&mut ctx, e.to_raw(), FLAGS_AT));
            assert_eq!(ctx.memory.read::<u32>(FLAGS_AT), 0);
            assert_eq!(last_error(), 0xdead_beef);
            // lpdwFlags may be NULL.
            assert!(GetHandleInformation(&mut ctx, e.to_raw(), 0));
            // The calling thread's own handle is open too.
            let me = ctx.thread_handle;
            assert!(GetHandleInformation(&mut ctx, me, FLAGS_AT));

            // A closed handle, and one never handed out: FALSE, ERROR_INVALID_HANDLE.
            assert!(CloseHandle(&mut ctx, e));
            for bad in [e, HANDLE::from_raw(0x7777)] {
                ctx.memory.write::<u32>(FLAGS_AT, 0x1234);
                set_last_error(0xdead_beef);
                assert!(!GetHandleInformation(&mut ctx, bad.to_raw(), FLAGS_AT));
                assert_eq!(last_error(), ERROR_INVALID_HANDLE);
                assert_eq!(ctx.memory.read::<u32>(FLAGS_AT), 0x1234);
            }
        },
    );
}
