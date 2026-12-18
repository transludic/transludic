//! COMI's SMUSH sound driver (issue 2147), modelled on COMI.EXE's code, to drive our dsound through the
//! cursor sequences a hosted return visit gives it. Its stream buffer is 441000 B (5 s of 22050 Hz
//! 16-bit stereo), looping. Two routines (the driver table at 0x46bd48):
//! - poll (0x445710) reads GetCurrentPosition. A play cursor equal to the last one read is
//!   skipped; one below it counts a loop. played = 441000 * loops + play. Its underrun guard,
//!   while not already stopped: played + bps/2 > written stops the buffer, and the threshold to
//!   restart at is played + bps/2.
//! - write (0x4458e0): len = min(queued - 0x400, played - written + 441000 - 0x1000), signed,
//!   skipped when <= 0; Lock(written % 441000, len), and a refusal is the fatal "SmushDS: Error
//!   80070057 while locking the sound buffer!" MessageBox. Once written passes the threshold of
//!   a guard stop it restarts the buffer: Play(DSBPLAY_LOOPING), then SetCurrentPosition(the
//!   play cursor poll last read).
//!
//! A play cursor ahead of what was written by more than 0x1000 B (or one read below the last
//! without the buffer having wrapped, a loop counted that never played) makes write's length
//! more than the buffer, and Lock refuses it (DSERR_INVALIDPARAM, Wine's buffer.c Lock).
//!
//! The model drives the real buffer code: the mixer thread's and the program's pumps are
//! State::mix_chunk, GetCurrentPosition's cursors are Buffer::report_positions, and Lock,
//! Unlock, Play, Stop and SetCurrentPosition are the exports. The host's queue is scripted:
//! it plays 44.1 frames a ms, and the mixer thread tops it up every 10 ms while the page's
//! audio runs.

// Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Lock refuses more bytes than the buffer
// holds (DSERR_INVALIDPARAM); Stop, Play and SetCurrentPosition as in dsound_stop_tests.
use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context_of, in_own_process};

const THIS: u32 = 0x7800_0001;
const SIZE: u32 = 441_000;
const BPS: i64 = 88_200;
/// The host queue the pumps keep (target_queue_bytes, 100 ms), in host frames.
const TARGET: f64 = 4410.0;
/// Lock's out-parameters: ptr1, bytes1, ptr2, bytes2.
const OUT: u32 = 0x100;

struct Sim {
    ctx: Context,
    /// The host's queue, in host frames.
    q: f64,
    /// The page's audio runs: the mixer thread tops the queue up.
    audio: bool,
}

impl Sim {
    fn new() -> Self {
        let ctx = context_of(0x10_0000);
        init();
        let b = buffer(SIZE, 2, 16);
        lock().buffers.insert(THIS, b);
        Sim {
            ctx,
            q: 0.0,
            audio: true,
        }
    }

    /// 10 ms of host time.
    fn tick(&mut self) {
        self.q = (self.q - 441.0).max(0.0);
        if self.audio {
            self.top_up(true);
        }
    }

    /// Top the queue up to its target, as the mixer thread (top_up, fresh_only) or a program's
    /// pump (pump_with) does.
    fn top_up(&mut self, thread: bool) {
        while self.q + 1.0 < TARGET {
            let n = ((TARGET - self.q) as usize).min(CHUNK_FRAMES);
            lock().mix_chunk(&self.ctx.memory, n, thread);
            self.q += n as f64;
        }
    }

    /// GetCurrentPosition: the program's pump, then the cursors.
    fn position(&mut self) -> (u32, u32) {
        self.top_up(false);
        let q = self.q as u32;
        lock()
            .buffers
            .get_mut(&THIS)
            .map_or((0, 0), |b| b.report_positions(q))
    }

    fn state(&self) -> String {
        let q = self.q as u32;
        lock()
            .buffers
            .get(&THIS)
            .map_or(String::new(), |b| b.hist_state(q))
    }
}

#[derive(Default)]
struct Smush {
    last: u32,
    loops: i64,
    played: i64,
    written: i64,
    stopped: bool,
    threshold: i64,
    /// Decoded sound waiting to be written.
    queued: i64,
    /// How far played has been past written, at most.
    over: i64,
    /// Guard stops and restarts, for the scenario's checks.
    stops: u32,
    restarts: u32,
}

impl Smush {
    /// 0x445710.
    fn poll(&mut self, sim: &mut Sim) {
        let (play, _) = sim.position();
        if play == self.last {
            return;
        }
        if play < self.last {
            self.loops += 1;
        }
        self.last = play;
        self.played = i64::from(SIZE) * self.loops + i64::from(play);
        self.over = self.over.max(self.played - self.written);
        if !self.stopped && self.played + BPS / 2 > self.written {
            assert_eq!(IDirectSoundBuffer::Stop(&mut sim.ctx, THIS), DS_OK);
            self.stopped = true;
            self.threshold = self.played + BPS / 2;
            self.stops += 1;
        }
    }

