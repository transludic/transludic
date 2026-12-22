//! GenerateConsoleCtrlEvent and the handlers SetConsoleCtrlHandler keeps. Expected values from
//! Wine's dlls/kernel32/tests/console.c (testCtrlHandler 759-797: a handler returning TRUE takes
//! the event; with ConsoleFlags bit 0 set no handler is called but the call is still TRUE;
//! test_FreeConsole 4773-4775: no console is FALSE, ERROR_INVALID_HANDLE) and
//! dlls/kernelbase/console.c (CtrlRoutine: newest handler first, until one returns TRUE;
//! default_ctrl_handler: RtlExitUserProcess(STATUS_CONTROL_C_EXIT); an event other than Ctrl+C
//! or Ctrl+Break: FALSE, last error untouched), and Microsoft's SetConsoleCtrlHandler page
//! (learn.microsoft.com/windows/console/setconsolectrlhandler, Remarks: handlers are called "on
//! a last-registered, first-called basis until one of the handlers returns TRUE"; NULL, TRUE
//! ignores Ctrl+C; "CTRL+BREAK is always treated as a signal"). Every test that can reach the
//! default handler runs in a process of its own: it ends that process.

use super::*;
use crate::kernel32;
use crate::test_util::{CALLBACK_1, CALLBACK_A, ON_CALLBACK, context_with, in_own_process};

/// A process with a PEB (ConsoleHandle, ConsoleFlags) and a console.
fn setup() -> Context {
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    assert!(kernel32::AllocConsole(&mut ctx));
    ctx
}

static CALLS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// CALLBACK_1 records its event and returns `answers[n]` on its n-th call (TRUE past the end).
fn install_handler(answers: &'static [u32]) {
    CALLS.lock().unwrap().clear();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let mut calls = CALLS.lock().unwrap();
            ctx.cpu.regs.eax = answers.get(calls.len()).copied().unwrap_or(1);
            calls.push(a[0]);
        }))
    });
}

fn calls() -> Vec<u32> {
    CALLS.lock().unwrap().clone()
}

static CALLED: std::sync::Mutex<Vec<(u32, u32)>> = std::sync::Mutex::new(Vec::new());

/// Two distinct handlers: CALLBACK_1 and CALLBACK_A each record (their address, the event) and
/// return `answer(address)`. CALLBACK_A pops five arguments and a handler gets one, so its
/// closure first lowers esp by the four it isn't passed: the call returns where it started.
fn install_two(answer: fn(u32) -> u32) {
    CALLED.lock().unwrap().clear();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            if addr == CALLBACK_A {
                ctx.cpu.regs.esp -= 16;
            }
            ctx.cpu.regs.eax = answer(addr);
            CALLED.lock().unwrap().push((addr, a[0]));
        }))
    });
}

fn called() -> Vec<(u32, u32)> {
    CALLED.lock().unwrap().clone()
}

fn faked_seen(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(_, _, w, n)| n > 0 && w.contains(what))
}

