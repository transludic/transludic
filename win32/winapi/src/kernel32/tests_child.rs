//! Child processes (issue 1459, child.rs): CreateProcess through a registered spawner, waits on
//! the process and thread handles, exit codes, TerminateProcess, what the child is given.
//! Children run a shell script or the test binary's vm_child. The latter stays alive
//! until TerminateProcess or the parent disappears. Even a freeze longer than a minute
//! can't end it before the running-child checks (issue 2385). Liveness waits use
//! INFINITE, leaving hang detection to in_own_process. The timeout checks stay finite.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const WAIT_TIMEOUT: u32 = 0x102;
const STILL_ACTIVE: u32 = 259;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// CreateProcessA(NULL, `cmdline`) with a PROCESS_INFORMATION at 0x3000: (hProcess, hThread,
/// pid, tid), or None with the last error.
fn create(ctx: &mut runtime::Context, cmdline: &str) -> Option<(u32, u32, u32, u32)> {
    put_a(ctx, 0x2000, cmdline);
    for i in 0..4 {
        ctx.memory.write::<u32>(0x3000 + 4 * i, 0xdead_beef);
    }
    CreateProcessA(ctx, 0, 0x2000, 0, 0, false, 0, 0, 0, 0, 0x3000).then(|| {
        let r = |i: u32| ctx.memory.read::<u32>(0x3000 + 4 * i);
        (r(0), r(1), r(2), r(3))
    })
}

fn exit_code(ctx: &mut runtime::Context, h: u32) -> u32 {
    ctx.memory.write::<u32>(0x3100, 0xdead_beef);
    assert!(GetExitCodeProcess(ctx, h, 0x3100));
    ctx.memory.read::<u32>(0x3100)
}

/// sh running `script`, whatever program was asked for.
fn sh(script: &'static str) -> Spawner {
    static SCRIPT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    let _ = SCRIPT.set(script);
    |_exe| {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", SCRIPT.get()?]);
        Some(cmd)
    }
}

/// A started process: its handles wait until it exits, then report its exit code; the thread
/// handle too; GetProcessId gives the id CreateProcess stored. The child gets the command line
/// and the current directory.
#[test]
fn child_exits_with_its_code() {
    in_own_process(
        concat!(module_path!(), "::child_exits_with_its_code"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-exit");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(sh(
                r#"[ "$THESEUS_CMDLINE" = "prog.exe a  b" ] && [ "$THESEUS_CWD" = 'C:\' ] && exit 7; exit 9"#,
            ));
            let (hp, ht, pid, tid) = create(&mut ctx, "prog.exe a  b").expect("started");
            assert_ne!(hp, ht);
            assert_ne!(pid, GetCurrentProcessId(&mut ctx));
            assert_ne!(pid, tid);
            assert_eq!(GetProcessId(&mut ctx, hp), pid);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 7);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(ht), 0),
                0
            );
            assert!(GetExitCodeThread(
                &mut ctx,
                crate::HANDLE::from_raw(ht),
                Ptr::new(0x3104)
            ));
            assert_eq!(ctx.memory.read::<u32>(0x3104), 7);
            // A process handle isn't a thread's, nor the reverse.
            ctx.memory.write::<u32>(0x3100, 0);
            assert!(!GetExitCodeProcess(&mut ctx, ht, 0x3100));
            assert_eq!(last_error(), 6);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(hp)));
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(ht)));
            assert!(!GetExitCodeProcess(&mut ctx, hp, 0x3100));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A running child is STILL_ACTIVE and its wait times out; TerminateProcess ends it with the
