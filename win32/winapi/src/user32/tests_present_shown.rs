//! A frame shown in the browser's canvas counts as a presented frame (issue 2485, window.rs
//! present_shown): Direct3D 9's WebGL and WebGPU backends returned "nothing to show" there, so
//! FRAMES never moved and a page's THESEUS_INPUT waited at its first `frames:N` for good (the
//! Crysis web route sat at the HALO cinematic's "press any key" for 1200 s). Each test runs in a
//! process of its own (FRAMES and the script are process-wide).

use super::script::{self, FRAMES};
use crate::d3d9::backend::{Frame, show};
use crate::test_util::{context, in_own_process};
use std::sync::atomic::Ordering;

/// Whether the script's next due events include a key press (the step after the frame wait).
fn key_due() -> bool {
    script::due_events()
        .iter()
        .any(|m| matches!(m, host::Message::KeyDown(_)))
}

#[test]
fn shown_frames_end_a_frame_wait() {
    in_own_process(
        concat!(module_path!(), "::shown_frames_end_a_frame_wait"),
        || {
            let before = FRAMES.load(Ordering::Relaxed);
            script::push("frames:2 key:space");
            assert!(!key_due(), "the key came before any frame");
            super::present_shown();
            assert!(!key_due(), "the key came after one frame of two");
            super::present_shown();
            assert_eq!(FRAMES.load(Ordering::Relaxed), before + 2);
            assert!(key_due(), "two shown frames didn't end frames:2");
        },
    );
}

#[test]
fn d3d9_shown_frame_counts() {
    in_own_process(concat!(module_path!(), "::d3d9_shown_frame_counts"), || {
        let mut ctx = context();
        let before = FRAMES.load(Ordering::Relaxed);
        show(&mut ctx, Frame::Shown);
        assert_eq!(FRAMES.load(Ordering::Relaxed), before + 1);
        // Nothing to show (natively, the first frame) still counts nothing.
        show(&mut ctx, Frame::None);
        assert_eq!(FRAMES.load(Ordering::Relaxed), before + 1);
    });
}
