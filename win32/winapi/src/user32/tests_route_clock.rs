//! The route clock (issue 2644, script.rs `clock:frames`): a THESEUS_INPUT route's waits and key
//! holds go by presented frames' times, each capped, instead of host time. Crysis is
//! variable-timestep, so a route on host time drifted at a low frame rate, and a frozen process
//! released every step that came due meanwhile in one burst on thaw. Each test runs in a process
//! of its own (the script, FRAMES and the route clock are process-wide) on the virtual clock (host
//! vclock.rs), which moves only by the frame times the test injects: no wall clock, no load
//! dependence.

use super::script;
use host::Message;
use std::time::Duration;

/// The virtual clock, before anything in this process reads the time.
fn virtual_clock() {
    unsafe { envvar::set_var("THESEUS_VCLOCK", "1") };
    assert!(host::vclock::on());
}

/// Host time moves by `ms` with nothing presented.
fn pass(ms: u64) {
    host::vclock::advance(Duration::from_millis(ms));
}

/// One frame `ms` long: host time moves, the frame is presented, the script polled.
fn frame(ms: u64) -> Vec<String> {
    pass(ms);
    super::present_shown();
    poll()
}

/// The script's due events, as "down K" / "up K" (K the vkey) and "other".
fn poll() -> Vec<String> {
    script::due_events()
        .iter()
        .map(|m| match m {
            Message::KeyDown(k) => format!("down {:#x}", k.vkey),
            Message::KeyUp(k) => format!("up {:#x}", k.vkey),
            _ => "other".into(),
        })
        .collect()
}

/// h82's (SP/crysweb18/route-h82.input) jump cycle, `n` times: W held, a jump in it, its waits
/// the route's shortest; with each key event's time (ms) from the cycles' start.
fn jump_cycles(n: u32) -> (String, Vec<(u32, String)>) {
    let (w, space) = ("down 0x57", "down 0x20");
    let mut route = String::new();
    let mut due = Vec::new();
    let mut t = 0;
    for _ in 0..n {
        route += "down:W wait:0.549 down:space wait:0.098 up:space wait:0.098 up:W wait:0.070 ";
        for (wait, event) in [(549, w), (98, space), (98, "up 0x20"), (70, "up 0x57")] {
            due.push((t, event.to_string()));
            t += wait;
        }
    }
    (route, due)
}

/// Runs the jump cycles at a steady frame time of `ms` with the route clock capped at `cap`:
/// every event comes at the first poll on or after its time, within one (capped) frame, at the
/// 120th as at the first. Waits that counted from the poll that saw them would drift later by up
/// to a frame each.
fn steady(ms: u32, cap: u32) {
    virtual_clock();
    let (route, due) = jump_cycles(30);
    script::push(&format!("clock:frames,{cap} {route}"));
    let step = ms.min(cap);
    let mut came = Vec::new();
    let mut t = 0;
    for e in poll() {
        came.push((t, e));
    }
    // The first frame starts the route clock.
    assert!(frame(ms.into()).is_empty());
    while came.len() < due.len() {
        assert!(t < 30 * 815 + 1000, "the route stalled at {t} ms: {came:?}");
        let events = frame(ms.into());
        t += step;
        for e in events {
            came.push((t, e));
        }
    }
    assert_eq!(came.len(), due.len());
    for ((at, got), (want_at, want)) in came.iter().zip(&due) {
        assert_eq!(got, want);
        assert!(
            *want_at <= *at && *at < want_at + step,
            "{want} due at {want_at} ms came at {at} ms ({ms} ms frames, cap {cap})"
        );
    }
}

/// 20 frames a second: each step comes within a frame of its route time.
#[test]
fn low_fps_keeps_route_time() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::low_fps_keeps_route_time"),
        || steady(50, 100),
    );
}

/// 100 frames a second: the same steps at the same route times as at 20.
#[test]
fn high_fps_keeps_route_time() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::high_fps_keeps_route_time"),
        || steady(10, 100),
    );
}

/// 4 frames a second, over a cap of 50 ms: the route moves 50 ms a frame (as a game whose frame
/// time is clamped), 5 times slower than host time.
#[test]
fn frames_over_the_cap_count_the_cap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::frames_over_the_cap_count_the_cap"),
        || steady(250, 50),
    );
}