/// code given, which the wait and GetExitCodeProcess then see.
#[test]
fn terminate_a_running_child() {
    in_own_process(
        concat!(module_path!(), "::terminate_a_running_child"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-term");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(super::tests_child_vm::vm_child_spawner);
            let (hp, ht, _, _) = create(&mut ctx, "prog").expect("started");
            assert_eq!(exit_code(&mut ctx, hp), STILL_ACTIVE);
            let handles = [hp, ht];
            for (i, h) in handles.iter().enumerate() {
                ctx.memory.write::<u32>(0x3200 + 4 * i as u32, *h);
            }
            assert_eq!(
                WaitForMultipleObjects(&mut ctx, 2, Ptr::new(0x3200), false, 50),
                WAIT_TIMEOUT
            );
            assert!(TerminateProcess(&mut ctx, hp, 3));
            assert_eq!(
                WaitForMultipleObjects(&mut ctx, 2, Ptr::new(0x3200), true, u32::MAX),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 3);
            // Not a process: ERROR_INVALID_HANDLE.
            assert!(!TerminateProcess(&mut ctx, 0, 1));
            assert_eq!(last_error(), 6);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// SuspendThread and ResumeThread take a child's thread handle and return its previous suspend
/// count, as Windows does (Wine's sync.c test_apc_deadlock: Suspend gives 0, Resume 1); Resume at
/// 0 gives 0; the process handle isn't a thread (ERROR_INVALID_HANDLE); an ended child's thread
/// can't be suspended (ERROR_ACCESS_DENIED, Wine: server/thread.c).
#[test]
fn suspend_a_childs_thread() {
    in_own_process(concat!(module_path!(), "::suspend_a_childs_thread"), || {
        let dir = super::test_tmpdir::fresh_dir("winapi-k32child-suspend");
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
        set_spawner(super::tests_child_vm::vm_child_spawner);
        let (hp, ht, _, _) = create(&mut ctx, "prog").expect("started");
        let t = crate::HANDLE::from_raw(ht);
        assert_eq!(SuspendThread(&mut ctx, t), 0);
        assert_eq!(SuspendThread(&mut ctx, t), 1);
        assert_eq!(ResumeThread(&mut ctx, t), 2);
        assert_eq!(ResumeThread(&mut ctx, t), 1);
        assert_eq!(ResumeThread(&mut ctx, t), 0);
        // The process handle isn't a thread.
        assert_eq!(
            SuspendThread(&mut ctx, crate::HANDLE::from_raw(hp)),
            u32::MAX
        );
        assert_eq!(last_error(), 6);
        // MAXIMUM_SUSPEND_COUNT (127): the next one fails with -1 (Wine: server/thread.c
        // suspend_thread, kernelbase/thread.c SuspendThread), the count stays.
        for i in 0..127 {
            assert_eq!(SuspendThread(&mut ctx, t), i);
        }
        assert_eq!(SuspendThread(&mut ctx, t), u32::MAX);
        assert_eq!(last_error(), 156); // ERROR_SIGNAL_REFUSED (STATUS_SUSPEND_COUNT_EXCEEDED)
        assert_eq!(ResumeThread(&mut ctx, t), 127);
        assert!(TerminateProcess(&mut ctx, hp, 3));
        assert_eq!(WaitForSingleObject(&mut ctx, t, u32::MAX), 0);
        assert_eq!(SuspendThread(&mut ctx, t), u32::MAX);
        assert_eq!(last_error(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// A CREATE_SUSPENDED child's first thread starts at suspend count 1: the first ResumeThread
/// returns 1, the next 0 (Wine: dlls/kernel32/tests/process.c test_SuspendFlag 1517).
#[test]
fn create_suspended_starts_at_count_one() {
    in_own_process(
        concat!(module_path!(), "::create_suspended_starts_at_count_one"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-suspflag");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(super::tests_child_vm::vm_child_spawner);
            put_a(&mut ctx, 0x2000, "prog");
            const CREATE_SUSPENDED: u32 = 0x4;
            assert!(CreateProcessA(
                &mut ctx,
                0,
                0x2000,
                0,
                0,
                false,
                CREATE_SUSPENDED,
                0,
                0,
                0,
                0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            let t = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x3004));
            assert_eq!(ResumeThread(&mut ctx, t), 1);
            assert_eq!(ResumeThread(&mut ctx, t), 0);
            assert!(TerminateProcess(&mut ctx, hp, 0));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// CreateProcessA(NULL, "prog") with CREATE_SUSPENDED: (hProcess, hThread).
fn create_suspended(ctx: &mut runtime::Context) -> (u32, u32) {
    put_a(ctx, 0x2000, "prog");
    const CREATE_SUSPENDED: u32 = 0x4;
    assert!(CreateProcessA(
        ctx,
        0,
        0x2000,
        0,
        0,
        false,
        CREATE_SUSPENDED,
        0,
        0,
        0,
        0x3000
    ));
    (
        ctx.memory.read::<u32>(0x3000),
        ctx.memory.read::<u32>(0x3004),
    )
}

/// A CREATE_SUSPENDED child runs nothing until ResumeThread brings its count to 0: then it
/// runs, its handles signal when it exits and it has its own exit code (Windows: the process
/// is created with its first thread suspended; Wine: dlls/kernel32/tests/process.c
/// test_SuspendFlag, resume then wait then GetExitCodeProcess).
#[test]
fn create_suspended_runs_nothing_until_resumed() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_suspended_runs_nothing_until_resumed"
        ),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-suspran");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(sh("touch started.mark; exit 5"));
            let (hp, ht) = create_suspended(&mut ctx);
            // spawn_linked installs the channel before returning. A live shell
            // still has it, and one that has already run leaves the marker.
            assert!(!super::xproc::linked(), "the suspended child started");
            assert!(
                !dir.join("started.mark").exists(),
                "ran before ResumeThread"
            );
            assert_eq!(exit_code(&mut ctx, hp), STILL_ACTIVE);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 50),
                WAIT_TIMEOUT
            );
            assert_eq!(ResumeThread(&mut ctx, crate::HANDLE::from_raw(ht)), 1);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 5);
            assert!(dir.join("started.mark").exists());
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// TerminateProcess of a CREATE_SUSPENDED child that was never resumed: it never runs, its
/// handles are signalled and its exit code is the one given; a later ResumeThread starts
/// nothing.
#[test]
fn terminate_a_suspended_child() {
    in_own_process(
        concat!(module_path!(), "::terminate_a_suspended_child"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-suspterm");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(sh("touch started.mark; exit 5"));
            let (hp, ht) = create_suspended(&mut ctx);
            assert!(TerminateProcess(&mut ctx, hp, 3));
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(ht), 0),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 3);
            let _ = ResumeThread(&mut ctx, crate::HANDLE::from_raw(ht));
            assert!(!super::xproc::linked(), "a terminated child started");
            assert!(!dir.join("started.mark").exists(), "a terminated child ran");
            assert_eq!(exit_code(&mut ctx, hp), 3);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A program that isn't there (nor this program's own name) is ERROR_FILE_NOT_FOUND, and nothing
/// is started; so is any program on a host with no spawner. The child's environment is the
/// parent's, with what the program set or deleted; lpEnvironment replaces it.
#[test]
fn missing_programs_and_environment() {
    in_own_process(
        concat!(module_path!(), "::missing_programs_and_environment"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32child-env");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            assert!(create(&mut ctx, "prog.exe").is_none());
            assert_eq!(last_error(), 2);
            set_spawner(sh(
                r#"[ "$THESEUS_ENV_K32CHILD_A" = one ] && [ -z "${THESEUS_ENV_K32CHILD_GONE+x}" ] && [ -z "${THESEUS_ENV_K32CHILD_B+x}" ] && exit 0; [ "$THESEUS_ENV_K32CHILD_B" = two ] && [ -z "${THESEUS_ENV_K32CHILD_A+x}" ] && exit 4; exit 9"#,
            ));
            assert!(create(&mut ctx, "nope.exe x").is_none());
            assert_eq!(last_error(), 2);
            // SAFETY: this test's own process, before any child starts.
            unsafe { std::env::set_var("THESEUS_ENV_K32CHILD_GONE", "x") };
            put_a(&mut ctx, 0x2400, "K32CHILD_A");
            put_a(&mut ctx, 0x2440, "one");
            put_a(&mut ctx, 0x2480, "K32CHILD_GONE");
            assert!(SetEnvironmentVariableA(
                &mut ctx,
                Ptr::new(0x2400),
                Ptr::new(0x2440)
            ));
            assert!(SetEnvironmentVariableA(
                &mut ctx,
                Ptr::new(0x2480),
                Ptr::new(0)
            ));
            let (hp, ..) = create(&mut ctx, "\"prog.exe\"").expect("started");
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 0);
            // lpEnvironment: "K32CHILD_B=two\0\0".
            let block = b"K32CHILD_B=two\0\0";
            for (i, &b) in block.iter().enumerate() {
                ctx.memory.write::<u8>(0x2800 + i as u32, b);
            }
            put_a(&mut ctx, 0x2000, "prog.exe");
            assert!(CreateProcessA(
                &mut ctx, 0, 0x2000, 0, 0, false, 0, 0x2800, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
            assert_eq!(exit_code(&mut ctx, hp), 4);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The program a command line names: quoted, the first word, or a longer run of words naming a
/// file that exists.
#[test]
fn app_name_from_the_command_line() {
    let none = |_: &str| false;
    assert_eq!(super::child::app_name("a.exe b c", &none), "a.exe");
    assert_eq!(
        super::child::app_name("  \"my prog.exe\" b", &none),
        "my prog.exe"
    );
    let spaced = |n: &str| n == "C:\\Program Files\\x";
    assert_eq!(
        super::child::app_name("C:\\Program Files\\x -y", &spaced),
        "C:\\Program Files\\x"
    );
    assert_eq!(super::child::app_name("solo", &none), "solo");
    assert_eq!(
        super::child::parse_environment(
            &"=C:=C:\\d\0A=1\0B=x=y\0".encode_utf16().collect::<Vec<_>>()
        ),
        [
            ("=C:".to_string(), "C:\\d".to_string()),
            ("A".to_string(), "1".to_string()),
            ("B".to_string(), "x=y".to_string())
        ]
    );
}

/// DEBUG_PROCESS and DEBUG_ONLY_THIS_PROCESS: the child starts without a debugger attached (no
/// WaitForDebugEvent events), logged as a faked! difference (review of k32proc-fixes d667bd1d).
#[test]
fn debug_flags_are_logged() {
    in_own_process(concat!(module_path!(), "::debug_flags_are_logged"), || {
        let dir = super::test_tmpdir::fresh_dir("winapi-k32child-debug");
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
        set_spawner(sh("exit 0"));
        for flag in [0x1, 0x2] {
            put_a(&mut ctx, 0x2000, "prog.exe");
            assert!(CreateProcessA(
                &mut ctx, 0, 0x2000, 0, 0, false, flag, 0, 0, 0, 0x3000
            ));
            let hp = ctx.memory.read::<u32>(0x3000);
            assert_eq!(
                WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), u32::MAX),
                0
            );
        }
        let snap = crate::faked::snapshot();
        assert!(
            snap.iter()
                .any(|s| s.2.contains("DEBUG_PROCESS") && s.2.contains("start and exit")),
            "{snap:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    });
}
