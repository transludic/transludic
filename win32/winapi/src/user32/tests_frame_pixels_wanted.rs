//! Which frames natively presented through a late readback are read back (issue 2200,
//! window.rs frame_pixels_wanted): with a window, all; headless, only those THESEUS_SHOT_DIR
//! dumps (every THESEUS_SHOT_EVERY-th, decided a present ahead with a frame of margin), and all
//! while something else looks at them. Each test runs in a process of its own (the environment).

use super::frame_pixels_wanted;
use super::script::FRAMES;
use super::window::{LAST_DECIDED, SHOTS_MISSED};
use crate::test_util::in_own_process;
use std::sync::atomic::Ordering;

/// The decision at FRAMES `n`, the one before a frame earlier (one frame per present).
fn at(n: u64) -> bool {
    LAST_DECIDED.store(n.saturating_sub(1), Ordering::Relaxed);
    FRAMES.store(n, Ordering::Relaxed);
    frame_pixels_wanted()
}

/// The decision at FRAMES `n`, following on from the decisions before.
fn next(n: u64) -> bool {
    FRAMES.store(n, Ordering::Relaxed);
    frame_pixels_wanted()
}

/// Headless, dumps into a directory that doesn't exist (nothing is written), every `every`th.
fn headless_dumps(every: &str) {
    // SAFETY: the test's own process; nothing else reads the environment meanwhile.
    unsafe {
        envvar::set_var("THESEUS_HEADLESS", "1");
        envvar::set_var("THESEUS_SHOT_DIR", "/nonexistent-dir");
        envvar::set_var("THESEUS_SHOT_EVERY", every);
    }
}

/// Headless with dumps every 600th frame: the frame presented while FRAMES is n is shown as n
/// or n + 1, so 598..=600 read back (600 itself, a frame of margin), 1..=597 and 601.. not.
#[test]
fn headless_reads_back_only_dumped_frames() {
    in_own_process(
        concat!(module_path!(), "::headless_reads_back_only_dumped_frames"),
        || {
            // SAFETY: the test's own process; nothing else reads the environment meanwhile.
            unsafe {
                envvar::set_var("THESEUS_HEADLESS", "1");
                envvar::set_var("THESEUS_SHOT_DIR", "/nonexistent-dir");
                envvar::set_var("THESEUS_SHOT_EVERY", "600");
            }
            assert!(at(0), "frame 0 is dumped");
            assert!(!at(1));
            assert!(!at(100));
            assert!(!at(597));
            assert!(at(598));
            assert!(at(599));
            assert!(at(600));
            assert!(!at(601));
            assert!(at(1199));
            // No dumps: nothing headless wants the pixels.
            unsafe { envvar::remove_var("THESEUS_SHOT_DIR") };
            assert!(!at(600));
            // A window shows every frame.
            unsafe { envvar::set_var("THESEUS_HEADLESS", "") };
            assert!(at(1));
        },
    );
}

/// OpenGL with a GDI show between presents (a ReleaseDC each frame): FRAMES steps by 2 per
/// present. A frame decided at n is shown from the next present (n + 2) through the show after
/// it (n + 3), so with dumps every 601st (601 a show's frame), the decision at 598 (shown as
/// 600 and 601) is read back, and 600 (its span n..=n + 4) too; a fixed n..=n + 2 read back
/// only 600's, and the dump at 601 showed a frame never read back.
#[test]
fn gdi_shows_between_presents_widen_the_span() {
    in_own_process(
        concat!(
            module_path!(),
            "::gdi_shows_between_presents_widen_the_span"
        ),
        || {
            headless_dumps("601");
            LAST_DECIDED.store(u64::MAX, Ordering::Relaxed);
            let wanted: Vec<u64> = (580..=620).step_by(2).filter(|&n| next(n)).collect();
            assert_eq!(wanted, [598, 600]);
            // Three shows between presents: the span is n..=n + 8.
            LAST_DECIDED.store(u64::MAX, Ordering::Relaxed);
            let wanted: Vec<u64> = (1180..=1210).step_by(4).filter(|&n| next(n)).collect();
            assert_eq!(wanted, [1196, 1200]);
        },
    );
}

/// A THESEUS_INPUT script with a pixel wait to come (`until`) reads back every frame headless,
/// with no dumps: the wait sees each frame from its start.
#[test]
fn script_until_step_reads_back_every_frame() {
    in_own_process(
        concat!(module_path!(), "::script_until_step_reads_back_every_frame"),
        || {
            let _ctx = crate::test_util::context();
            // SAFETY: the test's own process; nothing else reads the environment meanwhile.
            unsafe {
                envvar::set_var("THESEUS_HEADLESS", "1");
                envvar::set_var("THESEUS_INPUT", "frames:5 until:1,2,ff0000");
            }
            assert!(!at(7), "nothing looks at the frames yet");
            super::script::push("");
            assert!((0..1000).all(at));
        },
    );
}

/// A due dump that lands on a present not read back (it writes no file), or on a GDI show of an
/// older 3D frame than the last presented, warns (SHOTS_MISSED); one on a frame read back
/// doesn't.
#[test]
fn due_shot_on_an_unread_or_stale_frame_warns() {
    in_own_process(
        concat!(
            module_path!(),
            "::due_shot_on_an_unread_or_stale_frame_warns"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            headless_dumps("4");
            // A process heap for the window's pixels.
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            super::create_host_window("t", 4, 2);
            let show = |ctx: &mut runtime::Context| {
                let w = super::state().window.borrow();
                w.as_ref().expect("window").borrow_mut().flush(ctx);
            };
            let missed = || SHOTS_MISSED.load(Ordering::Relaxed);
            let frame = [0x80u8; 4 * 4 * 2];
            FRAMES.store(1, Ordering::Relaxed);
            super::present_rgba_bottom_up(&mut ctx, &frame, 4, 2); // 1
            super::present_unread(&mut ctx); // 2
            show(&mut ctx); // 3: stale, not due
            assert_eq!(missed(), 0);
            super::present_unread(&mut ctx); // 4: due, unread
            assert_eq!(missed(), 1);
            FRAMES.store(8, Ordering::Relaxed);
            show(&mut ctx); // 8: due, stale
            assert_eq!(missed(), 2);
            super::present_rgba_bottom_up(&mut ctx, &frame, 4, 2); // 9
            FRAMES.store(12, Ordering::Relaxed);
            show(&mut ctx); // 12: due, the frame read back
            super::present_rgba_bottom_up(&mut ctx, &frame, 4, 2); // 13
            FRAMES.store(16, Ordering::Relaxed);
            super::present_rgba_bottom_up(&mut ctx, &frame, 4, 2); // 16: due, read back
            assert_eq!(missed(), 2);
            assert_eq!(FRAMES.load(Ordering::Relaxed), 17);
        },
    );
}