/// A 300 s freeze (a stopped process) adds one capped frame: the steps due within that one frame
/// come, those after it one frame at a time, not all at once.
#[test]
fn freeze_adds_one_cap() {
    crate::test_util::in_own_process(concat!(module_path!(), "::freeze_adds_one_cap"), || {
        virtual_clock();
        script::push(
            "clock:frames,100 wait:0.5 key:A wait:0.05 key:B wait:0.05 key:C wait:0.05 key:D",
        );
        assert!(poll().is_empty());
        // The first frame starts the route clock, nine more take it to 450 ms.
        for _ in 0..10 {
            assert!(frame(50).is_empty(), "a step before 500 ms");
        }
        // Frozen for 300 s, then a frame: 550 ms.
        assert_eq!(
            frame(300_000),
            ["down 0x41", "up 0x41", "down 0x42", "up 0x42"]
        );
        assert_eq!(frame(50), ["down 0x43", "up 0x43"]);
        assert_eq!(frame(50), ["down 0x44", "up 0x44"]);
    });
}

/// With the route clock on, host time alone moves nothing: only presented frames do.
#[test]
fn route_clock_waits_for_frames() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::route_clock_waits_for_frames"),
        || {
            virtual_clock();
            script::push("clock:frames wait:0.2 key:A");
            assert!(poll().is_empty());
            assert!(
                frame(100).is_empty(),
                "the first frame moved the route clock"
            );
            pass(5_000);
            assert!(poll().is_empty(), "host time moved the route clock");
            assert!(
                frame(100).is_empty(),
                "a frame counted for more than the cap"
            );
            assert_eq!(frame(100), ["down 0x41", "up 0x41"]);
        },
    );
}

/// A cap as large as a u32 (the route's to give) bounds nothing: frames count whole.
#[test]
fn largest_cap_counts_whole_frames() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::largest_cap_counts_whole_frames"),
        || {
            virtual_clock();
            script::push("clock:frames,4294967295 wait:0.1 key:A");
            assert!(poll().is_empty());
            assert!(
                frame(60).is_empty(),
                "the first frame moved the route clock"
            );
            assert!(frame(60).is_empty(), "a 60 ms frame counted for more");
            assert_eq!(frame(60), ["down 0x41", "up 0x41"]);
        },
    );
}

/// Without `clock:frames` a route runs on host time as before: a gap between polls counts as at
/// most a second, and a wait counts from the poll that saw it due.
#[test]
fn routes_without_it_keep_host_time() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::routes_without_it_keep_host_time"),
        || {
            virtual_clock();
            script::push("wait:2 key:A wait:0.5 key:B");
            assert!(poll().is_empty());
            for _ in 0..19 {
                assert!(frame(50).is_empty(), "a step before 2 s");
            }
            // 950 ms, then a 300 s gap: 1950 ms.
            pass(300_000);
            assert!(poll().is_empty(), "the gap counted for more than a second");
            // 2010 ms: A, due at 2000, so B at 2510.
            pass(60);
            assert_eq!(poll(), ["down 0x41", "up 0x41"]);
            pass(495);
            assert!(poll().is_empty(), "the wait counted from when A was due");
            pass(5);
            assert_eq!(poll(), ["down 0x42", "up 0x42"]);
        },
    );
}

/// `clock:wall` goes back to host time (a paused game presents nothing), and a later
/// `clock:frames` starts the route clock afresh at its own first frame.
#[test]
fn clock_wall_goes_back_to_host_time() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::clock_wall_goes_back_to_host_time"),
        || {
            virtual_clock();
            script::push(
                "clock:frames wait:0.1 clock:wall wait:1 key:A clock:frames wait:0.1 key:B",
            );
            assert!(poll().is_empty());
            assert!(frame(100).is_empty());
            // 100 ms: on host time from here.
            assert!(frame(100).is_empty());
            pass(999);
            assert!(poll().is_empty());
            pass(1);
            assert_eq!(poll(), ["down 0x41", "up 0x41"]);
            // Frames again: B 100 ms after the first frame.
            assert!(
                frame(50).is_empty(),
                "the first frame moved the route clock"
            );
            assert!(frame(50).is_empty());
            assert_eq!(frame(50), ["down 0x42", "up 0x42"]);
        },
    );
}

