//! waveOutPause/waveOutRestart. The expected values come from Wine's dlls/winmm/waveform.c
//! (waveOutPause/waveOutRestart: MMSYSERR_NOERROR for the open device, MMSYSERR_INVALHANDLE for a
//! handle that isn't one, WINMM_ValidateAndLock).

use super::wave::*;

#[test]
fn pause_restart() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pause_restart"), || {
        let mut ctx = crate::test_util::context_of(0x1000);
        let ctx = &mut ctx;
        assert_eq!(waveOutPause(ctx, 1), 5);
        assert_eq!(waveOutRestart(ctx, 1), 5);
        let paused = open_for_test();
        assert_eq!(waveOutPause(ctx, 1), 0);
        assert!(paused.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(waveOutRestart(ctx, 1), 0);
        assert!(!paused.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(waveOutRestart(ctx, 1), 0, "not paused: nothing to do");
        assert_eq!(waveOutPause(ctx, 2), 5);

        // Wine's WINMM_Reset stops the device; the next write starts it: a reset ends a pause.
        assert_eq!(waveOutPause(ctx, 1), 0);
        assert_eq!(waveOutReset(ctx, 1), 0);
        assert!(!paused.load(std::sync::atomic::Ordering::Acquire));
    });
}

/// timeBeginPeriod/timeEndPeriod: Wine's dlls/kernel32/sync.c (TIMERR_NOCANDO, 97, outside
/// 1..=65535; else TIMERR_NOERROR, which dlls/winmm/tests/timer.c expects for a real period).
#[test]
fn time_period() {
    let mut ctx = crate::test_util::context_of(0x1000);
    let ctx = &mut ctx;
    for (p, r) in [(0, 97), (1, 0), (15, 0), (65535, 0), (65536, 97)] {
        assert_eq!(super::timeBeginPeriod(ctx, p), r, "{p}");
        assert_eq!(super::timeEndPeriod(ctx, p), r, "{p}");
    }
}
