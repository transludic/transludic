//! GetConsoleCP / GetConsoleOutputCP of a process with no console, under strict mode. Twenty games
//! import GetConsoleCP (the CRT probes it); with no console it returns 0 with
//! ERROR_INVALID_HANDLE, as on Windows and Wine, and THESEUS_STRICT must not stop the program
//! there: the faked! mark is a soft "differs" one.
// Expected values: Wine's dlls/kernel32/tests/console.c 6104 (a child without a console:
// GetConsoleCP() == 0) and dlls/kernelbase/console.c GetConsoleCP/GetConsoleOutputCP (0 when
// console_ioctl on the NULL ConsoleHandle fails; its default case is STATUS_INVALID_HANDLE,
// ERROR_INVALID_HANDLE); Microsoft's GetConsoleCP docs (zero on failure).
use super::*;
use crate::test_util::{context, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;

#[test]
fn console_cp_without_console_is_soft_under_strict() {
    in_own_process(
        concat!(
            module_path!(),
            "::console_cp_without_console_is_soft_under_strict"
        ),
        || {
            // SAFETY: this child process runs only this test, on one thread, before any read.
            // (envvar::set_var clears the other spelling, UTSUSHI_STRICT, which is read first.)
            unsafe { envvar::set_var("THESEUS_STRICT", "1") };
            assert!(crate::faked::strict());
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            set_last_error(0);
            assert_eq!(GetConsoleCP(&mut ctx), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(0);
            assert_eq!(GetConsoleOutputCP(&mut ctx), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, _, what, _)| *kind == "differs"
                        && what.starts_with("GetConsoleCP/GetConsoleOutputCP"))
            );
        },
    );
}
