// SPDX-License-Identifier: LGPL-2.1-or-later
//! Checks ported from Wine 12's dlls/winmm/tests/wave.c (wave_out_test_deviceOut's header-flag
//! and volume checks, check_position's format rules, test_multiple_waveopens' caps of an open
//! handle, the DRVM_MAPPER messages): the expected values are Wine's.
// provenance-file: wine-data dlls/winmm/tests/wave.c (LGPL-2.1-or-later)

use super::*;
use crate::test_util::{context, in_own_process};

const HDR: u32 = 0x3000;
const WHDR_DONE: u32 = 1;
const WHDR_PREPARED: u32 = 2;
const WHDR_INQUEUE: u32 = 0x10;

/// An open device as waveOutOpen leaves it (no mixer thread), 22050 Hz 16-bit stereo; the
/// receiver keeps the queue open.
fn open(played: u32) -> std::sync::mpsc::Receiver<u32> {
    let (sender, receiver) = std::sync::mpsc::channel::<u32>();
    let position = Position {
        played: std::sync::atomic::AtomicU32::new(played),
        paused: Default::default(),
        sample_rate: 22050,
        bytes_per_sec: 22050 * 4,
        block_align: 4,
    };
    state().wave = Some(State {
        sender,
        notify: Notify::None,
        device: 0,
        volume: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
        reset: std::sync::Arc::default(),
        closed: std::sync::Arc::default(),
        position: std::sync::Arc::new(position),
    });
    receiver
}

fn flags(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(HDR + 16)
}

// provenance: wine-data dlls/winmm/tests/wave.c wave_out_test_deviceOut
/// Prepare, write and unprepare set and clear the header flags as Wine's checks expect.
#[test]
fn header_flags_as_wine() {
    in_own_process(concat!(module_path!(), "::header_flags_as_wine"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let _queue = open(0);
        ctx.memory
            .write::<[u32; 8]>(HDR, [0x4000, 64, 0, 0, 0, 0, 0, 0]);
        assert_eq!(waveOutWrite(ctx, HWO, HDR, 32), 34); // WAVERR_UNPREPARED
        assert_eq!(waveOutPrepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(waveOutWrite(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), WHDR_PREPARED | WHDR_INQUEUE);
        assert_eq!(waveOutWrite(ctx, HWO, HDR, 32), 33); // WAVERR_STILLPLAYING
        assert_eq!(flags(ctx), WHDR_PREPARED | WHDR_INQUEUE);
        assert_eq!(waveOutUnprepareHeader(ctx, HWO, HDR, 32), 33);

        // The tail of wave_out_test_deviceOut, from an unprepared header.
        ctx.memory.write::<u32>(HDR + 16, 0);
        assert_eq!(waveOutUnprepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), 0);
        ctx.memory.write::<u32>(HDR + 16, WHDR_DONE);
        assert_eq!(waveOutUnprepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), WHDR_DONE);
        ctx.memory.write::<u32>(HDR + 16, WHDR_DONE | WHDR_INQUEUE);
        assert_eq!(waveOutPrepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), WHDR_PREPARED);
        ctx.memory
            .write::<u32>(HDR + 16, WHDR_PREPARED | WHDR_INQUEUE);
        assert_eq!(waveOutPrepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), WHDR_PREPARED | WHDR_INQUEUE);
        ctx.memory.write::<u32>(HDR + 16, WHDR_PREPARED);
        assert_eq!(waveOutUnprepareHeader(ctx, HWO, HDR, 32), 0);
        assert_eq!(flags(ctx), 0);
        state().wave = None;
    });
}

// provenance: wine-data dlls/winmm/tests/wave.c check_position, wave_out_test_deviceOut
/// waveOutGetPosition's sizes and formats (every format but TIME_SAMPLES comes back as
/// TIME_BYTES), waveOutGetVolume's NULL, and the caps of an open handle.
#[test]
fn position_volume_caps_as_wine() {
    in_own_process(
        concat!(module_path!(), "::position_volume_caps_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let _queue = open(8820); // 2205 frames
            let mmt = 0x3100;
            ctx.memory.write::<[u32; 3]>(mmt, [4, 0, 0]);
            assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 11), 1); // MMSYSERR_ERROR
            assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 0), 11);
            assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 13), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(mmt), [4, 8820]);
            ctx.memory.write::<u32>(mmt, 2); // TIME_SAMPLES
            assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 12), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(mmt), [2, 2205]);
            for kind in [1u32, 8, 0x10, 0x20] {
                // TIME_MS, TIME_SMPTE, TIME_MIDI, TIME_TICKS
                ctx.memory.write::<u32>(mmt, kind);
                assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 12), 0);
                assert_eq!(ctx.memory.read::<[u32; 2]>(mmt), [4, 8820]);
            }
            assert_eq!(waveOutGetPosition(ctx, 7, mmt, 12), 5);

            assert_eq!(waveOutGetVolume(ctx, HWO, 0), 11);
            assert_eq!(waveOutGetVolume(ctx, HWO, 0x3200), 0);
            assert_eq!(ctx.memory.read::<u32>(0x3200), u32::MAX);

            // An open handle instead of a device id; the mapper; past the devices.
            assert_eq!(waveOutGetDevCapsW(ctx, HWO, 0x3300, 84), 0);
            assert_eq!(ctx.memory.read::<u16>(0x3300 + 76), 2); // wChannels
            assert_eq!(waveOutGetDevCapsW(ctx, WAVE_MAPPER, 0x3300, 84), 0);
            assert_eq!(waveOutGetDevCapsW(ctx, WAVE_MAPPER, 0, 84), 11);
            state().wave = None;
            assert_eq!(waveOutGetDevCapsA(ctx, 2, 0x3300, 52), 2);
            assert_eq!(waveOutGetDevCapsW(ctx, HWO, 0x3300, 84), 2);
        },
    );
}

