//! THESEUS_STALL_SECS (stall.rs, issue 2186): when the report is due, and what it says.

use crate::stall::{Watch, parse_secs, table};
use crate::trace::{LAST_CALL_SLOTS, note_call};

/// The value parses to seconds; 0, junk or no value is off.
#[test]
fn stall_secs_parse() {
    assert_eq!(parse_secs(Some("30")), Some(30));
    assert_eq!(parse_secs(Some(" 5 ")), Some(5));
    assert_eq!(parse_secs(Some("0")), None);
    assert_eq!(parse_secs(Some("x")), None);
    assert_eq!(parse_secs(None), None);
}

/// Ticks once a second from `from_ms` to `to_ms` (both included) with `frames` presented, as the
/// watch thread does; the (time, no-frame ms) of each report.
fn every_second(w: &mut Watch, frames: u64, from_ms: u64, to_ms: u64) -> Vec<(u64, u64)> {
    (from_ms..=to_ms)
        .step_by(1_000)
        .filter_map(|t| w.tick(frames, t, 30).map(|ms| (t, ms)))
        .collect()
}

/// No report before the first frame; the first `secs` after the last frame, then every `secs`
/// while none comes; a new frame ends the stall and the next one is timed from it.
#[test]
fn stall_due_after_secs_then_every_secs() {
    let mut w = Watch::default();
    // Start-up: nothing presented for minutes is no stall.
    assert_eq!(every_second(&mut w, 0, 1_000, 300_000), vec![]);
    assert_eq!(w.tick(5, 301_000, 30), None);
    assert_eq!(
        every_second(&mut w, 5, 302_000, 361_000),
        vec![(331_000, 30_000), (361_000, 60_000)]
    );
    // Frames again: the stall is over, the next is timed from the new frame.
    assert_eq!(w.tick(6, 362_000, 30), None);
    assert_eq!(
        every_second(&mut w, 6, 363_000, 392_000),
        vec![(392_000, 30_000)]
    );
}

/// Issue 2478: a 40 s gap between ticks is the process frozen (tools/quiet.sh froze the run's
/// cgroup for 39 s and the old watch reported "no frame for 49 s"), not 40 s without a frame.
#[test]
fn stall_not_counting_a_suspended_process() {
    let mut w = Watch::default();
    assert_eq!(w.tick(1, 0, 30), None);
    assert_eq!(w.tick(1, 1_000, 30), None);
    assert_eq!(w.tick(1, 2_000, 30), None);
    assert_eq!(w.tick(1, 42_000, 30), None);
    // Only the running time counts: 2 s before the freeze, 1 s after, then 27 s more.
    assert_eq!(
        every_second(&mut w, 1, 43_000, 70_000),
        vec![(69_000, 30_000)]
    );
    // A freeze in the middle of a reported stall delays the next report by the frozen time.
    assert_eq!(every_second(&mut w, 1, 71_000, 80_000), vec![]);
    assert_eq!(w.tick(1, 380_000, 30), None);
    assert_eq!(
        every_second(&mut w, 1, 381_000, 401_000),
        vec![(398_000, 60_000)]
    );
}

/// A real wedge still ticks every second, so it is reported after `secs`, freeze or not.
#[test]
fn stall_reports_a_wedge_ticking_every_second() {
    let mut w = Watch::default();
    assert_eq!(w.tick(1, 0, 30), None);
    assert_eq!(
        every_second(&mut w, 1, 1_000, 61_000),
        vec![(30_000, 30_000), (60_000, 60_000)]
    );
}

/// Each thread's line names its last call whole (natively LastCall::name holds only the low half
/// of the name's address), where it returns to, and the calls since the previous report.
#[test]
fn stall_table_names_each_threads_last_call() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stall_table_names_each_threads_last_call"),
        || {
            crate::trace::enable_last_calls();
            // A slot belongs to a host thread (as each guest thread runs on its own): thread 7
            // makes its calls on a second one, when told to.
            let (go, calls) = std::sync::mpsc::channel::<(&'static str, u32)>();
            let (done, made) = std::sync::mpsc::channel::<()>();
            let t7 = std::thread::spawn(move || {
                for (name, ret) in calls {
                    note_call(7, name, ret);
                    done.send(()).expect("the test waits");
                }
            });
            let call7 = |name, ret| {
                go.send((name, ret)).expect("thread 7 runs");
                made.recv().expect("thread 7 made the call");
            };
            note_call(1, "Sleep", 0x0040_1000);
            note_call(1, "WaitForSingleObject", 0x0040_2000);
            call7("EnterCriticalSection", 0x1001_5684);
            let mut prev = [0u32; LAST_CALL_SLOTS];
            let first = table(&mut prev, 0);
            assert!(
                first.contains("t1 WaitForSingleObject ret=0x402000 calls=2 (+2) running"),
                "{first}"
            );
            assert!(
                first.contains("t7 EnterCriticalSection ret=0x10015684 calls=1 (+1) running"),
                "{first}"
            );
            // Thread 7 goes on calling, thread 1 doesn't: only 7's count moves.
            call7("LeaveCriticalSection", 0x1001_5690);
            let second = table(&mut prev, 0);
            assert!(
                second.contains("t1 WaitForSingleObject ret=0x402000 calls=2 (+0)"),
                "{second}"
            );
            assert!(
                second.contains("t7 LeaveCriticalSection ret=0x10015690 calls=2 (+1)"),
                "{second}"
            );
            drop(go);
            t7.join().expect("thread 7 ends");
        },
    );
}

/// The report turns the call notes on before the program starts (program::run), and
/// crash::install reads THESEUS_LAST_CALLS after that: the env var unset must not turn them off
/// again. In crystc-stallcheck it did, and every THESEUS_STALL line came out with no threads.
#[test]
fn stall_notes_stay_on_after_crash_install_reads_env() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::stall_notes_stay_on_after_crash_install_reads_env"
        ),
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::remove_var("THESEUS_LAST_CALLS") };
            crate::trace::enable_last_calls();
            crate::trace::init_from_env();
            note_call(3, "Sleep", 0x0040_3000);
            let mut prev = [0u32; LAST_CALL_SLOTS];
            let t = table(&mut prev, 0);
            assert!(t.contains("t3 Sleep ret=0x403000 calls=1 (+1)"), "{t:?}");
        },
    );
}

/// THESEUS_THREADS=parallel: a thread back from a blocking call (a wait or sleep, the lock
/// handed over) is running again, and its line says so. In crystc-stallcheck2 every thread said
/// "blocked", the main one too while it went on calling: parallel mode's acquire never noted
/// the thread running again (turn mode's acquire_turn does).
#[test]
fn stall_state_running_again_after_a_blocking_call_in_parallel_mode() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::stall_state_running_again_after_a_blocking_call_in_parallel_mode"
        ),
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            crate::trace::enable_last_calls();
            // A second guest thread exists, so a blocking call hands the lock over.
            let _ = crate::gil::thread_created();
            let _held = crate::gil::enter("WaitForSingleObject");
            note_call(1, "WaitForSingleObject", 0x0040_4000);
            crate::gil::blocking(|| ());
            let mut prev = [0u32; LAST_CALL_SLOTS];
            let t = table(&mut prev, 0);
            assert!(
                t.contains("t1 WaitForSingleObject ret=0x404000 calls=1 (+1) running"),
                "{t:?}"
            );
        },
    );
}
