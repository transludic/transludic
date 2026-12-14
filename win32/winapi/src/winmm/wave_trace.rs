// SPDX-License-Identifier: Apache-2.0
//! THESEUS_WAVEOUT_TRACE=1: what waveOut does, for a stall seen only on a hosted page (issue
//! 1668). Opens (and the device a reopen replaces), closes, resets and pauses as they happen; a
//! mixer thread's end, with the blocks it leaves undone (their WHDR_INQUEUE stays set, so a
//! waveOutWrite of them again fails WAVERR_STILLPLAYING); and once a second, from the mixer
//! thread and from waveOutWrite (so a stuck mixer thread still shows), the counters below.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_WAVEOUT_TRACE").as_deref() == Some("1"))
}

/// Counters since the start (all opens): waveOutWrite calls accepted, and refused as
/// WAVERR_STILLPLAYING, WAVERR_UNPREPARED or MMSYSERR_INVALHANDLE; blocks the mixer threads
/// received, and reported done; the mixer threads' passes; the open number (1 = the first).
pub static WRITTEN: AtomicU32 = AtomicU32::new(0);
pub static STILL_PLAYING: AtomicU32 = AtomicU32::new(0);
pub static UNPREPARED: AtomicU32 = AtomicU32::new(0);
pub static INVALID: AtomicU32 = AtomicU32::new(0);
pub static RECEIVED: AtomicU32 = AtomicU32::new(0);
pub static DONE: AtomicU32 = AtomicU32::new(0);
pub static PASSES: AtomicU32 = AtomicU32::new(0);
pub static OPENS: AtomicU32 = AtomicU32::new(0);
/// The open mixer thread's view at its last pass: its open number, its stream's id (the web's
/// ring address), queued bytes, whether the host plays it, blocks in its queue.
pub static OPEN_NO: AtomicU32 = AtomicU32::new(0);
pub static STREAM: AtomicU32 = AtomicU32::new(0);
pub static QUEUED: AtomicU32 = AtomicU32::new(0);
pub static PLAYING: AtomicU32 = AtomicU32::new(0);
pub static PENDING: AtomicU32 = AtomicU32::new(0);
/// When the last line was logged (host ms + 1; 0: never).
static LAST: AtomicU32 = AtomicU32::new(0);

pub fn count(c: &AtomicU32) {
    if on() {
        c.fetch_add(1, Relaxed);
    }
}

/// The once-a-second line, if a second has passed since the last (`from`: who noticed).
pub fn tick(from: &str) {
    if !on() {
        return;
    }
    let now = host::host().time().wrapping_add(1);
    let last = LAST.load(Relaxed);
    if last != 0 && now.wrapping_sub(last) < 1000 {
        return;
    }
    if LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let l = |c: &AtomicU32| c.load(Relaxed);
    log::warn!(
        "waveOut trace ({from}): open #{} stream {:#x} queued {} B playing {} pending {} | \
         written {} still-playing {} unprepared {} invalid {} | received {} done {} passes {}",
        l(&OPEN_NO),
        l(&STREAM),
        l(&QUEUED),
        l(&PLAYING),
        l(&PENDING),
        l(&WRITTEN),
        l(&STILL_PLAYING),
        l(&UNPREPARED),
        l(&INVALID),
        l(&RECEIVED),
        l(&DONE),
        l(&PASSES),
    );
}

/// An event, logged as it happens.
pub fn event(args: std::fmt::Arguments) {
    if on() {
        log::warn!("waveOut trace: {args}");
    }
}