/// The waits after a `frames:` gate count from when it opened, not from the step before it.
#[test]
fn waits_after_a_frame_gate_count_from_it() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::waits_after_a_frame_gate_count_from_it"),
        || {
            virtual_clock();
            script::push("clock:frames frames:3 wait:0.1 key:A");
            assert!(poll().is_empty());
            for _ in 0..3 {
                assert!(frame(50).is_empty(), "the key before the gate's frames");
            }
            assert!(
                frame(50).is_empty(),
                "the wait counted from before the gate"
            );
            assert_eq!(frame(50), ["down 0x41", "up 0x41"]);
        },
    );
}

/// The same after an `until:` gate.
#[test]
fn waits_after_a_pixel_gate_count_from_it() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::waits_after_a_pixel_gate_count_from_it"),
        || {
            virtual_clock();
            let _ctx = crate::test_util::context();
            script::push("clock:frames until:1,2,ff0000 wait:0.1 key:A");
            assert!(poll().is_empty());
            for _ in 0..4 {
                assert!(frame(50).is_empty());
            }
            script::probe_present(|_, _| Some(0xff_0000));
            assert!(poll().is_empty(), "the key with the gate");
            assert!(
                frame(50).is_empty(),
                "the wait counted from before the gate"
            );
            assert_eq!(frame(50), ["down 0x41", "up 0x41"]);
        },
    );
}

/// The route clock ends with the route (issue 2683): steps queued once it is done (bot.rs) run
/// on host time, frames or none.
#[test]
fn steps_pushed_later_run_on_host_time() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::steps_pushed_later_run_on_host_time"),
        || {
            virtual_clock();
            script::push("clock:frames key:A");
            assert_eq!(poll(), ["down 0x41", "up 0x41"]);
            frame(50);
            script::push("wait:0.1 key:B");
            assert!(poll().is_empty());
            pass(99);
            assert!(poll().is_empty());
            pass(1);
            assert_eq!(poll(), ["down 0x42", "up 0x42"]);
        },
    );
}

/// A frame whose host time is behind the last one's (another thread presented in between, or
/// a worker with a later clock origin) moves the route clock by nothing, not by the cap.
#[test]
fn a_step_back_counts_nothing() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::a_step_back_counts_nothing"),
        || {
            virtual_clock();
            script::push("clock:frames wait:0.1 key:A");
            assert!(poll().is_empty());
            assert!(
                frame(60).is_empty(),
                "the first frame moved the route clock"
            );
            script::set_last_frame(host::host().time() + 1_000);
            assert!(frame(60).is_empty(), "a step back moved the route clock");
            assert!(frame(60).is_empty());
            assert_eq!(frame(60), ["down 0x41", "up 0x41"]);
        },
    );
}

/// Without a route clock, presents don't read the host clock (on the web, a call out to
/// JavaScript per frame): neither on a host-time route nor once a route clock's route is done.
#[test]
fn presents_read_no_clock_without_a_route_clock() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::presents_read_no_clock_without_a_route_clock"
        ),
        || {
            use std::sync::atomic::Ordering::Relaxed;
            virtual_clock();
            script::push("wait:0.1 key:A");
            for _ in 0..3 {
                frame(50);
            }
            assert_eq!(script::PRESENT_CLOCK_READS.load(Relaxed), 0);
            script::push("clock:frames wait:0.1 key:B");
            assert!(poll().is_empty());
            frame(60);
            frame(60);
            let reads = script::PRESENT_CLOCK_READS.load(Relaxed);
            assert_eq!(reads, 2, "presents on the route clock read the clock");
            assert_eq!(frame(60), ["down 0x42", "up 0x42"]);
            for _ in 0..3 {
                frame(50);
            }
            assert_eq!(script::PRESENT_CLOCK_READS.load(Relaxed), reads + 1);
        },
    );
}

/// A wait longer than the clock can count (`wait:inf`) stays pending on either clock instead of
/// wrapping round to now (issue 2683).
#[test]
fn an_endless_wait_stays_pending() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::an_endless_wait_stays_pending"),
        || {
            virtual_clock();
            script::push("clock:frames key:A wait:inf key:B");
            assert_eq!(poll(), ["down 0x41", "up 0x41"]);
            for _ in 0..20 {
                assert!(frame(100).is_empty(), "the route clock's wait:inf ended");
            }
        },
    );
}

/// The same on host time: `now + ms` overflowed there.
#[test]
fn an_endless_wait_stays_pending_on_host_time() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::an_endless_wait_stays_pending_on_host_time"
        ),
        || {
            virtual_clock();
            script::push("wait:inf key:C");
            assert!(poll().is_empty());
            pass(1_000);
            assert!(poll().is_empty());
        },
    );
}
