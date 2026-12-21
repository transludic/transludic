//! SetConsoleCP / SetConsoleOutputCP take every code page Windows has, including those this
//! build's IsValidCodePage has no table for (console_cp.rs WINDOWS_CODE_PAGES, a soft mark), and
//! set the last error on every FALSE. Expected values from Wine's tests:
//! dlls/kernel32/tests/console.c 834 (SetConsoleOutputCP(866)) and 984 (SetConsoleOutputCP(1251)
//! succeeds), dlls/kernel32/tests/process.c 1677 (code page 0: FALSE), console.c 4748
//! (without a console: ERROR_INVALID_HANDLE); Wine: dlls/kernelbase/locale.c IsValidCodePage
//! (no table: FALSE) and programs/conhost/conhost.c IOCTL_CONDRV_SET_INPUT_INFO.

use super::*;
use crate::test_util::{context, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn soft_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(kind, _, w, _)| *kind == "differs" && w.starts_with(what))
}

/// Cyrillic, Japanese and Russian OEM code pages are kept and read back, with the soft mark;
/// code pages Windows doesn't have are FALSE with ERROR_INVALID_PARAMETER.
#[test]
fn windows_code_pages_without_a_table_are_kept() {
    in_own_process(
        concat!(
            module_path!(),
            "::windows_code_pages_without_a_table_are_kept"
        ),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            assert!(AllocConsole(&mut ctx));
            assert!(!IsValidCodePage(&mut ctx, 1251), "the case under test");
            assert!(SetConsoleOutputCP(&mut ctx, 1251));
            assert_eq!(GetConsoleOutputCP(&mut ctx), 1251);
            assert!(SetConsoleCP(&mut ctx, 932));
            assert_eq!(GetConsoleCP(&mut ctx), 932);
            assert!(SetConsoleOutputCP(&mut ctx, 866));
            assert_eq!(GetConsoleOutputCP(&mut ctx), 866);
            assert!(soft_hit(
                "SetConsoleCP/SetConsoleOutputCP of a code page Windows has"
            ));
            for cp in [0, 1, 3, 12345, 65002] {
                set_last_error(0xdead_beef);
                assert!(!SetConsoleCP(&mut ctx, cp), "{cp}");
                assert_eq!(last_error(), ERROR_INVALID_PARAMETER, "{cp}");
                set_last_error(0xdead_beef);
                assert!(!SetConsoleOutputCP(&mut ctx, cp), "{cp}");
                assert_eq!(last_error(), ERROR_INVALID_PARAMETER, "{cp}");
            }
            assert_eq!(GetConsoleCP(&mut ctx), 932, "unchanged by a refused one");
            assert_eq!(
                GetConsoleOutputCP(&mut ctx),
                866,
                "unchanged by a refused one"
            );
            assert!(FreeConsole(&mut ctx));
            // Without a console the handle fails first, whatever the code page.
            for cp in [12345, 1251, 437] {
                set_last_error(0xdead_beef);
                assert!(!SetConsoleCP(&mut ctx, cp), "{cp}");
                assert_eq!(last_error(), ERROR_INVALID_HANDLE, "{cp}");
                set_last_error(0xdead_beef);
                assert!(!SetConsoleOutputCP(&mut ctx, cp), "{cp}");
                assert_eq!(last_error(), ERROR_INVALID_HANDLE, "{cp}");
            }
        },
    );
}
