//! SetHandleInformation (it was missing: Wine's process.c test_DuplicateHandle 2569-2637 and
//! test_StdHandleInheritance called a soft stub that failed with error 120). Expected values:
//! Wine's dlls/kernel32/tests/process.c 2569-2570, 2578-2579, 2620-2637 and dlls/ntdll/tests/
//! info.c 896-898, 947-948 (setting and clearing HANDLE_FLAG_INHERIT and
//! HANDLE_FLAG_PROTECT_FROM_CLOSE on an open file or event: TRUE); server/handle.c
//! set_handle_flags with dlls/ntdll/unix/file.c NtSetInformationObject (which always asks to
//! set both flags): a magic pseudo-handle is STATUS_ACCESS_DENIED, ERROR_ACCESS_DENIED; a
//! handle that names nothing is STATUS_INVALID_HANDLE, ERROR_INVALID_HANDLE.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const INHERIT: u32 = 1;
const PROTECT: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;

#[test]
fn set_handle_information_on_an_open_handle() {
    in_own_process(
        concat!(module_path!(), "::set_handle_information_on_an_open_handle"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let e = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0));
            assert!(!e.is_null());
            let e = e.to_raw();
            // info.c 896-898; process.c 2620-2622.
            assert!(SetHandleInformation(
                &mut ctx,
                e,
                INHERIT | PROTECT,
                INHERIT | PROTECT
            ));
            // process.c 2569-2570, 2578-2579: one flag at a time.
            assert!(SetHandleInformation(&mut ctx, e, PROTECT, PROTECT));
            assert!(SetHandleInformation(&mut ctx, e, PROTECT, 0));
            // process.c 2636-2637: both cleared.
            assert!(SetHandleInformation(&mut ctx, e, INHERIT | PROTECT, 0));
            // The standard handles are open too (process.c 3440-3442 protects hstd[0..1]).
            let stdin = GetStdHandle(&mut ctx, STD_INPUT_HANDLE);
            assert!(SetHandleInformation(&mut ctx, stdin, PROTECT, PROTECT));
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(e)));
        },
    );
}

#[test]
fn set_handle_information_refuses_magic_and_bad_handles() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_handle_information_refuses_magic_and_bad_handles"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // set_handle_flags: "we can retrieve but not set info for magic handles".
            for magic in [
                0xffff_ffffu32,
                0xffff_fffe,
                0xffff_fffc,
                0xffff_fffb,
                0xffff_fffa,
                0x7fff_ffff,
            ] {
                for mask in [INHERIT, PROTECT, INHERIT | PROTECT] {
                    set_last_error(0xdead_beef);
                    assert!(
                        !SetHandleInformation(&mut ctx, magic, mask, 0),
                        "{magic:#x}"
                    );
                    assert_eq!(last_error(), ERROR_ACCESS_DENIED, "{magic:#x}");
                }
            }
            // A closed handle, one never handed out, and NULL.
            let e = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0));
            assert!(CloseHandle(&mut ctx, e));
            for bad in [e.to_raw(), 0x7777, 0] {
                set_last_error(0xdead_beef);
                assert!(
                    !SetHandleInformation(&mut ctx, bad, PROTECT, PROTECT),
                    "{bad:#x}"
                );
                assert_eq!(last_error(), ERROR_INVALID_HANDLE, "{bad:#x}");
            }
        },
    );
}