/// testCtrlHandler, with the order and the stop at TRUE from CtrlRoutine.
#[test]
fn ctrl_event_reaches_handlers() {
    in_own_process(
        concat!(module_path!(), "::ctrl_event_reaches_handlers"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Two distinct handlers, CALLBACK_1 then CALLBACK_A: the newest, CALLBACK_A, is
            // called first, and its TRUE stops the list there.
            assert!(kernel32::SetConsoleCtrlHandler(ctx, CALLBACK_1, true));
            assert!(faked_seen(
                "only GenerateConsoleCtrlEvent reaches the handler"
            ));
            assert!(kernel32::SetConsoleCtrlHandler(ctx, CALLBACK_A, true));
            install_two(|_| 1);
            assert!(GenerateConsoleCtrlEvent(ctx, 0, 0));
            assert_eq!(called(), [(CALLBACK_A, 0)], "the newest only");
            // The newest says FALSE: the older one is called next.
            install_two(|addr| u32::from(addr == CALLBACK_1));
            assert!(GenerateConsoleCtrlEvent(ctx, 1, 0));
            assert_eq!(called(), [(CALLBACK_A, 1), (CALLBACK_1, 1)], "newest first");
            assert!(faked_seen("handlers run on the calling thread"));
            assert!(faked_seen("raises no DBG_CONTROL_C"));
            assert!(kernel32::SetConsoleCtrlHandler(ctx, CALLBACK_A, false));

            // The handler added twice is two entries: the newest says FALSE, the next TRUE.
            install_handler(&[0, 1]);
            assert!(kernel32::SetConsoleCtrlHandler(ctx, CALLBACK_1, true));
            assert!(GenerateConsoleCtrlEvent(ctx, 0, 0));
            assert_eq!(
                calls(),
                [0, 0],
                "both entries, newest first, stopped at TRUE"
            );
            assert!(kernel32::SetConsoleCtrlHandler(ctx, CALLBACK_1, false));

            // Ctrl+Break, to this process's own group: the first handler takes it.
            install_handler(&[1]);
            let pid = kernel32::GetCurrentProcessId(ctx);
            assert!(GenerateConsoleCtrlEvent(ctx, 1, pid));
            assert_eq!(calls(), [1]);

            // Another process's group: TRUE, and no handler here runs.
            install_handler(&[1]);
            assert!(GenerateConsoleCtrlEvent(ctx, 0, pid.wrapping_add(4)));
            assert!(calls().is_empty());
            assert!(faked_seen("a group other than 0 or this process"));

            // Not Ctrl+C or Ctrl+Break: FALSE, the last error left alone.
            kernel32::set_last_error(0xdead_beef);
            assert!(!GenerateConsoleCtrlEvent(ctx, 2, 0));
            assert_eq!(kernel32::GetLastError(ctx), 0xdead_beef);
            assert!(calls().is_empty());

            // Ctrl+C ignored (SetConsoleCtrlHandler(NULL, TRUE)): TRUE, no handler called, and
            // the process goes on (no default handler).
            install_handler(&[1]);
            assert!(kernel32::SetConsoleCtrlHandler(ctx, 0, true));
            assert!(GenerateConsoleCtrlEvent(ctx, 0, 0));
            assert!(calls().is_empty());
            assert!(!faked_seen(
                "Ctrl+Break reaches the handlers while Ctrl+C is ignored"
            ));
            // Ctrl+Break isn't ignored (Microsoft: "CTRL+BREAK is always treated as a signal";
            // Wine's CtrlRoutine would drop it): the handler gets it.
            assert!(GenerateConsoleCtrlEvent(ctx, 1, 0));
            assert_eq!(calls(), [1]);
            assert!(faked_seen(
                "Ctrl+Break reaches the handlers while Ctrl+C is ignored"
            ));
            assert!(kernel32::SetConsoleCtrlHandler(ctx, 0, false));
            install_handler(&[1]);

            // Without a console: FALSE, ERROR_INVALID_HANDLE.
            assert!(kernel32::FreeConsole(ctx));
            assert!(!GenerateConsoleCtrlEvent(ctx, 0, 0));
            assert_eq!(kernel32::GetLastError(ctx), 6);
            assert!(calls().is_empty());
        },
    );
}

/// No handler takes the event: the default handler ends the process with
/// STATUS_CONTROL_C_EXIT (0xC000013A; a Linux exit status keeps its low byte, 0x3a).
#[test]
fn default_handler_ends_process() {
    let test = concat!(module_path!(), "::default_handler_ends_process");
    let Some((out, _)) = crate::test_util::own_process_timed(test, None, || {
        let mut ctx = setup();
        install_handler(&[0]);
        assert!(kernel32::SetConsoleCtrlHandler(&mut ctx, CALLBACK_1, true));
        GenerateConsoleCtrlEvent(&mut ctx, 1, 0);
        // Reached only if the process didn't end.
        std::process::exit(0);
    }) else {
        return;
    };
    assert_eq!(
        out.status.code(),
        Some(0x3a),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