    /// 0x4458e0. Err: the refused Lock, with what the game and the buffer saw.
    fn write(&mut self, sim: &mut Sim) -> Result<(), String> {
        let len = (self.queued - 0x400).min(self.played - self.written + i64::from(SIZE) - 0x1000);
        if len <= 0 {
            return Ok(());
        }
        let at = self.written.rem_euclid(i64::from(SIZE)) as u32;
        let ctx = &mut sim.ctx;
        let hr = IDirectSoundBuffer::Lock(
            ctx,
            THIS,
            at,
            len as u32,
            OUT,
            OUT + 4,
            OUT + 8,
            OUT + 12,
            DSBLOCK::empty(),
        );
        if hr != DS_OK {
            return Err(format!(
                "Lock of {len} B at {at} refused ({hr:#x}): played {} written {} last {} | {}",
                self.played,
                self.written,
                self.last,
                sim.state()
            ));
        }
        let [p1, b1, p2, b2] = [0, 4, 8, 12].map(|o| ctx.memory.read::<u32>(OUT + o));
        assert_eq!(IDirectSoundBuffer::Unlock(ctx, THIS, p1, b1, p2, b2), DS_OK);
        self.written += len;
        self.queued -= len;
        if self.stopped && self.written > self.threshold {
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 1), DS_OK);
            assert_eq!(
                IDirectSoundBuffer::SetCurrentPosition(ctx, THIS, self.last),
                DS_OK
            );
            self.stopped = false;
            self.restarts += 1;
        }
        Ok(())
    }

    /// One game frame: decode `decoded` bytes, poll, write.
    fn frame(&mut self, sim: &mut Sim, decoded: i64) -> Result<(), String> {
        self.queued += decoded;
        self.poll(sim);
        self.write(sim)
    }
}

/// The stream's start: a second decoded, written, and the buffer played (looping).
fn start(sim: &mut Sim) -> Smush {
    let mut s = Smush {
        queued: BPS,
        ..Smush::default()
    };
    s.write(sim).expect("first write");
    let ctx = &mut sim.ctx;
    assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 1), DS_OK);
    s
}

/// `ms` of game frames every `frame_ms`, decoding `rate` bytes a second, with the host's 10 ms
/// ticks between.
fn run(sim: &mut Sim, s: &mut Smush, ms: u32, frame_ms: u32, rate: i64) -> Result<(), String> {
    for t in (0..ms).step_by(10) {
        sim.tick();
        if t % frame_ms == 0 {
            s.frame(sim, rate * i64::from(frame_ms) / 1000)?;
        }
    }
    Ok(())
}

/// Steady play: decoding keeps up, the guard never fires, and the loop count follows the
/// buffer's wraps (played stays behind written and within a frame of real time).
#[test]
fn smush_steady_stream() {
    in_own_process(concat!(module_path!(), "::smush_steady_stream"), || {
        let mut sim = Sim::new();
        let mut s = start(&mut sim);
        run(&mut sim, &mut s, 20_000, 70, BPS).unwrap();
        assert_eq!(s.stops, 0);
        assert!(
            s.played <= s.written,
            "played {} written {}",
            s.played,
            s.written
        );
        let expect = 20 * BPS;
        assert!(
            (s.played - expect).abs() < BPS / 5,
            "played {} after 20 s",
            s.played
        );
    });
}

impl Smush {
    /// 0x445870: Stop (and a paused flag the model doesn't need).
    fn pause(&mut self, sim: &mut Sim) {
        assert_eq!(IDirectSoundBuffer::Stop(&mut sim.ctx, THIS), DS_OK);
    }

    /// 0x445890: Play(DSBPLAY_LOOPING), then SetCurrentPosition(the play cursor poll last read),
    /// whatever its guard says.
    fn resume(&mut self, sim: &mut Sim) {
        let ctx = &mut sim.ctx;
        assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 1), DS_OK);
        assert_eq!(
            IDirectSoundBuffer::SetCurrentPosition(ctx, THIS, self.last),
            DS_OK
        );
    }
}

/// `ms` of host time with the program not running (a hidden page, a slow return).
fn idle(sim: &mut Sim, ms: u32) {
    for _ in 0..ms / 10 {
        sim.tick();
    }
}

/// The stream runs low (decoding at half speed): the guard stops it, restarts it once half a
/// second more is written, and stops it again, over and over. The page is hidden during one of
/// those stops: SMUSH pauses (Stop) and the program stops for 10 s.
fn run_low_then_hide(sim: &mut Sim, s: &mut Smush) -> Result<(), String> {
    run(sim, s, 3000, 70, BPS)?;
    run(sim, s, 6000, 70, BPS / 2)?;
    assert!(
        s.stopped,
        "the guard has the stream stopped as the page hides"
    );
    s.pause(sim);
    sim.audio = false;
    idle(sim, 10_000);
    Ok(())
}

