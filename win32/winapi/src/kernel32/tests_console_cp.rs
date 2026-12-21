//! The console's code pages (console_cp.rs): GetConsoleCP / GetConsoleOutputCP read what
//! SetConsoleCP / SetConsoleOutputCP set. Expected values from Wine's tests:
//! dlls/kernel32/tests/console.c 4736-4752 (no console: 0 and FALSE, ERROR_INVALID_HANDLE),
//! dlls/kernel32/tests/process.c 1673-1687 (code page 0: ERROR_INVALID_PARAMETER) and 535-539
//! (SetConsoleCP(1252) and SetConsoleOutputCP(1252) succeed on a console), and conhost's start
//! (programs/conhost/conhost.c main: input_cp = output_cp = GetOEMCP()).

use super::*;
use crate::test_util::{context, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

#[test]
fn console_cp_without_a_console_is_invalid_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::console_cp_without_a_console_is_invalid_handle"
        ),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            set_last_error(0xdead_beef);
            assert_eq!(GetConsoleCP(&mut ctx), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(0xdead_beef);
            assert_eq!(GetConsoleOutputCP(&mut ctx), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            let oem = GetOEMCP(&mut ctx);
            set_last_error(0xdead_beef);
            assert!(!SetConsoleCP(&mut ctx, oem));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            set_last_error(0xdead_beef);
            assert!(!SetConsoleOutputCP(&mut ctx, oem));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

#[test]
fn set_console_cp_is_read_back() {
    in_own_process(
        concat!(module_path!(), "::set_console_cp_is_read_back"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert!(AllocConsole(&mut ctx));
            let oem = GetOEMCP(&mut ctx);
            assert_eq!(GetConsoleCP(&mut ctx), oem);
            assert_eq!(GetConsoleOutputCP(&mut ctx), oem);
            // An invalid code page: FALSE, ERROR_INVALID_PARAMETER, unchanged.
            set_last_error(0xdead_beef);
            assert!(!SetConsoleCP(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            set_last_error(0xdead_beef);
            assert!(!SetConsoleOutputCP(&mut ctx, 0));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(GetConsoleCP(&mut ctx), oem);
            // Each is its own: the input one doesn't move the output one.
            assert!(SetConsoleCP(&mut ctx, 1252));
            assert_eq!(GetConsoleCP(&mut ctx), 1252);
            assert_eq!(GetConsoleOutputCP(&mut ctx), oem);
            assert!(SetConsoleOutputCP(&mut ctx, 1252));
            assert_eq!(GetConsoleOutputCP(&mut ctx), 1252);
            // A new console starts again from the OEM code page.
            assert!(FreeConsole(&mut ctx));
            assert!(AllocConsole(&mut ctx));
            assert_eq!(GetConsoleCP(&mut ctx), oem);
            assert_eq!(GetConsoleOutputCP(&mut ctx), oem);
            assert!(FreeConsole(&mut ctx));
        },
    );
}
