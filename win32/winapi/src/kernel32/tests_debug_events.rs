//! WaitForDebugEvent / ContinueDebugEvent for a child started with DEBUG_PROCESS: the loop
//! kernel32's process.c test_DebuggingFlag (1561-1577) runs, which waits for
//! EXIT_PROCESS_DEBUG_EVENT after CREATE_PROCESS_DEBUG_EVENT came first.
// Expected values: Wine dlls/kernel32/tests/process.c test_DebuggingFlag (first event
// CREATE_PROCESS_DEBUG_EVENT, the loop ends at EXIT_PROCESS_DEBUG_EVENT), debugger.c 465-466
// (a wait with nothing to report: FALSE, ERROR_SEM_TIMEOUT); dlls/kernelbase/debug.c
// ContinueDebugEvent over server/debugger.c (a bad continue status or an unknown id:
// STATUS_INVALID_PARAMETER; no debug object: STATUS_INVALID_HANDLE); winbase.h DEBUG_EVENT layout.

use super::*;
use crate::test_util::{context, in_own_process};

const CREATE_PROCESS_DEBUG_EVENT: u32 = 3;
const EXIT_PROCESS_DEBUG_EVENT: u32 = 5;
const DBG_CONTINUE: u32 = 0x0001_0002;
const DEBUG_PROCESS: u32 = 1;
const EV: u32 = 0x4000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn sh(script: &'static str) -> Spawner {
    static SCRIPT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    let _ = SCRIPT.set(script);
    |_exe| {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", SCRIPT.get()?]);
        Some(cmd)
    }
}

/// A child script that runs until TerminateProcess with no timer, however long the test job is
/// frozen: it blocks reading a FIFO whose only writer is the File returned, this process's
/// descriptor (O_CLOEXEC, so no child inherits it; keep it alive for the test). `exec`, so
/// TerminateProcess ends the reader itself; if a failed assert ends this process first, the
/// reader sees EOF and exits, and nothing is left holding the child's output pipe.
fn held_fifo(dir: &std::path::Path) -> (String, std::fs::File) {
    let fifo = dir.join("hold");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    // Read-write: an open for writing alone blocks until a reader opens the FIFO.
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&fifo)
        .unwrap();
    (format!("exec cat '{}'", fifo.display()), f)
}

/// A PE32 header with ImageBase 0x5000_0000 and nothing else.
fn tiny_pe() -> Vec<u8> {
    let put = |d: &mut Vec<u8>, at: usize, bytes: &[u8]| {
        for (slot, &b) in d.iter_mut().skip(at).zip(bytes) {
            *slot = b;
        }
    };
    let mut d = vec![0u8; 0x200];
    put(&mut d, 0, b"MZ");
    put(&mut d, 0x3c, &0x40u32.to_le_bytes());
    put(&mut d, 0x40, b"PE\0\0");
    // FileHeader.SizeOfOptionalHeader; OptionalHeader.Magic (PE32) and ImageBase.
    put(&mut d, 0x44 + 16, &0xe0u16.to_le_bytes());
    put(&mut d, 0x58, &0x10bu16.to_le_bytes());
    put(&mut d, 0x58 + 28, &0x5000_0000u32.to_le_bytes());
    d
}

/// (process handle, thread handle, pid, tid) of a DEBUG_PROCESS child of prog.exe.
fn start(ctx: &mut runtime::Context) -> (u32, u32, u32, u32) {
    put_a(ctx, 0x2000, "prog.exe");
    assert!(CreateProcessA(
        ctx,
        0,
        0x2000,
        0,
        0,
        false,
        DEBUG_PROCESS,
        0,
        0,
        0,
        0x3000
    ));
    let r = |i: u32| ctx.memory.read::<u32>(0x3000 + 4 * i);
    (r(0), r(1), r(2), r(3))
}

fn ev(ctx: &runtime::Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(EV + 4 * i)
}