/// The scenario's end: nothing it did put played past written by more than SMUSH's margin, and
/// it went through the guard (so a pass isn't a run that never got there).
fn check(s: &Smush, r: Result<(), String>) {
    r.unwrap();
    assert!(s.over <= 0x1000, "played ran {} B past written", s.over);
    assert!(
        s.stops > 0 && s.restarts > 0,
        "the guard stopped and restarted it"
    );
}

/// Shown again, SMUSH resumes (Play) while its guard still has the stream stopped, so the guard
/// is off; the program is slow to come back (3 s without a frame) and then decodes 6 s at
/// once. The restarted buffer must stay held to what was written (`Buffer::stays_streaming`):
/// played through what it played before, the cursor ran ~2.5 s past written, and SMUSH's next
/// Lock asked for more than the buffer (DSERR_INVALIDPARAM).
#[test]
fn smush_resume_during_guard_stop_holds() {
    in_own_process(
        concat!(module_path!(), "::smush_resume_during_guard_stop_holds"),
        || {
            let mut sim = Sim::new();
            let mut s = start(&mut sim);
            let r = run_low_then_hide(&mut sim, &mut s).and_then(|()| {
                s.resume(&mut sim);
                sim.audio = true;
                idle(&mut sim, 3000);
                s.queued += 6 * BPS;
                run(&mut sim, &mut s, 15_000, 70, BPS)
            });
            check(&s, r);
        },
    );
}

/// The guard has just restarted the stream (Play, then SetCurrentPosition) when the program
/// stalls for 2.5 s (a page just shown), with half a second or so written ahead; then it
/// decodes 6 s at once. The restarted buffer must stay held to what was written
/// (`Buffer::stays_streaming`): played through what it played before, the cursor ran ~2 s past
/// written, the guard stopped it, and SMUSH's next Lock asked for more than the buffer
/// (DSERR_INVALIDPARAM, with the buffer stopped: fix-5's play == write refusal).
#[test]
fn smush_stall_after_guard_restart_holds() {
    in_own_process(
        concat!(module_path!(), "::smush_stall_after_guard_restart_holds"),
        || {
            let mut sim = Sim::new();
            let mut s = start(&mut sim);
            let r = (|| {
                run(&mut sim, &mut s, 3000, 70, BPS)?;
                run(&mut sim, &mut s, 6000, 70, BPS / 2)?;
                // On to the frame that restarts it.
                let restarts = s.restarts;
                while s.restarts == restarts {
                    run(&mut sim, &mut s, 70, 70, BPS / 2)?;
                }
                assert!(!s.stopped);
                idle(&mut sim, 2500);
                // The hold Play kept is what held it: logged once, for hosted runs to count.
                assert!(lock().buffers.get(&THIS).is_some_and(|b| b.kept_logged));
                s.queued += 6 * BPS;
                run(&mut sim, &mut s, 15_000, 70, BPS)
            })();
            check(&s, r);
        },
    );
}

/// The escape in `Buffer::stays_streaming`: a streaming buffer stopped and then written whole
/// while stopped (a looping buffer reused for a new sound) is played again as any looping
/// buffer, with no hold: the mixer thread alone carries it past the loop's end, with no Unlock
/// after Play and no polls.
// Wine: dlls/dsound/mixer.c DSOUND_MixInBuffer mixes whatever a playing looping buffer holds,
// round and round; buffer.c Play and Stop keep its data.
#[test]
fn restart_after_whole_refill_loops_freely() {
    in_own_process(
        concat!(module_path!(), "::restart_after_whole_refill_loops_freely"),
        || {
            let mut sim = Sim::new();
            if let Some(b) = lock().buffers.get_mut(&THIS) {
                // Streaming (refilled as it played), little written ahead.
                (b.playing, b.looping, b.refills, b.ahead) = (true, true, 5, 100.0);
                (b.cursor, b.mixed) = (50_000.0, 50_000.0);
            }
            let ctx = &mut sim.ctx;
            assert_eq!(IDirectSoundBuffer::Stop(ctx, THIS), DS_OK);
            assert_eq!(
                IDirectSoundBuffer::Lock(
                    ctx,
                    THIS,
                    0,
                    SIZE,
                    OUT,
                    OUT + 4,
                    OUT + 8,
                    OUT + 12,
                    DSBLOCK::empty()
                ),
                DS_OK
            );
            let [p1, b1, p2, b2] = [0, 4, 8, 12].map(|o| ctx.memory.read::<u32>(OUT + o));
            assert_eq!(IDirectSoundBuffer::Unlock(ctx, THIS, p1, b1, p2, b2), DS_OK);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 1), DS_OK);
            idle(&mut sim, 7000);
            let mixed = lock().buffers.get(&THIS).map_or(0.0, |b| b.mixed);
            let frames = f64::from(SIZE / 4);
            assert!(
                mixed > frames * 1.2,
                "mixed {mixed:.0} frames of a {frames:.0}-frame loop in 7 s"
            );
        },
    );
}
