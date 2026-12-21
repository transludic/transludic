//! Console review fixes of 2026-12-18 (traces/review-kernel32-2026-12-18.md): GetConsoleMode on
//! a GUI process's standard handle under strict mode (issue 2254), SetConsoleCtrlHandler's
//! handler list and ConsoleFlags (2247), FlushFileBuffers on non-file handles (2250).
// Expected values: Wine's dlls/kernel32/tests/console.c (Windows' results): testCtrlHandler
// 761-792, test_FlushConsoleInputBuffer 2685-2705, test_FreeConsole 5253-5262 (a handle that is
// no console's: ERROR_INVALID_HANDLE).
use super::*;
use crate::test_util::{context, context_with, in_own_process};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const STD_OUTPUT_HANDLE: u32 = 0xffff_fff5;
const STD_INPUT_HANDLE: u32 = 0xffff_fff6;

/// The CRT's _write probes GetConsoleMode(stdout) on every printf of a GUI program (GetFileType
/// says FILE_TYPE_CHAR). Without a console that is FALSE, ERROR_INVALID_HANDLE, as on Windows,
/// and under THESEUS_STRICT it must not stop the program: the faked! mark is a soft one.
#[test]
fn gui_get_console_mode_is_soft_under_strict() {
    in_own_process(
        concat!(
            module_path!(),
            "::gui_get_console_mode_is_soft_under_strict"
        ),
        || {
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe { std::env::set_var("THESEUS_STRICT", "1") };
            assert!(crate::faked::strict());
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
            ctx.memory.write::<u32>(0x2000, 0x1234);
            set_last_error(0);
            assert!(!GetConsoleMode(&mut ctx, out, 0x2000));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0x1234, "mode untouched");
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, _, what, _)| *kind == "differs"
                        && what.starts_with("console call on a standard handle"))
            );
        },
    );
}

/// console.c testCtrlHandler: removing a handler that isn't there fails with
/// ERROR_INVALID_PARAMETER, adding one succeeds and removing it then succeeds once; NULL
/// turns Ctrl+C handling off (`add`) and on, bit 0 of ProcessParameters->ConsoleFlags.
#[test]
fn ctrl_handler_list_and_console_flags() {
    in_own_process(
        concat!(module_path!(), "::ctrl_handler_list_and_console_flags"),
        || {
            // The process's TEB, PEB and ProcessParameters, as tests_cmdline_peb's: page 0
            // taken first, so they have nonzero addresses.
            let mut ctx = context_with(0x800_0000);
            init_state(0, 0..0);
            mappings().alloc("test: page 0".into(), 0x1000);
            lock().init_process(&mut ctx);
            let mch = 0x0040_1000;
            set_last_error(0);
            assert!(!SetConsoleCtrlHandler(&mut ctx, mch, false)); // 761
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER); // 762
            assert!(SetConsoleCtrlHandler(&mut ctx, mch, true)); // 763

            let flags = super::process::console_flags_addr(&ctx).expect("ProcessParameters");
            assert!(SetConsoleCtrlHandler(&mut ctx, 0, false)); // 775
            assert_eq!(ctx.memory.read::<u32>(flags) & 1, 0); // 776
            assert!(SetConsoleCtrlHandler(&mut ctx, 0, true)); // 780
            assert_eq!(ctx.memory.read::<u32>(flags) & 1, 1); // 781
            assert!(SetConsoleCtrlHandler(&mut ctx, 0, false));
            assert_eq!(ctx.memory.read::<u32>(flags) & 1, 0);

            assert!(SetConsoleCtrlHandler(&mut ctx, mch, false)); // 790
            set_last_error(0);
            assert!(!SetConsoleCtrlHandler(&mut ctx, mch, false)); // 791
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER); // 792
        },
    );
}