/// The debugger loop: CREATE_PROCESS_DEBUG_EVENT (the child's ids, its exe's ImageBase, process
/// and thread handles), then EXIT_PROCESS_DEBUG_EVENT with its exit code; each continued.
#[test]
fn create_then_exit_events() {
    in_own_process(concat!(module_path!(), "::create_then_exit_events"), || {
        let dir = super::test_tmpdir::fresh_dir("winapi-k32dbg-events");
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        std::fs::write(dir.join("prog.exe"), tiny_pe()).unwrap();
        set_spawner(sh("exit 7"));
        let (hp, _ht, pid, tid) = start(&mut ctx);

        assert!(WaitForDebugEvent(&mut ctx, EV, u32::MAX));
        assert_eq!(ev(&ctx, 0), CREATE_PROCESS_DEBUG_EVENT);
        assert_eq!((ev(&ctx, 1), ev(&ctx, 2)), (pid, tid));
        assert_eq!(ev(&ctx, 6), 0x5000_0000, "lpBaseOfImage");
        let (dhp, dht) = (ev(&ctx, 4), ev(&ctx, 5));
        assert!(dhp != 0 && dht != 0 && dhp != hp && dhp != dht);
        assert_eq!(GetProcessId(&mut ctx, dhp), pid);
        assert!(ContinueDebugEvent(&mut ctx, pid, tid, DBG_CONTINUE));

        assert!(WaitForDebugEvent(&mut ctx, EV, u32::MAX));
        assert_eq!(ev(&ctx, 0), EXIT_PROCESS_DEBUG_EVENT);
        assert_eq!((ev(&ctx, 1), ev(&ctx, 2), ev(&ctx, 3)), (pid, tid, 7));
        assert!(ContinueDebugEvent(&mut ctx, pid, tid, DBG_CONTINUE));
        // Continuing the exit closed the handles the debugger was given.
        assert!(!CloseHandle(&mut ctx, crate::HANDLE::from_raw(dhp)));

        // The debug object stays: nothing more to report is a timeout.
        set_last_error(0xdead_beef);
        assert!(!WaitForDebugEvent(&mut ctx, EV, 10));
        assert_eq!(GetLastError(&mut ctx), 121);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// A wait shorter than the child's life: FALSE, ERROR_SEM_TIMEOUT (debugger.c 465-466); the
/// exit still comes after TerminateProcess.
#[test]
fn wait_times_out_while_running() {
    in_own_process(
        concat!(module_path!(), "::wait_times_out_while_running"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32dbg-timeout");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            let (script, _hold) = held_fifo(&dir);
            set_spawner(sh(Box::leak(script.into_boxed_str())));
            let (hp, _ht, pid, tid) = start(&mut ctx);
            assert!(WaitForDebugEvent(&mut ctx, EV, 0));
            assert_eq!(ev(&ctx, 0), CREATE_PROCESS_DEBUG_EVENT);
            assert!(ContinueDebugEvent(&mut ctx, pid, tid, DBG_CONTINUE));
            // The timeout is what this checks: the child can't exit by itself, so the wait
            // runs out however long the job is frozen.
            set_last_error(0xdead_beef);
            assert!(!WaitForDebugEvent(&mut ctx, EV, 50));
            assert_eq!(GetLastError(&mut ctx), 121);
            assert!(TerminateProcess(&mut ctx, hp, 3));
            // A liveness wait: no budget (a real hang is in_own_process's watchdog's).
            assert!(WaitForDebugEvent(&mut ctx, EV, u32::MAX));
            assert_eq!((ev(&ctx, 0), ev(&ctx, 3)), (EXIT_PROCESS_DEBUG_EVENT, 3));
            assert!(ContinueDebugEvent(&mut ctx, pid, tid, DBG_CONTINUE));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// No debuggee ever: no debug object (ERROR_INVALID_HANDLE), without blocking even on
/// INFINITE; a bad continue status or unknown ids: ERROR_INVALID_PARAMETER.
#[test]
fn errors_without_a_debuggee() {
    in_own_process(
        concat!(module_path!(), "::errors_without_a_debuggee"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            set_last_error(0xdead_beef);
            assert!(!WaitForDebugEvent(&mut ctx, EV, u32::MAX));
            assert_eq!(GetLastError(&mut ctx), 6);
            set_last_error(0xdead_beef);
            assert!(!ContinueDebugEvent(&mut ctx, 0x200, 0x204, DBG_CONTINUE));
            assert_eq!(GetLastError(&mut ctx), 6);
            set_last_error(0xdead_beef);
            assert!(!ContinueDebugEvent(&mut ctx, 0x200, 0x204, 0x1234));
            assert_eq!(GetLastError(&mut ctx), 87);

            let dir = super::test_tmpdir::fresh_dir("winapi-k32dbg-errors");
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(sh("exit 0"));
            let (_hp, _ht, pid, tid) = start(&mut ctx);
            set_last_error(0xdead_beef);
            assert!(!ContinueDebugEvent(
                &mut ctx,
                pid.wrapping_add(8),
                tid,
                DBG_CONTINUE
            ));
            assert_eq!(GetLastError(&mut ctx), 87);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The wait covers every running debuggee, through references of its own: a second child's exit
/// is reported while the first still runs, and closing the hProcess the debugger was given
/// doesn't end the wait early (before, it waited on the first debuggee's hProcess alone: the
/// second exit went unseen until the timeout, and once that handle was closed every wait failed
/// at once). Windows waits on the debug object, which reports any debuggee's events.
#[test]
fn wait_covers_all_debuggees_whatever_handles_are_closed() {
    in_own_process(
        concat!(
            module_path!(),
            "::wait_covers_all_debuggees_whatever_handles_are_closed"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32dbg-two");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            // The first child runs until TerminateProcess below (held_fifo: no timer); the
            // second exits (5) a moment after it starts.
            let marker = dir.join("first-started");
            let (hold, _hold) = held_fifo(&dir);
            let script = format!(
                "if [ -e '{m}' ]; then sleep 0.3; exit 5; else touch '{m}'; {hold}; fi",
                m = marker.display()
            );
            set_spawner(sh(Box::leak(script.into_boxed_str())));
            let (hp1, _ht1, pid1, tid1) = start(&mut ctx);
            while !marker.exists() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let (_hp2, _ht2, pid2, tid2) = start(&mut ctx);
            let mut debugger_hp = vec![];
            for _ in 0..2 {
                assert!(WaitForDebugEvent(&mut ctx, EV, 0));
                assert_eq!(ev(&ctx, 0), CREATE_PROCESS_DEBUG_EVENT);
                let (pid, tid) = (ev(&ctx, 1), ev(&ctx, 2));
                debugger_hp.push((pid, ev(&ctx, 4)));
                assert!(ContinueDebugEvent(&mut ctx, pid, tid, DBG_CONTINUE));
            }
            // One wait with no budget, and the first child must still be running when it
            // returns. The first child can't exit before TerminateProcess, so this has no
            // wall-clock bound (it was `< 5 s`, then the 120 s of a `sleep 120`): a test job can
            // be frozen for minutes (tools/quiet.sh froze dxbulk.slice, where buildq runs the
            // gates), which failed it with the wait correct (issue 2352). A wait on the first
            // debuggee alone (the bug) never returns: in_own_process's watchdog (300 s) ends it.
            assert!(WaitForDebugEvent(&mut ctx, EV, u32::MAX));
            let still_running = WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp1), 0);
            assert_eq!(still_running, 0x102); // WAIT_TIMEOUT
            assert_eq!(
                (ev(&ctx, 0), ev(&ctx, 1), ev(&ctx, 3)),
                (EXIT_PROCESS_DEBUG_EVENT, pid2, 5)
            );
            assert!(ContinueDebugEvent(&mut ctx, pid2, tid2, DBG_CONTINUE));

            // The debugger closes the first child's hProcess: a wait still runs its course.
            let (_, dhp1) = debugger_hp
                .iter()
                .copied()
                .find(|&(p, _)| p == pid1)
                .unwrap();
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(dhp1)));
            // The timeout is what this checks (the first child can't exit by itself).
            set_last_error(0xdead_beef);
            assert!(!WaitForDebugEvent(&mut ctx, EV, 50));
            assert_eq!(GetLastError(&mut ctx), 121);
            assert!(TerminateProcess(&mut ctx, hp1, 9));
            assert!(WaitForDebugEvent(&mut ctx, EV, u32::MAX));
            assert_eq!(
                (ev(&ctx, 0), ev(&ctx, 1), ev(&ctx, 3)),
                (EXIT_PROCESS_DEBUG_EVENT, pid1, 9)
            );
            assert!(ContinueDebugEvent(&mut ctx, pid1, tid1, DBG_CONTINUE));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// DebugActiveProcess of this process: FALSE, ERROR_ACCESS_DENIED (Wine's loader.c
/// 3490-3492); another process: FALSE (attaching isn't supported here), ERROR_NOT_SUPPORTED.
#[test]
fn debug_active_process_fails() {
    in_own_process(
        concat!(module_path!(), "::debug_active_process_fails"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let me = GetCurrentProcessId(&mut ctx);
            set_last_error(0xdead_beef);
            assert!(!DebugActiveProcess(&mut ctx, me));
            assert_eq!(GetLastError(&mut ctx), 5);
            assert!(!DebugActiveProcess(&mut ctx, me.wrapping_add(0x40)));
            assert_eq!(GetLastError(&mut ctx), 50);
        },
    );
}
