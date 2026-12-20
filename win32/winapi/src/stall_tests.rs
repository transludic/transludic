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

/// No report before the first frame; the first `secs` after the last frame, then every `secs`
/// while none comes; a new frame ends the stall and the next one is timed from it.
#[test]
fn stall_due_after_secs_then_every_secs() {
    let mut w = Watch::default();
    // Start-up: nothing presented for minutes is no stall.
    for t in [1_000, 60_000, 300_000] {
        assert_eq!(w.tick(0, t, 30), None);
    }
    assert_eq!(w.tick(5, 300_000, 30), None);
    assert_eq!(w.tick(5, 329_999, 30), None);
    assert_eq!(w.tick(5, 330_000, 30), Some(30_000));
    assert_eq!(w.tick(5, 331_000, 30), None);
    assert_eq!(w.tick(5, 359_999, 30), None);
    assert_eq!(w.tick(5, 360_000, 30), Some(60_000));
    // Frames again: the stall is over, the next is timed from the new frame.
    assert_eq!(w.tick(6, 361_000, 30), None);
    assert_eq!(w.tick(6, 390_999, 30), None);
    assert_eq!(w.tick(6, 391_000, 30), Some(30_000));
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