// provenance: wine-data dlls/winmm/tests/wave.c wave_out_tests (DRVM_MAPPER messages)
/// The mapper's preferred and voice-communication devices: device 0, status 0; either pointer
/// missing is MMSYSERR_INVALPARAM.
#[test]
fn mapper_messages_as_wine() {
    let mut ctx = context();
    let ctx = &mut ctx;
    for msg in [0x2015, 0x2017] {
        ctx.memory.write::<[u32; 2]>(0x3000, [7, 7]);
        assert_eq!(waveOutMessage(ctx, WAVE_MAPPER, msg, 0x3000, 0x3004), 0);
        assert_eq!(ctx.memory.read::<[u32; 2]>(0x3000), [0, 0]);
        assert_eq!(waveOutMessage(ctx, WAVE_MAPPER, msg, u32::MAX, 0), 11);
        assert_eq!(waveOutMessage(ctx, WAVE_MAPPER, msg, 0, 0x3004), 11);
    }
    assert_eq!(waveOutMessage(ctx, WAVE_MAPPER, 0x0805, 0, 0), 0);
}

// Wine: dlls/winmm/waveform.c waveOutWrite (WINMM_ValidateAndLock first; uSize never checked).
/// Issue 0943: a bad handle is MMSYSERR_INVALHANDLE even with a bad header; on an open device a
/// prepared header is queued whatever uSize says.
#[test]
fn write_checks_the_handle_first_and_not_the_size() {
    in_own_process(
        concat!(
            module_path!(),
            "::write_checks_the_handle_first_and_not_the_size"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            assert_eq!(waveOutWrite(ctx, 7, 0xffff_fff0, 32), 5);
            let _queue = open(0);
            assert_eq!(waveOutWrite(ctx, 7, HDR, 32), 5);
            ctx.memory
                .write::<[u32; 8]>(HDR, [0x4000, 64, 0, 0, WHDR_PREPARED, 0, 0, 0]);
            assert_eq!(waveOutWrite(ctx, HWO, HDR, 0), 0);
            assert_eq!(flags(ctx), WHDR_PREPARED | WHDR_INQUEUE);
            state().wave = None;
        },
    );
}

// Wine: dlls/winmm/waveform.c WINMM_FramesToMMTime (MulDiv rounds to the nearest)
/// Issue 0945: TIME_BYTES rounds as MulDiv does: 1 frame at 3 Hz and 2 bytes a second is 0.67
/// bytes, which is 1 (truncated, 0).
#[test]
fn position_bytes_round_as_muldiv() {
    in_own_process(
        concat!(module_path!(), "::position_bytes_round_as_muldiv"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
            state().wave = Some(State {
                sender,
                notify: Notify::None,
                device: 0,
                volume: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
                reset: std::sync::Arc::default(),
                closed: std::sync::Arc::default(),
                position: std::sync::Arc::new(Position {
                    played: std::sync::atomic::AtomicU32::new(1),
                    paused: Default::default(),
                    sample_rate: 3,
                    bytes_per_sec: 2,
                    block_align: 1,
                }),
            });
            let mmt = 0x3100;
            ctx.memory.write::<[u32; 3]>(mmt, [4, 0, 0]);
            assert_eq!(waveOutGetPosition(ctx, HWO, mmt, 12), 0);
            assert_eq!(ctx.memory.read::<[u32; 2]>(mmt), [4, 1]);
            state().wave = None;
        },
    );
}

// Wine: dlls/winmm/waveform.c waveOutPause, waveOutRestart (WINMM_ValidateAndLock:
// MMSYSERR_INVALHANDLE; else MMSYSERR_NOERROR)
/// Pause and restart: a bad handle is MMSYSERR_INVALHANDLE; on the open device they succeed and
/// pause/resume the mixer's feed.
#[test]
fn pause_and_restart() {
    in_own_process(concat!(module_path!(), "::pause_and_restart"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        assert_eq!(waveOutPause(ctx, HWO), 5);
        assert_eq!(waveOutRestart(ctx, HWO), 5);
        let _queue = open(0);
        assert_eq!(waveOutPause(ctx, 7), 5);
        assert_eq!(waveOutPause(ctx, HWO), 0);
        let paused = |_: ()| {
            state()
                .wave
                .as_ref()
                .is_some_and(|w| w.position.paused.load(std::sync::atomic::Ordering::Acquire))
        };
        assert!(paused(()));
        assert_eq!(waveOutRestart(ctx, HWO), 0);
        assert!(!paused(()));
        // A reset after a pause stops the device, and what is written next plays (Wine:
        // WINMM_Reset, then WOD_PushData starts the stream again).
        assert_eq!(waveOutPause(ctx, HWO), 0);
        assert_eq!(waveOutReset(ctx, HWO), 0);
        assert!(!paused(()));
        state().wave = None;
    });
}
