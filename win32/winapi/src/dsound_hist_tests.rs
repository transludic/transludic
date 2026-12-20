//! THESEUS_DSOUND_HIST's counts (issue 2147): what a streaming buffer's program and mixers did
//! between its once-a-second lines. A diagnostic, off unless the variable is 1; these check the
//! counts its lines report, which are kept whatever the variable says.

use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context_of, in_own_process};

const THIS: u32 = 0x7700_0001;

/// Each GetCurrentPosition answer is a poll, and the last play cursor is kept for the next
/// answer's step (a backward one or a long jump is logged).
#[test]
fn hist_counts_polls_and_keeps_the_last_play() {
    let mut b = buffer(4096, 2, 16);
    (b.playing, b.looping) = (true, true);
    hist_position(THIS, &mut b, 400, 0, 0);
    hist_position(THIS, &mut b, 100, 0, 0);
    assert_eq!(b.hist.polls, 2);
    assert_eq!(b.hist.last_play, Some(100));
}

/// The state its lines and Lock refusals carry.
#[test]
fn hist_state_names_the_cursors() {
    let mut b = buffer(4096, 2, 16);
    b.playing = true;
    (b.cursor, b.mixed, b.played, b.ahead, b.refills) = (12.0, 34.0, 20.0, 5.0, 3);
    assert_eq!(
        b.hist_state(4410),
        "playing cursor 12 mixed 34 played 20 ahead 5 refills 3, host queued 4410"
    );
}

/// Source frames the mixer thread (fresh_only) and the program's pumps mixed are counted apart,
/// and the frames a streaming buffer sat out for want of written data as held.
#[test]
fn hist_counts_who_mixed_and_what_was_held() {
    in_own_process(
        concat!(module_path!(), "::hist_counts_who_mixed_and_what_was_held"),
        || {
            let ctx = context_of(0x10_0000);
            init();
            let mut b = buffer(22050 * 4, 2, 16);
            (b.playing, b.looping, b.refills, b.ahead) = (true, true, 2, 100.0);
            lock().buffers.insert(THIS, b);
            // The thread mixes 1024 host frames (512 source frames): 100 written, 412 held.
            lock().mix_chunk(&ctx.memory, 1024, true);
            // The program's pump isn't held.
            lock().mix_chunk(&ctx.memory, 1024, false);
            let h = lock().buffers[&THIS].hist;
            assert!(
                (h.mix_thread - 100.0).abs() < 1.0,
                "thread {}",
                h.mix_thread
            );
            assert!((h.held - 412.0).abs() < 1.0, "held {}", h.held);
            assert!((h.mix_app - 512.0).abs() < 1.0, "app {}", h.mix_app);
        },
    );
}
