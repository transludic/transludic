//! Tests for cross-process named event ownership/auto-reset single-consume (C2) and non-blocking
//! SetEvent/ResetEvent/PulseEvent when a linked peer is unresponsive (C33).

#[cfg(unix)]
mod unix_tests {
    use super::super::*;
    use crate::test_util::{context, in_own_process};

    fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
        for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
            ctx.memory.write::<u8>(addr + i as u32, b);
        }
        addr
    }

    /// C2: A single SetEvent on a cross-process named auto-reset event must be consumed by at most
    /// ONE waiter across all processes (both when Owner signals and Client consumes, and when
    /// Client signals and consumes before Owner checks).
    #[test]
    fn cross_process_auto_reset_event_consumed_once() {
        if std::env::var_os("WINAPI_TEST_C2_CHILD").is_some() {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            xproc::serve_parent(&mut ctx);
            let n_auto = put_cstr(&mut ctx, 0x2000, "c2_auto_evt");
            let n_ready = put_cstr(&mut ctx, 0x2040, "c2_ready_evt");
            let n_ack1 = put_cstr(&mut ctx, 0x2080, "c2_ack1_evt");
            let n_go2 = put_cstr(&mut ctx, 0x20c0, "c2_go2_evt");
            let n_ack2 = put_cstr(&mut ctx, 0x2100, "c2_ack2_evt");

            let auto_ev = crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_auto));
            let ready = crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_ready));
            let ack1 = crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_ack1));
            let go2 = crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_go2));
            let ack2 = crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_ack2));
            assert!(!auto_ev.is_null());
            assert!(!ready.is_null());
            assert!(!ack1.is_null());
            assert!(!go2.is_null());
            assert!(!ack2.is_null());

            // Tell parent we opened all events, then consume parent's single signal.
            assert!(SetEvent(&mut ctx, ready));
            assert_eq!(WaitForSingleObject(&mut ctx, auto_ev, 5000), 0);
            // A second immediate poll on child must time out (signal was auto-reset).
            assert_eq!(WaitForSingleObject(&mut ctx, auto_ev, 0), WAIT_TIMEOUT);
            assert!(SetEvent(&mut ctx, ack1));

            // Phase 2: wait for parent to finish checking, then child signals and consumes itself.
            assert_eq!(WaitForSingleObject(&mut ctx, go2, 5000), 0);
            assert!(SetEvent(&mut ctx, auto_ev));
            assert_eq!(WaitForSingleObject(&mut ctx, auto_ev, 5000), 0);
            assert!(SetEvent(&mut ctx, ack2));
            std::process::exit(0);
        }

        in_own_process(
            concat!(
                module_path!(),
                "::cross_process_auto_reset_event_consumed_once"
            ),
            || {
                let mut ctx = context();
                init_state(0x40_0000, 0..0);
                let dir =
                    std::env::temp_dir().join(format!("winapi-xprocc2-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("child.exe"), b"MZ").unwrap();
                std::env::set_current_dir(&dir).unwrap();

                child::set_spawner(|_exe| {
                    let exe = std::env::current_exe().ok()?;
                    let mut cmd = std::process::Command::new(exe);
                    cmd.arg("--exact")
                        .arg("kernel32::tests_xproc_event_sync::unix_tests::cross_process_auto_reset_event_consumed_once")
                        .arg("--nocapture")
                        .env("WINAPI_TEST_C2_CHILD", "1");
                    Some(cmd)
                });

                let mk = |ctx: &mut runtime::Context, addr: u32, name: &str, manual: bool| {
                    let p = put_cstr(ctx, addr, name);
                    let h =
                        CreateEventA(ctx, crate::Ptr::new(0), manual, false, crate::Ptr::new(p));
                    assert!(!h.is_null());
                    h
                };
                let auto_ev = mk(&mut ctx, 0x2000, "c2_auto_evt", false);
                let ready = mk(&mut ctx, 0x2040, "c2_ready_evt", true);
                let ack1 = mk(&mut ctx, 0x2080, "c2_ack1_evt", true);
                let go2 = mk(&mut ctx, 0x20c0, "c2_go2_evt", true);
                let ack2 = mk(&mut ctx, 0x2100, "c2_ack2_evt", true);

                let cmdline = put_cstr(&mut ctx, 0x2200, "child.exe");
                let pi = 0x3000;
                assert!(CreateProcessA(
                    &mut ctx, 0, cmdline, 0, 0, false, 0, 0, 0, 0, pi
                ));
                let hproc = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi));
                let hthr = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi + 4));

                assert_eq!(WaitForSingleObject(&mut ctx, ready, 5000), 0);
                // Phase 1: Owner signals auto-reset event once; child consumes it.
                assert!(SetEvent(&mut ctx, auto_ev));
                assert_eq!(WaitForSingleObject(&mut ctx, ack1, 5000), 0);
                // Parent MUST NOT also observe the already-consumed signal!
                assert_eq!(
                    WaitForSingleObject(&mut ctx, auto_ev, 0),
                    WAIT_TIMEOUT,
                    "Owner must not consume an auto-reset signal already taken by Client"
                );

                // Phase 2: Child signals and consumes it itself; parent must see WAIT_TIMEOUT.
                assert!(SetEvent(&mut ctx, go2));
                assert_eq!(WaitForSingleObject(&mut ctx, ack2, 5000), 0);
                assert_eq!(
                    WaitForSingleObject(&mut ctx, auto_ev, 0),
                    WAIT_TIMEOUT,
                    "Owner must not consume an auto-reset signal already taken by Client in phase 2"
                );

                assert_eq!(WaitForSingleObject(&mut ctx, hproc, 5000), 0);
                for h in [hthr, hproc, auto_ev, ready, ack1, go2, ack2] {
                    assert!(CloseHandle(&mut ctx, h));
                }
                let _ = std::fs::remove_dir_all(&dir);
            },
        );
    }

    /// C33: SetEvent / ResetEvent / PulseEvent on both unshared and shared named events must not
    /// stall waiting for replies when a linked peer process is frozen (SIGSTOP).
    #[test]
    fn named_event_ops_do_not_stall_on_stopped_peer() {
        if std::env::var_os("WINAPI_TEST_C33_CHILD").is_some() {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            xproc::serve_parent(&mut ctx);
            let n_shared = put_cstr(&mut ctx, 0x2000, "c33_shared_evt");
            let shared =
                crate::HANDLE::from_raw(OpenEventA(&mut ctx, 0x001f_0003, false, n_shared));
            assert!(!shared.is_null());
            std::fs::write("child.pid", std::process::id().to_string()).unwrap();
            assert!(SetEvent(&mut ctx, shared));
            // Stay alive until parent terminates us or exits.
            xproc::wait_for_parent_exit();
        }

        in_own_process(
            concat!(
                module_path!(),
                "::named_event_ops_do_not_stall_on_stopped_peer"
            ),
            || {
                let mut ctx = context();
                init_state(0x40_0000, 0..0);
                let dir =
                    std::env::temp_dir().join(format!("winapi-xprocc33-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("child.exe"), b"MZ").unwrap();
                std::env::set_current_dir(&dir).unwrap();

                child::set_spawner(|_exe| {
                    let exe = std::env::current_exe().ok()?;
                    let mut cmd = std::process::Command::new(exe);
                    cmd.arg("--exact")
                        .arg("kernel32::tests_xproc_event_sync::unix_tests::named_event_ops_do_not_stall_on_stopped_peer")
                        .arg("--nocapture")
                        .env("WINAPI_TEST_C33_CHILD", "1");
                    Some(cmd)
                });

                let p_shared = put_cstr(&mut ctx, 0x2000, "c33_shared_evt");
                let shared_ev = CreateEventA(
                    &mut ctx,
                    crate::Ptr::new(0),
                    true,
                    false,
                    crate::Ptr::new(p_shared),
                );
                assert!(!shared_ev.is_null());

                let p_local = put_cstr(&mut ctx, 0x2040, "c33_unshared_evt");
                let local_ev = CreateEventA(
                    &mut ctx,
                    crate::Ptr::new(0),
                    false,
                    false,
                    crate::Ptr::new(p_local),
                );
                assert!(!local_ev.is_null());

                let cmdline = put_cstr(&mut ctx, 0x2200, "child.exe");
                let pi = 0x3000;
                assert!(CreateProcessA(
                    &mut ctx, 0, cmdline, 0, 0, false, 0, 0, 0, 0, pi
                ));
                let hproc = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi));
                let hthr = crate::HANDLE::from_raw(ctx.memory.read::<u32>(pi + 4));

                // Wait until child has written its host PID, attached, and signaled the shared event.
                assert_eq!(WaitForSingleObject(&mut ctx, shared_ev, 5000), 0);
                let child_pid: libc::pid_t = std::fs::read_to_string(dir.join("child.pid"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();

                // Freeze the child and wait until the kernel reports it stopped so its xproc
                // reader thread genuinely cannot reply to any request.
                let mut status: libc::c_int = 0;
                unsafe {
                    assert_eq!(libc::kill(child_pid, libc::SIGSTOP), 0);
                    assert_eq!(
                        libc::waitpid(child_pid, &mut status, libc::WUNTRACED),
                        child_pid
                    );
                }

                let t0 = std::time::Instant::now();
                assert!(SetEvent(&mut ctx, local_ev));
                assert!(ResetEvent(&mut ctx, local_ev));
                assert!(PulseEvent(&mut ctx, local_ev));
                assert!(SetEvent(&mut ctx, shared_ev));
                assert!(ResetEvent(&mut ctx, shared_ev));
                assert!(PulseEvent(&mut ctx, shared_ev));
                let elapsed = t0.elapsed();

                // Resume and terminate child before asserting so we never leak a stopped process.
                unsafe {
                    libc::kill(child_pid, libc::SIGCONT);
                }
                assert!(TerminateProcess(&mut ctx, hproc.to_raw(), 0));
                assert_eq!(WaitForSingleObject(&mut ctx, hproc, 5000), 0);
                for h in [hthr, hproc, shared_ev, local_ev] {
                    assert!(CloseHandle(&mut ctx, h));
                }
                let _ = std::fs::remove_dir_all(&dir);

                assert!(
                    elapsed < std::time::Duration::from_millis(200),
                    "SetEvent/ResetEvent/PulseEvent stalled {elapsed:?} on a stopped peer"
                );
            },
        );
    }
}
