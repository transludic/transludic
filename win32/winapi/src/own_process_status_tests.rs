//! An own-process test's failure says how its child ended and when (issue 2311: 35 children
//! went silent in a full run, no panic or watchdog line, and the message didn't say whether a
//! signal ended them).

use crate::test_util::{own_process_ending, own_process_result, own_process_timed};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::time::Duration;

/// The wait statuses the kernel reports: a signal by name (core dump noted), an exit by code.
#[test]
fn ending_names_signal_or_code() {
    // Raw wait statuses: the signal in the low 7 bits, 0x80 for a core dump, an exit code in
    // bits 8-15.
    let killed = ExitStatus::from_raw(libc::SIGKILL);
    assert_eq!(
        own_process_ending(&killed, false),
        "killed by signal 9 (SIGKILL)"
    );
    let segv_core = ExitStatus::from_raw(libc::SIGSEGV | 0x80);
    assert_eq!(
        own_process_ending(&segv_core, false),
        "killed by signal 11 (SIGSEGV, core dumped)"
    );
    let xcpu = ExitStatus::from_raw(libc::SIGXCPU);
    assert_eq!(
        own_process_ending(&xcpu, false),
        "killed by signal 24 (SIGXCPU)"
    );
    let code = ExitStatus::from_raw(101 << 8);
    assert_eq!(own_process_ending(&code, false), "exited with code 101");
    let clean = ExitStatus::from_raw(0);
    assert_eq!(
        own_process_ending(&clean, false),
        "exited 0 without \"1 passed\""
    );
}

/// A child a signal ends: the failure names the signal and the elapsed time.
#[test]
fn failure_names_the_signal() {
    let test = concat!(module_path!(), "::failure_names_the_signal");
    let Some((out, elapsed)) = own_process_timed(test, Some(30), || {
        // SAFETY: a signal to this (child) process only, at its default action (terminate).
        unsafe {
            libc::raise(libc::SIGTERM);
        }
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }) else {
        return;
    };
    let msg = own_process_result(test, &out, elapsed).expect_err("the child was signalled");
    let head = msg.lines().next().unwrap_or_default();
    assert!(
        head.starts_with(test) && head.contains("killed by signal 15 (SIGTERM) after "),
        "{msg}"
    );
    assert!(
        head.ends_with(&format!("after {:.1} s", elapsed.as_secs_f64())),
        "{msg}"
    );
}

/// A child that exits with a code: the failure gives it.
#[test]
fn failure_names_the_exit_code() {
    let test = concat!(module_path!(), "::failure_names_the_exit_code");
    let Some((out, elapsed)) = own_process_timed(test, Some(30), || std::process::exit(3)) else {
        return;
    };
    let msg = own_process_result(test, &out, elapsed).expect_err("the child exited 3");
    assert!(msg.contains(": exited with code 3 after "), "{msg}");
}

/// A child that hangs past its limit: the watchdog's abort, named, after at least the limit,
/// with the watchdog's line in the output.
#[test]
fn failure_names_the_timeout() {
    let test = concat!(module_path!(), "::failure_names_the_timeout");
    let Some((out, elapsed)) = own_process_timed(test, Some(1), || {
        // Only the watchdog thread may end it: no kernel timer, whose SIGALRM is 5 s behind it
        // and could win on a frozen or loaded host.
        // SAFETY: cancels this (child) process's alarm.
        unsafe {
            libc::alarm(0);
        }
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }) else {
        return;
    };
    let msg = own_process_result(test, &out, elapsed).expect_err("the child timed out");
    assert!(
        msg.contains(": killed by signal 6 (SIGABRT"),
        "the watchdog thread aborts: {msg}"
    );
    assert!(
        msg.contains("in_own_process: test still running after 1 s, aborting"),
        "{msg}"
    );
    assert!(elapsed >= Duration::from_secs(1), "{msg}");
    // Loose: gates run at the idle weight; the signal is the proof.
    assert!(elapsed < Duration::from_secs(120), "{msg}");
}
