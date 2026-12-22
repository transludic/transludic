// provenance-file: wine-informed dlls/kernelbase/console.c (GenerateConsoleCtrlEvent, CtrlRoutine)
//! Console control events: GenerateConsoleCtrlEvent delivers Ctrl+C or Ctrl+Break to this
//! process's handlers (SetConsoleCtrlHandler's list, extra.rs), newest first, until one returns
//! TRUE; past the last, the default handler ends the process.
//!
//! Wine: dlls/kernelbase/console.c GenerateConsoleCtrlEvent (IOCTL_CONDRV_CTRL_EVENT on the
//! PEB's ConsoleHandle; conhost then starts CtrlRoutine in each process of the group) and
//! CtrlRoutine (DBG_CONTROL_C first for Ctrl+C; nothing while ConsoleFlags bit 0 is set; the
//! handlers; default_ctrl_handler at the list's end: RtlExitUserProcess(STATUS_CONTROL_C_EXIT)).
//!
//! ConsoleFlags bit 0 (SetConsoleCtrlHandler(NULL, TRUE)) ignores Ctrl+C only, as Microsoft
//! documents: "CTRL+BREAK is always treated as a signal" (learn.microsoft.com/windows/console/
//! setconsolectrlhandler, Remarks; and ctrl-c-and-ctrl-break-signals). Wine's CtrlRoutine drops
//! Ctrl+Break too; Microsoft comes first.
//!
//! Divergences, each reported through faked! when it shows:
//! - the handlers run on the calling thread before GenerateConsoleCtrlEvent returns (Windows
//!   and Wine run CtrlRoutine on a new thread of each process);
//! - only this process gets the event: a group id other than 0 or this process's id reaches
//!   no process;
//! - Ctrl+C's DBG_CONTROL_C isn't raised first (no debugger here: as if none caught it);
//! - Ctrl+Break reaches the handlers while Ctrl+C is ignored (Microsoft's documented behaviour;
//!   Wine's differs).

use runtime::Context;

/// wincon.h.
const CTRL_C_EVENT: u32 = 0;
const CTRL_BREAK_EVENT: u32 = 1;
/// ntstatus.h: the default handler's exit code for Ctrl+C and Ctrl+Break.
const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;
const ERROR_INVALID_HANDLE: u32 = 6;

/// Whether the process has a console: the PEB's ConsoleHandle (what Wine's ioctl goes to), or,
/// before the PEB exists, the console itself.
fn has_console(ctx: &Context) -> bool {
    match super::process::console_handle_addr(ctx) {
        Some(at) => ctx.memory.read::<u32>(at) != 0,
        None => super::console::exists(),
    }
}

/// CtrlRoutine's body for `event`.
// Wine: dlls/kernelbase/console.c CtrlRoutine and default_ctrl_handler
fn ctrl_routine(ctx: &mut Context, event: u32) {
    let ignore_flag = super::process::console_flags_addr(ctx)
        .is_some_and(|at| ctx.memory.read::<u32>(at) & 1 != 0);
    // Microsoft: SetConsoleCtrlHandler(NULL, TRUE) "causes the calling process to ignore CTRL+C
    // signals"; "CTRL+BREAK is always treated as a signal" (learn.microsoft.com/windows/console/
    // setconsolectrlhandler, Remarks). Wine: CtrlRoutine returns for any event while
    // ConsoleFlags bit 0 is set.
    if ignore_flag {
        if event == CTRL_C_EVENT {
            return;
        }
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GenerateConsoleCtrlEvent: Ctrl+Break reaches the handlers while Ctrl+C is ignored, as Microsoft documents (Wine's CtrlRoutine drops it)"
        );
    }
    // Microsoft: a debugged process gets DBG_CONTROL_C for a Ctrl+C that isn't ignored (same
    // page); Wine raises it first.
    if event == CTRL_C_EVENT {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GenerateConsoleCtrlEvent: Ctrl+C raises no DBG_CONTROL_C first (no debugger catches it here)"
        );
    }
    // The newest first, as Wine's list (each add goes at its head) and Microsoft's "last-registered,
    // first-called basis until one of the handlers returns TRUE" (same page).
    for h in super::extra::ctrl_handlers().into_iter().rev() {
        let Some(f) = ctx.try_indirect32(h) else {
            crate::guest::bad_pointer("console control handler", h);
            continue;
        };
        if ctx.call_guest(f, &[event]) != 0 {
            return;
        }
    }
    log::warn!("console control event {event}: no handler took it; the process ends");
    let code = if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
        STATUS_CONTROL_C_EXIT
    } else {
        0
    };
    super::ExitProcess(ctx, code);
}

// provenance: wine-informed dlls/kernelbase/console.c GenerateConsoleCtrlEvent
/// GenerateConsoleCtrlEvent: Ctrl+C or Ctrl+Break to the process group `dwProcessGroupId` (0:
/// every process on the console). Another event is FALSE (last error untouched); no console is
/// FALSE with ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/console.c GenerateConsoleCtrlEvent; kernel32/tests/console.c
// testCtrlHandler (769, 787) and test_FreeConsole (4773-4775)
#[win32_derive::dllexport]
pub fn GenerateConsoleCtrlEvent(
    ctx: &mut Context,
    dwCtrlEvent: u32,
    dwProcessGroupId: u32,
) -> bool {
    if dwCtrlEvent != CTRL_C_EVENT && dwCtrlEvent != CTRL_BREAK_EVENT {
        log::error!(
            "GenerateConsoleCtrlEvent: invalid event {dwCtrlEvent} for group {dwProcessGroupId:#x}"
        );
        return false;
    }
    if !has_console(ctx) {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    if dwProcessGroupId != 0 && dwProcessGroupId != super::GetCurrentProcessId(ctx) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GenerateConsoleCtrlEvent: a group other than 0 or this process reaches no process (other processes' handlers aren't run)"
        );
        return true;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "GenerateConsoleCtrlEvent: the handlers run on the calling thread before it returns (Windows starts a new thread)"
    );
    ctrl_routine(ctx, dwCtrlEvent);
    true
}

#[cfg(test)]
#[path = "tests_console_ctrl.rs"]
mod tests_console_ctrl;
