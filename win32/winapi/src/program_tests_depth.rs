//! The web's bound on nested translated calls comes from the program's largest frame (issue
//! 3001: p2c in IR mode died in a Safari worker 50 calls deep, 441 locals a frame, under the
//! fixed bound of 200).
use super::{WEB_FRAME_MIN, web_depth_limit};

/// What a Safari worker's stack held of a wasm function calling itself, by its declared locals
/// (Safari 27 on an M2, first tier, 2026-12-23, issue 3001; the least of three runs each):
/// (locals, calls nested when the stack ran out).
const SAFARI_WORKER: [(u32, u32); 7] = [
    (16, 565),
    (64, 275),
    (128, 169),
    (256, 94),
    (441, 55),
    (1024, 24),
    (4096, 6),
];

/// For every frame size measured, the bound stays under what the worker's stack held, with
/// at least a quarter of that stack to spare.
#[test]
fn web_bound_fits_a_safari_worker() {
    for (locals, held) in SAFARI_WORKER {
        let bound = web_depth_limit(locals);
        assert!(
            bound * 4 <= held * 3,
            "{locals} locals: bound {bound}, the stack held {held}"
        );
        assert!(bound >= 2, "{locals} locals: no call could nest");
    }
    // The function that overflowed: 441 locals, and Safari gave up 50 calls deep.
    assert!(web_depth_limit(441) < 50);
}

/// The bound falls as the frame grows, and never reaches 0 (the interrupt request) or 1.
#[test]
fn web_bound_follows_the_frame() {
    let mut last = u32::MAX;
    for frame in [
        1,
        100,
        128,
        129,
        153,
        277,
        441,
        531,
        1024,
        4096,
        15_000,
        u32::MAX,
    ] {
        let bound = web_depth_limit(frame);
        assert!(bound <= last && bound >= 2, "{frame}: {bound} after {last}");
        last = bound;
    }
    // Frames below the least a program is taken to have give the same bound.
    assert_eq!(web_depth_limit(1), web_depth_limit(WEB_FRAME_MIN));
    // The largest frames sampled in the games with their critical edges split (Halo 148,
    // Unreal Tournament 167, Crysis's CryPhysics 297) leave far more than the 20 levels at
    // which refused calls start to cost (gawk: 2.6% more instructions at 20).
    for frame in [148, 167, 297] {
        assert!(web_depth_limit(frame) >= 40, "{frame}");
    }
}

/// A program no module of which measured a frame (Rust mode) keeps the bound it had.
#[test]
fn an_unmeasured_program_keeps_its_bound() {
    assert_eq!(web_depth_limit(0), 200);
}

/// The check of the finished module (web/wasm_frames.py) allows the same least frame.
#[test]
fn the_final_check_knows_the_least_frame() {
    let script = include_str!("../../../web/wasm_frames.py");
    assert!(
        script.contains(&format!("\nFRAME_MIN = {WEB_FRAME_MIN}\n")),
        "web/wasm_frames.py's FRAME_MIN isn't {WEB_FRAME_MIN}"
    );
}
