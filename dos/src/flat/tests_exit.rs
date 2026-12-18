//! flat::exit's end of a web run (issue 2184): the exit is reported, then the run stops
//! without a panic.

use std::sync::atomic::Ordering;

/// What the test's `stop` unwinds with.
struct Stopped(i32);

fn stop(code: i32) -> ! {
    std::panic::resume_unwind(Box::new(Stopped(code)))
}

#[test]
fn web_exit_reports_then_stops_with_the_code() {
    crate::ENDED.store(false, Ordering::Relaxed);
    let r = std::panic::catch_unwind(|| super::end_web_run(1, stop));
    let payload = r.err().expect("end_web_run returned");
    let code = payload.downcast_ref::<Stopped>().map(|s| s.0);
    assert_eq!(code, Some(1));
    // Reported before it stopped: a later panic or trap is no new failure.
    assert!(crate::ENDED.load(Ordering::Relaxed));
}

#[test]
fn web_exit_is_no_panic() {
    // The wasm path stops through end_web_run with std::process::exit, never a panic! whose
    // "panicked at dos/src/flat/mod.rs" line reads as a crash.
    let src = include_str!("mod.rs");
    let exit_fn = src
        .split("pub fn exit(code: u8) -> ! {")
        .nth(1)
        .and_then(|s| s.split("\n}\n").next())
        .unwrap_or_default();
    assert!(
        exit_fn.contains("end_web_run(code, std::process::exit)"),
        "{exit_fn}"
    );
    assert!(!src.contains(concat!("panic!(\"program ", "exited")));
}
