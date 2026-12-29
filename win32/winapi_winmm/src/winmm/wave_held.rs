// SPDX-License-Identifier: Apache-2.0
//! A tail the page's player holds (issue 1668). The web page's ring player (web/audio.ts), after
//! a dropout, holds what the ring has left until the program writes RESUME (up to 50 ms) ahead,
//! so what plays next follows on from what played last (a program that stops writing during a
//! level load resumes without a blip). A waveOut program doesn't write ahead freely: it writes a
//! block when an earlier one is done (WHDR_DONE). One that has written its last few hundred
//! bytes and waits for them to be done before it writes more (Curse of Monkey Island after its
//! intro is skipped, if a slow file read held every thread up so the ring ran dry) then waits for
//! good: the player waits for more data, the mixer thread for the player to play the block, the
//! program for the block. Windows' device plays the tail and goes on with silence; here the mixer
//! thread does that, when the stream has held the same bytes for HELD_MS with a block of the
//! program's among them and none more to hand: it writes PAD_MS of silence after them, which the
//! player plays (tail and all), and the block is done. Only a tail: the player holds what it has
//! left after fading out (at most 8 ms of the stream), so a stream holding a pad's worth or more
//! isn't one, and after a pad the stream holds more than that until the player plays it, so a
//! consumer that never drains gets one pad, not one every HELD_MS.

/// How long the stream must hold the same bytes, with a program block among them and no block
/// written since, before the silence goes in (ms). The player itself resumes within 150 ms when
/// it can; the mixer thread looks every ~100 ms.
pub const HELD_MS: u32 = 300;
/// The silence written after a held tail (ms of the stream): more than the player's RESUME (at
/// most 50 ms) plus a render quantum's frames.
pub const PAD_MS: u32 = 60;

// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData (the device plays a partial tail, then silence)
/// What the stream held at the mixer thread's last pass, and since when.
#[derive(Default)]
pub struct Held {
    /// (stream bytes, host time first seen) while blocks were waiting.
    since: Option<(u32, u32)>,
}

impl Held {
    /// A pass: `in_stream` bytes still in the stream, whether a program block is among them
    /// (`waiting`), whether a block was written since the last pass (`fresh`), whether the page
    /// plays the stream (`playing`), the host time (ms). The stream bytes of silence to write
    /// now (a whole number of `frame` bytes, `per_sec` stream bytes a second), or 0.
    pub fn pass(
        &mut self,
        in_stream: u32,
        waiting: bool,
        fresh: bool,
        playing: bool,
        now: u32,
        frame: u32,
        per_sec: u32,
    ) -> u32 {
        // PAD_MS of the stream, rounded up to whole frames.
        let pad = u64::from(per_sec)
            .saturating_mul(u64::from(PAD_MS))
            .checked_div(1000)
            .unwrap_or(0);
        let frame = u64::from(frame.max(1));
        let pad = u32::try_from(pad.div_ceil(frame).saturating_mul(frame)).unwrap_or(0);
        if !waiting || fresh || !playing || in_stream == 0 || in_stream >= pad {
            self.since = None;
            return 0;
        }
        match self.since {
            Some((bytes, at)) if bytes == in_stream => {
                if now.wrapping_sub(at) < HELD_MS {
                    return 0;
                }
                self.since = None;
                pad
            }
            _ => {
                self.since = Some((in_stream, now));
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 22050 Hz stereo 16-bit, as the game's stream.
    const FRAME: u32 = 4;
    const PER_SEC: u32 = 22050 * 4;

    /// The 448 bytes the player held in the stalled run (issue 1668): silence follows once they
    /// have stayed put HELD_MS, enough for the player's resume, and the block is then done.
    #[test]
    fn a_held_tail_gets_silence_after_it() {
        let mut held = Held::default();
        let mut t = 1000;
        assert_eq!(held.pass(448, true, false, true, t, FRAME, PER_SEC), 0);
        while t < 1000 + HELD_MS - 100 {
            t += 100;
            assert_eq!(
                held.pass(448, true, false, true, t, FRAME, PER_SEC),
                0,
                "at {t}"
            );
        }
        t += 100;
        let pad = held.pass(448, true, false, true, t, FRAME, PER_SEC);
        assert_eq!(pad % FRAME, 0, "whole frames");
        assert!(pad >= PER_SEC * PAD_MS / 1000 - FRAME, "{pad} bytes");
        // Once only: the stream now holds more, and plays.
        assert_eq!(
            held.pass(448 + pad, true, false, true, t + 100, FRAME, PER_SEC),
            0
        );

        // And the block is then done (Blocks::retire) once the player has played the tail.
        let mut blocks = super::super::Blocks::default();
        blocks.push(0x5000, 448, 448);
        blocks.push(0, 0, pad);
        let (done, _) = blocks.retire(448 + pad);
        assert!(done.is_empty());
        let (done, _) = blocks.retire(pad);
        assert_eq!(done, vec![0x5000]);
    }

    /// No silence while the stream moves, while a block was just written, without a program
    /// block waiting (the leftover after a reset), or while the page doesn't play the stream.
    #[test]
    fn no_silence_otherwise() {
        let cases: [(&str, fn(u32) -> (u32, bool, bool, bool)); 4] = [
            ("moving", |t| (448 + t % 7 * 4, true, false, true)),
            ("written", |_| (448, true, true, true)),
            ("no block", |_| (448, false, false, true)),
            ("not playing", |_| (448, true, false, false)),
        ];
        for (what, case) in cases {
            let mut held = Held::default();
            for t in (0..3000).step_by(100) {
                let (in_stream, waiting, fresh, playing) = case(t);
                let pad = held.pass(in_stream, waiting, fresh, playing, t, FRAME, PER_SEC);
                assert_eq!(pad, 0, "{what} at {t}");
            }
        }
    }

    /// A stream that never drains (a consumer stopped while the page says it plays, or
    /// THESEUS_VCLOCK's instant passes): one pad, after the held tail, and never another, over
    /// 10 s of passes (the review of issue 1668's fix).
    #[test]
    fn a_stream_that_never_drains_gets_one_pad() {
        let mut held = Held::default();
        let mut in_stream = 448;
        let mut pads = 0;
        for t in (0..10_000).step_by(50) {
            let pad = held.pass(in_stream, true, false, true, t, FRAME, PER_SEC);
            if pad != 0 {
                pads += 1;
                in_stream += pad;
            }
        }
        assert_eq!(pads, 1);

        // Nor does a stream that was never a tail (more than a pad held) get one.
        let mut held = Held::default();
        for t in (0..10_000).step_by(50) {
            assert_eq!(
                held.pass(8192, true, false, true, t, FRAME, PER_SEC),
                0,
                "at {t}"
            );
        }
    }

    /// The clock wrapping meanwhile is no matter.
    #[test]
    fn across_the_clock_wrap() {
        let mut held = Held::default();
        let start = u32::MAX - 50;
        assert_eq!(held.pass(448, true, false, true, start, FRAME, PER_SEC), 0);
        let pad = held.pass(
            448,
            true,
            false,
            true,
            start.wrapping_add(HELD_MS),
            FRAME,
            PER_SEC,
        );
        assert!(pad > 0);
    }
}