/// console.c test_FlushConsoleInputBuffer 2685-2705: FlushFileBuffers on the console's input
/// drops its pending records; on its screen buffer it fails with ERROR_INVALID_HANDLE, as on a
/// handle that is nothing.
#[test]
fn flush_file_buffers_on_console_handles() {
    in_own_process(
        concat!(module_path!(), "::flush_file_buffers_on_console_handles"),
        || {
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe { std::env::set_var("THESEUS_STRICT", "0") };
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(AllocConsole(&mut ctx));
            let input = GetStdHandle(&mut ctx, STD_INPUT_HANDLE);
            let output = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
            // One KEY_EVENT record (20 bytes), key down, 'a'.
            let rec = 0x2000;
            for i in 0..20 {
                ctx.memory.write::<u8>(rec + i, 0);
            }
            ctx.memory.write::<u16>(rec, 1); // KEY_EVENT
            ctx.memory.write::<u32>(rec + 4, 1); // bKeyDown
            ctx.memory.write::<u16>(rec + 8, 1); // wRepeatCount
            ctx.memory.write::<u16>(rec + 14, u16::from(b'a'));
            assert!(WriteConsoleInputW(&mut ctx, input, rec, 1, 0x2100));
            assert!(GetNumberOfConsoleInputEvents(&mut ctx, input, 0x2104));
            assert_eq!(ctx.memory.read::<u32>(0x2104), 1);

            assert!(FlushFileBuffers(&mut ctx, crate::HANDLE::from_raw(input))); // 2692-2693
            assert!(GetNumberOfConsoleInputEvents(&mut ctx, input, 0x2104));
            assert_eq!(ctx.memory.read::<u32>(0x2104), 0); // 2697

            set_last_error(0);
            assert!(!FlushFileBuffers(&mut ctx, crate::HANDLE::from_raw(output))); // 2703
            assert_eq!(last_error(), ERROR_INVALID_HANDLE); // 2704
            set_last_error(0);
            assert!(!FlushFileBuffers(
                &mut ctx,
                crate::HANDLE::from_raw(0x1234_5678)
            ));
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        },
    );
}

/// FlushFileBuffers on an anonymous pipe: the write end flushes (TRUE; Wine's tests pipe.c
/// 2861-2862 flush a pipe the writer holds); the read end hasn't FILE_WRITE_DATA or
/// FILE_APPEND_DATA access, so it fails with ERROR_ACCESS_DENIED (Wine: dlls/ntdll/unix/file.c
/// NtFlushBuffersFileEx, server_get_unix_fd(FILE_WRITE_DATA, then FILE_APPEND_DATA)).
#[test]
fn flush_file_buffers_on_pipe_ends() {
    in_own_process(
        concat!(module_path!(), "::flush_file_buffers_on_pipe_ends"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(CreatePipe(&mut ctx, 0x3000, 0x3004, 0, 0));
            let r = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x3000));
            let w = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x3004));
            set_last_error(0xdead_beef);
            assert!(!FlushFileBuffers(&mut ctx, r));
            assert_eq!(last_error(), 5); // ERROR_ACCESS_DENIED
            assert!(FlushFileBuffers(&mut ctx, w));
        },
    );
}

/// The handler list is the process's: a new process (init_state) has none of the old one's, so
/// removing a handler it never added fails (console.c 791-792: ERROR_INVALID_PARAMETER).
#[test]
fn ctrl_handlers_go_with_the_process() {
    in_own_process(
        concat!(module_path!(), "::ctrl_handlers_go_with_the_process"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let mch = 0x0040_1000;
            assert!(SetConsoleCtrlHandler(&mut ctx, mch, true));
            init_state(0x40_0000, 0..0);
            set_last_error(0);
            assert!(!SetConsoleCtrlHandler(&mut ctx, mch, false));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        },
    );
}

/// SetConsoleCtrlHandler(NULL) with no ProcessParameters to keep the flag in (no TEB here) is
/// still TRUE, and says so in the faked registry (Wine always has them: console.c 1504-1505).
#[test]
fn ctrl_handler_null_without_process_parameters_is_faked() {
    in_own_process(
        concat!(
            module_path!(),
            "::ctrl_handler_null_without_process_parameters_is_faked"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(SetConsoleCtrlHandler(&mut ctx, 0, true));
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "kernel32"
                        && what.contains("SetConsoleCtrlHandler(NULL) before")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}
