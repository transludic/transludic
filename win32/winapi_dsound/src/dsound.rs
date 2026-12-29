// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// gains_3d follows Wine's DSOUND_Calc3DBuffer; the rest is this project's. See NOTICE and
// doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dsound/sound3d.c:
//   Copyright 1998 Marcus Meissner
//   Copyright 1998 Rob Riggs
//   Copyright 2000-2001 TransGaming Technologies, Inc.
//   Copyright 2002-2003 Rok Mandeljc <rok.mandeljc@gimb.org>
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! DirectSound, backed by a software mixer.
//!
//! Apps expect many independent sound buffers playing at once, each with its
//! own format, rate, volume and pan, while the host gives us a single output
//! stream. So buffers here are just PCM in guest memory plus a playback
//! cursor, and [`pump`] mixes whatever is playing into the host stream.
//!
//! Nothing drives the mixer on its own: `pump` is called from the places the
//! app passes through anyway — the message pump, ddraw's presentation, and the
//! DirectSound calls that report playback progress. That last one matters:
//! a game that waits for a sound to finish by polling GetStatus never pumps
//! messages meanwhile, and would wait forever on playback that only advanced
//! when it moved on.
//!
//! Besides, a mixer thread of its own tops the queue up every few milliseconds (see
//! `start_mixer`), as DirectSound's own mixer runs beside the program: a program drawing a frame
//! in 70-500 ms (Blood Money on an iPad) otherwise passes `pump` too rarely and its music and
//! speech starve. It leaves programs that mix from a timer callback to `pump`, which runs the
//! callbacks before each chunk.

use crate::fxhash::FxHashMap as HashMap;
use std::sync::Mutex;

use runtime::{Context, Memory};
use zerocopy::FromBytes;

use crate::{
    com::{self, com_methods},
    dllexport::win32flags,
    heap::Heap,
    locked_state::LockedState,
    resample::{self, Filter},
};

/// Set THESEUS_DSOUND_WAV to a path to dump the mixed output there, for
/// checking what the mixer actually produced.
fn wav_debug_path() -> Option<String> {
    envvar::var("THESEUS_DSOUND_WAV").ok()
}

/// Host mix rate, in stereo i16.
const HOST_RATE: u32 = 44100;

/// The most a looping buffer's play cursor reports behind the mixer's read position, in ms
/// (see `Buffer::positions`): a few ms, as hardware reports, however much the host has queued.
const PLAY_LAG_MS: f64 = 10.0;
/// Most stereo frames produced per mixer chunk (~23ms). Programs that stream into a buffer
/// write ahead of the write cursor by their latency (Galaxy: 40 ms by default), and the mixer
/// runs their timers before each chunk (see `pump`), so a chunk must stay shorter than that.
const CHUNK_FRAMES: usize = 1024;
/// How near its end a mixer chunk may leave a one-shot and still end it (`Buffer::mix`): the
/// notify Windows was seen to signal together with the stop sits 4 bytes before the end
/// (dsound.c test_notifications_noloop).
const END_SLACK_BYTES: u32 = 4;
/// Safety cap on chunks produced in a single pump, in case a buffer is
/// misconfigured and the queue never fills.
const MAX_CHUNKS_PER_PUMP: usize = 12;

/// How far ahead of playback the host queue is kept, in bytes: the longest gap between pumps
/// (about a frame of the game) that plays without a dropout. THESEUS_AUDIO_MS sets it in
/// milliseconds (default 100); sounds start this much late.
fn target_queue_bytes() -> u32 {
    static BYTES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BYTES.get_or_init(|| {
        let ms = host::env_var("THESEUS_AUDIO_MS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(100u32);
        ms.clamp(10, 1000) * HOST_RATE / 1000 * HOST_FRAME_BYTES
    })
}
/// Bytes per stereo i16 frame.
const HOST_FRAME_BYTES: u32 = 4;

const fn make_dserror(code: u32) -> u32 {
    (1 << 31) | (0x878 << 16) | code
}

const DS_OK: u32 = 0;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// Wine: include/dsound.h.
const DSSCL_WRITEPRIMARY: u32 = 4;
#[allow(dead_code)]
const DSERR_NODRIVER: u32 = make_dserror(120);
const DSERR_INVALIDPARAM: u32 = 0x80070057;
/// DSERR_UNSUPPORTED is E_NOTIMPL (include/dsound.h).
const DSERR_UNSUPPORTED: u32 = 0x80004001;
const DSERR_INVALIDCALL: u32 = make_dserror(50);
const DSERR_ALREADYINITIALIZED: u32 = make_dserror(130);
const DSERR_CONTROLUNAVAIL: u32 = make_dserror(30);
const DSERR_UNINITIALIZED: u32 = make_dserror(170);
const DSERR_PRIOLEVELNEEDED: u32 = make_dserror(70);

#[path = "dsound_wine.rs"]
mod wine;
use wine::check_desc;
#[path = "dsound_device.rs"]
pub(crate) mod device;

/// DSBVOLUME/DSBPAN are in hundredths of a decibel of attenuation, with 0 as
/// full volume and -10000 as silence.
const DSBVOLUME_MIN: i32 = -10000;

/// Convert an attenuation in hundredths of a decibel to an amplitude factor.
fn gain(hundredths_db: i32) -> f32 {
    if hundredths_db <= DSBVOLUME_MIN {
        return 0.0;
    }
    10f32.powf(hundredths_db as f32 / 2000.0)
}

/// DirectSound 3D (IDirectSound3DBuffer, IDirectSound3DListener in dsound8.rs): a CTRL3D
/// buffer's position against the listener's sets its loudness and its balance, as Wine's
/// dsound does (sound3d.c, DSOUND_Calc3DBuffer): attenuation by the distance squared past the
/// minimum distance (scaled by the rolloff factor), silence past the maximum distance for a
/// MUTE3DATMAXDISTANCE buffer, the cone's outside volume, and a constant-power pan between the
/// two speakers by the sound's direction. Doppler isn't modelled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Params3d {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub inside_cone: u32,
    pub outside_cone: u32,
    pub cone_orientation: [f32; 3],
    pub cone_outside_volume: i32,
    pub min_distance: f32,
    pub max_distance: f32,
    pub mode: u32,
}

pub(crate) const DS3DMODE_NORMAL: u32 = 0;
pub(crate) const DS3DMODE_HEADRELATIVE: u32 = 1;
#[allow(dead_code)] // (tests)
pub(crate) const DS3DMODE_DISABLE: u32 = 2;

// provenance-begin: wine-data/fact dlls/dsound/sound3d.c / include/dsound.h DS3D_DEFAULT* constants (borderline: see plans/PROVENANCE_INVENTORY.md)
impl Default for Params3d {
    fn default() -> Self {
        Params3d {
            position: [0.0; 3],
            velocity: [0.0; 3],
            inside_cone: 360,
            outside_cone: 360,
            cone_orientation: [0.0, 0.0, 1.0],
            cone_outside_volume: 0,
            min_distance: 1.0,
            max_distance: 1e9,
            mode: DS3DMODE_NORMAL,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Listener3d {
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub front: [f32; 3],
    pub top: [f32; 3],
    pub distance_factor: f32,
    pub rolloff_factor: f32,
    pub doppler_factor: f32,
}

impl Default for Listener3d {
    fn default() -> Self {
        Listener3d {
            position: [0.0; 3],
            velocity: [0.0; 3],
            front: [0.0, 0.0, 1.0],
            top: [0.0, 1.0, 0.0],
            distance_factor: 1.0,
            rolloff_factor: 1.0,
            doppler_factor: 1.0,
        }
    }
}
// provenance-end

/// A 3D buffer's parameters: in effect, and set with DS3D_DEFERRED for the listener's
/// CommitDeferredSettings.
#[derive(Clone, Copy, Default)]
struct Buffer3d {
    params: Params3d,
    pending: Option<Params3d>,
}

// provenance-begin: wine-port dlls/dsound/sound3d.c VectorBetweenTwoPoints, ScalarProduct, VectorProduct (lines 62-97, 137-153) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
// provenance-end

// provenance: wine-port dlls/dsound/sound3d.c AngleBetweenVectorsRad (lines 108-129) (LGPL-2.1-or-later)
fn angle(a: [f32; 3], b: [f32; 3]) -> f32 {
    let m = (dot(a, a) * dot(b, b)).sqrt();
    if m == 0.0 {
        return 0.0;
    }
    (dot(a, b) / m).clamp(-1.0, 1.0).acos()
}

// provenance: wine-port dlls/dsound/sound3d.c [DSOUND_Calc3DBuffer] (LGPL-2.1-or-later)
/// The left and right amplitude factors a 3D buffer's position gives it (on top of its own
/// volume, its pan unused), or None with 3D processing disabled (its volume and pan as set).
fn gains_3d(p: &Params3d, l: &Listener3d, mute_at_max: bool) -> Option<(f32, f32)> {
    let d = match p.mode {
        DS3DMODE_NORMAL => sub(p.position, l.position),
        DS3DMODE_HEADRELATIVE => p.position,
        _ => return None,
    };
    let d = if d.iter().any(|v| v.is_nan()) {
        [0.0; 3]
    } else {
        d
    };
    let min = if p.min_distance > 0.0 {
        p.min_distance
    } else {
        1.0
    };
    let mut distance = dot(d, d).sqrt();
    if distance > p.max_distance {
        if mute_at_max {
            return Some((0.0, 0.0));
        }
        distance = p.max_distance;
    }
    distance = distance.max(min);
    distance = min + (distance - min) * l.rolloff_factor;
    // -20 log10(distance / min) dB: amplitude min / distance.
    let mut amp = (min / distance).min(1.0);
    // (Cones only with inside <= outside: f32::clamp below wants min <= max.)
    if p.cone_orientation != [0.0; 3] && p.inside_cone < p.outside_cone {
        let a = angle(p.cone_orientation, [-d[0], -d[1], -d[2]]).to_degrees();
        let inside = (p.inside_cone / 2) as f32;
        let mut outside = (p.outside_cone / 2) as f32;
        if outside == inside {
            outside += 1.0;
        }
        let a = a.max(inside).min(outside);
        let cone = (a - inside) / (outside - inside) * p.cone_outside_volume as f32;
        amp *= gain(cone.round() as i32);
    }
    // The direction: -pi/2 left, 0 ahead, pi/2 right; behind wraps round to the other side.
    let az = if d == [0.0; 3] {
        0.0
    } else {
        let left = cross(l.front, l.top);
        let mut a = angle(left, d);
        if angle(l.front, d) > std::f32::consts::FRAC_PI_2 {
            a = -a;
        }
        a -= std::f32::consts::FRAC_PI_2;
        if a < -std::f32::consts::PI {
            a += 2.0 * std::f32::consts::PI;
        }
        a
    };
    use std::f32::consts::{FRAC_PI_2, PI};
    let (left, right) = if (-FRAC_PI_2..FRAC_PI_2).contains(&az) {
        let t = (az + FRAC_PI_2) / PI;
        ((1.0 - t).sqrt(), t.sqrt())
    } else {
        // Behind: from the right speaker round to the left.
        let az = if az < -FRAC_PI_2 { az + 2.0 * PI } else { az };
        let t = (az - FRAC_PI_2) / PI;
        (t.sqrt(), (1.0 - t).sqrt())
    };
    // Any settings the guest gave (Wine stores them unchecked): no NaN or infinity reaches the mix.
    let finite = |g: f32| if g.is_finite() { g } else { 0.0 };
    Some((finite(amp * left), finite(amp * right)))
}

#[derive(Clone, Copy)]
struct WaveFormat {
    channels: u32,
    bits: u32,
    rate: u32,
    /// IEEE float samples (WAVE_FORMAT_IEEE_FLOAT, or an extensible one with that SubFormat).
    float: bool,
}

impl Default for WaveFormat {
    fn default() -> Self {
        WaveFormat {
            channels: 2,
            bits: 16,
            rate: 44100,
            float: false,
        }
    }
}

impl WaveFormat {
    fn from_wave(fmt: &WAVEFORMATEX) -> Self {
        WaveFormat {
            channels: fmt.nChannels.max(1) as u32,
            bits: if fmt.wBitsPerSample == 0 {
                8
            } else {
                fmt.wBitsPerSample as u32
            },
            rate: fmt.nSamplesPerSec.max(1),
            float: fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT,
        }
    }

    /// Whether the mixer reads its samples: 8-, 16-, 24- and 32-bit integer PCM and 32-bit
    /// float, as Wine's mixer does (dlls/dsound/mixer.c get8/get16/get24/get32/getieee32).
    fn mixable(&self) -> bool {
        if self.float {
            self.bits == 32
        } else {
            matches!(self.bits, 8 | 16 | 24 | 32)
        }
    }

    fn frame_bytes(&self) -> u32 {
        self.channels * (self.bits / 8).max(1)
    }
}

/// THESEUS_DSOUND_TRACE=1: per-buffer counters, logged every 2 s for the buffers that did
/// anything (see `trace_report`), and a line at each Play and Release of a buffer. On the web the
/// lines also go to the program's console, which ?telemetry posts, so a device's run shows which
/// step loses a sound: never created, written with silence, or not mixed.
#[derive(Default, Clone, Copy)]
struct Trace {
    plays: u32,
    stops: u32,
    locks: u32,
    unlocked_bytes: u64,
    unlocked_nonzero: u64,
    mixed: u64,
    mixed_nonzero: u64,
    peak: f32,
    set_pos: u32,
    /// THESEUS_DSOUND_POSLOG: GetCurrentPosition calls since the last Play, when the last Play
    /// was (host ms), the last answer, and how many calls in a row gave it.
    polls: u32,
    play_ms: u32,
    last_pos: (u32, u32),
    same: u32,
}

/// THESEUS_DSOUND_HIST=1 (issue 2147): a streaming buffer's cursors over time. Each Play, Stop
/// and SetCurrentPosition, and each GetCurrentPosition whose play cursor stepped back or jumped
/// forward more than a quarter of a second, is logged with the buffer's state; and once a
/// second (host clock) what each side did since: polls, source frames the mixer thread and the
/// program's pumps mixed, frames held for want of written data, bytes unlocked.
#[derive(Default, Clone, Copy)]
struct Hist {
    /// Host ms of the last summary line (None before the first look).
    since: Option<u32>,
    polls: u32,
    /// The play cursor GetCurrentPosition last reported (None before the first).
    last_play: Option<u32>,
    mix_thread: f64,
    mix_app: f64,
    held: f64,
    unlocked: u64,
    locks: u32,
}

/// What a buffer's program wrote into it since its creation (THESEUS_DSOUND_TRACE): bytes, and
/// an FNV-1a hash of the first `Written::HASHED` of them, to compare one sound's samples between
/// a native and a web run. (How much is written past the sound's end depends on timing, so the
/// hash leaves that out.)
#[derive(Default, Clone, Copy)]
struct Written {
    bytes: u64,
    hash: u32,
}

impl Written {
    const HASHED: u64 = 256 << 10;

    fn add(&mut self, data: &[u8]) {
        let mut hash = if self.bytes == 0 {
            0x811c9dc5
        } else {
            self.hash
        };
        let room = Self::HASHED.saturating_sub(self.bytes) as usize;
        for &b in &data[..data.len().min(room)] {
            hash = (hash ^ b as u32).wrapping_mul(0x01000193);
        }
        self.hash = hash;
        self.bytes += data.len() as u64;
    }
}

fn trace_line(text: String) {
    // On the web, the program's console also reaches ?telemetry (web/telemetry.ts).
    #[cfg(target_arch = "wasm32")]
    host::host().console_write(format!("{text}\n").as_bytes());
    log::info!("{text}");
}

/// THESEUS_DSOUND_POSLOG=1: what GetCurrentPosition answers. For each sound, the first calls
/// after its Play (ms since Play, play/write, playing, the host's queue); and a line once a buffer
/// has given the same answer to 1000 calls in a row (a program spinning on a cursor that doesn't
/// move).
fn poslog() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DSOUND_POSLOG").as_deref() == Some("1"))
}

/// THESEUS_DSOUND_HIST=1: see `Hist`.
fn histlog() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DSOUND_HIST").as_deref() == Some("1"))
}

/// Note a GetCurrentPosition answer in the buffer's `Hist`, logging a play cursor that stepped
/// back or jumped forward more than a quarter of a second since the last answer.
fn hist_position(id: u32, b: &mut Buffer, play: u32, queued: u32, now: u32) {
    b.hist.polls = b.hist.polls.saturating_add(1);
    if let Some(last) = b.hist.last_play.replace(play)
        && b.playing
    {
        let quarter = b.format.rate.saturating_mul(b.format.frame_bytes()) >> 2;
        let step = play
            .wrapping_add(b.size)
            .wrapping_sub(last)
            .checked_rem(b.size)
            .unwrap_or(0);
        if play < last || step > quarter {
            log::info!(
                "dsound hist {id:#x} t{now}: play {last} -> {play}{} | {}",
                if play < last {
                    " (back or wrapped)"
                } else {
                    ""
                },
                b.hist_state(queued)
            );
        }
    }
}

fn log_position(id: u32, b: &mut Buffer, pos: (u32, u32), queued: u32, now: u32) {
    let t = &mut b.trace;
    t.polls = t.polls.saturating_add(1);
    if pos == t.last_pos {
        t.same = t.same.saturating_add(1);
    } else {
        t.last_pos = pos;
        t.same = 1;
    }
    if t.polls <= 6 || t.same == 1000 || (t.same > 1000 && t.same.is_power_of_two()) {
        log::info!(
            "dsound pos {id:#x}: {} B {} Hz {}: +{} ms poll {}, play {} write {}, {}, cursor {:.0}, mixed {:.0}, host queued {queued}, same x{}",
            b.size,
            b.format.rate,
            if b.looping { "loop" } else { "once" },
            now.wrapping_sub(t.play_ms),
            t.polls,
            pos.0,
            pos.1,
            if b.playing { "playing" } else { "stopped" },
            b.cursor,
            b.mixed,
            t.same,
        );
    }
}

/// Whether GetCurrentPosition at host time `now` (ms) pumps the mixer: once per ms, the first
/// call in it (see GetCurrentPosition).
fn position_pump_due(now: u32) -> bool {
    static PUMPED_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);
    PUMPED_MS.swap(now, std::sync::atomic::Ordering::Relaxed) != now
}

// provenance: wine-informed dlls/dsound/buffer.c IDirectSoundNotifyImpl_SetNotificationPositions
/// IDirectSoundNotify::SetNotificationPositions for `buffer`: the positions replace any set
/// before, sorted with DSBPN_OFFSETSTOP ones first, then by offset; none clears them. False if
/// `buffer` is gone.
// Wine: dlls/dsound/buffer.c IDirectSoundNotifyImpl_SetNotificationPositions (a copy, qsort
// with notify_compar); offsets aren't checked, nor whether the buffer plays
pub(crate) fn set_notifies(buffer: u32, mut positions: Vec<(u32, u32)>) -> bool {
    positions.sort_by_key(|&(o, _)| (o != DSBPN_OFFSETSTOP, o));
    let mut state = lock();
    let Some(b) = state.buffers.get_mut(&buffer) else {
        return false;
    };
    b.notifies = positions;
    true
}

/// IDirectSoundNotify's offset that means "when the buffer stops".
pub(crate) const DSBPN_OFFSETSTOP: u32 = u32::MAX;

// provenance: wine-informed dlls/dsound/mixer.c DSOUND_CheckEvent
/// The events of `notifies` (as SetNotificationPositions sorted them) whose offsets a mix of `len`
/// bytes from byte `pos` passed, in a `buflen`-byte buffer: [pos, pos + len), wrapping round.
// Wine: dlls/dsound/mixer.c DSOUND_CheckEvent (offsets >= playpos and < playpos + len; past the
// end, those below (playpos + len) % buflen too), called by DSOUND_MixInBuffer with the mix
// position before and after
fn notify_crossed(notifies: &[(u32, u32)], pos: u32, len: u32, buflen: u32) -> Vec<u32> {
    let end = u64::from(pos).saturating_add(u64::from(len));
    let wrapped = end.saturating_sub(u64::from(buflen));
    notifies
        .iter()
        .filter(|&&(o, _)| o != DSBPN_OFFSETSTOP)
        .filter(|&&(o, _)| {
            let o = u64::from(o);
            (o >= u64::from(pos) && o < end) || o < wrapped
        })
        .map(|&(_, e)| e)
        .collect()
}

fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DSOUND_TRACE").as_deref() == Some("1"))
}

struct Buffer {
    /// COM reference count, so a balanced AddRef/Release doesn't free a buffer
    /// the app is still playing.
    refs: u32,
    /// PCM data in guest memory. Zero for the primary buffer, which holds no
    /// samples of its own.
    addr: u32,
    size: u32,
    format: WaveFormat,
    primary: bool,
    caps_flags: DSBCAPS_FLAGS,
    playing: bool,
    looping: bool,
    /// Where the mixer reads next, in source frames; fractional so resampling works. What
    /// was read before it may still be waiting in the host's queue (see `mixed`).
    cursor: f64,
    /// Source frames mixed since Play: the part of what the host has queued that came from
    /// this buffer, at most.
    mixed: f64,
    /// Source frames since Play that the last GetCurrentPosition reported played (`mixed` less
    /// what was behind then): the play cursor never steps back from it while the buffer plays.
    played: f64,
    volume: i32,
    pan: i32,
    /// Unlocks while playing since the last Play: a buffer refilled as it plays (streaming)
    /// once it has more than one. A streaming buffer stopped and played again keeps its count
    /// (`stays_streaming`).
    refills: u32,
    /// Unlocks while playing since the last Play, whatever `stays_streaming` kept: under 2,
    /// the hold is on only because Play kept `refills` (issue 2147), and the first chunk it holds
    /// back then is logged once (`kept_logged`), so a hosted run counts how often it mattered.
    since_play: u32,
    kept_logged: bool,
    /// Source frames the program has written (Unlocks) that the mixer hasn't read yet, at most
    /// the buffer: past them a streaming buffer holds what it played already. An estimate: a
    /// program rewriting a region it wrote before counts it twice.
    ahead: f64,
    trace: Trace,
    /// THESEUS_DSOUND_HIST: see `Hist`.
    hist: Hist,
    written: Written,
    /// For the test bots' `audio` report (bot_report): Plays since creation (never reset), and
    /// the virtual time of its creation.
    plays_total: u32,
    created_ms: u64,
    /// A CTRL3D buffer's 3D parameters, and the amplitudes they give it (see `gains_3d`).
    ds3d: Option<Box<Buffer3d>>,
    gains3d: Option<(f32, f32)>,
    /// IDirectSoundNotify's positions: (offset, event), DSBPN_OFFSETSTOP ones first, then by
    /// offset (SetNotificationPositions).
    notifies: Vec<(u32, u32)>,
    /// Notification events the mixer passed, to be signalled once the dsound lock is let go
    /// (signal_events): signalling under it could wake a thread that takes it (issue 0934).
    events: Vec<u32>,
    /// The rate it was created with: SetFrequency(DSBFREQUENCY_ORIGINAL) goes back to it.
    orig_rate: u32,
    /// The regions Lock handed out and Unlock hasn't taken back, as (offset, bytes): Lock
    /// refuses one overlapping them, Unlock takes them by start pointer, SetFX refuses a buffer
    /// whose samples have one (issue 1338). Windows' tests/dsound.c test_lock; Wine keeps only
    /// a byte count (buffer.c lockedbytes). Empty for the primary buffer, which has no samples.
    locks: Vec<(u32, u32)>,
    /// The format as the program gave it, as Wine's DSOUND_CopyFormat copies it, for GetFormat
    /// (issue 1340); empty when none was given (GetFormat describes `format` then).
    raw_format: Vec<u8>,
    /// A DSBCAPS_LOCDEFER buffer has been placed (AcquireResources or Play): GetStatus reports
    /// DSBSTATUS_LOCSOFTWARE only then (issue 1365; dsound8.c test_AcquireResources, Windows).
    placed: bool,
    /// A one-shot the mixer has read to its end, not yet heard to its end: it still reports
    /// DSBSTATUS_PLAYING (Windows: dsound.c:1108 reads PLAYING right after Play of a 10 ms
    /// one-shot) and holds the notifications of its last mix, until `Ending::at` (State::settle).
    ending: Option<Ending>,
}

/// See `Buffer::ending`.
struct Ending {
    /// Host milliseconds (`ending_clock`) when it is heard to its end, at most PLAY_LAG_MS after
    /// the mixer read it: Wine keeps a one-shot STATE_STOPPING, playing, for one mixing period
    /// more (dlls/dsound/mixer.c cp_fields).
    at: u32,
    /// The notification events its last mix passed (offsets, then DSBPN_OFFSETSTOP), signalled
    /// once it stops: Windows reads it stopped once its end notification fired (dsound.c:1786).
    events: Vec<u32>,
}

/// The clock `Ending::at` is set and checked against: host().time(), in ms. Tests set it
/// (`test_clock`), so how long the machine takes between two calls can't run a one-shot's ending
/// out under them (issue 1656: wall-clock asserts within PLAY_LAG_MS failed under gate load).
fn ending_clock() -> u32 {
    #[cfg(test)]
    if let Some(ms) = test_clock::get() {
        return ms;
    }
    host::host().time()
}

/// A process-wide stand-in for `ending_clock`, for tests run in their own process
/// (test_util::in_own_process): unset, it reads the host's clock.
#[cfg(test)]
pub(crate) mod test_clock {
    use std::sync::atomic::{AtomicU64, Ordering};

    const UNSET: u64 = u64::MAX;
    static NOW: AtomicU64 = AtomicU64::new(UNSET);

    /// Keep the headless stream's drain and kernel waits on virtual time too. The
    /// queue has a known 100 ms target, independent of the player's audio settings.
    pub fn run(test: &str, f: impl FnOnce()) {
        crate::test_util::in_own_process_with_env(
            test,
            &[("THESEUS_VCLOCK", "1"), ("THESEUS_AUDIO_MS", "100")],
            f,
        );
    }

    pub fn get() -> Option<u32> {
        let now = NOW.load(Ordering::Relaxed);
        (now != UNSET).then_some(now as u32)
    }

    /// Hold the clock at `ms` until set again.
    pub fn set(ms: u32) {
        NOW.store(u64::from(ms), Ordering::Relaxed);
    }
}

impl Buffer {
    /// Stop a one-shot that is being heard to its end (`ending`) now: its held events, to
    /// signal. Play, Stop and the mixer's settling end it this way.
    fn end_now(&mut self) -> Vec<u32> {
        match self.ending.take() {
            Some(ending) => {
                self.playing = false;
                ending.events
            }
            None => Vec::new(),
        }
    }

    /// The cursors and counts THESEUS_DSOUND_HIST lines and Lock refusals carry.
    fn hist_state(&self, queued: u32) -> String {
        format!(
            "{} cursor {:.0} mixed {:.0} played {:.0} ahead {:.0} refills {}, host queued {queued}",
            if self.playing { "playing" } else { "stopped" },
            self.cursor,
            self.mixed,
            self.played,
            self.ahead,
            self.refills
        )
    }

    /// Source frames written ahead of the cursor by a streaming buffer the program refills as
    /// it plays (see `refills`), or None for any other buffer.
    fn fresh_frames(&self) -> Option<f64> {
        if !self.playing || !self.looping || self.refills < 2 || self.primary {
            return None;
        }
        Some(self.ahead)
    }

    fn frame_count(&self) -> f64 {
        (self.size / self.format.frame_bytes()) as f64
    }

    /// Whether Play, restarting this stopped buffer, keeps it streaming (`refills`), so the
    /// mixer thread goes on holding it to what its program wrote (`fresh_frames`). It does unless
    /// the program filled the whole buffer while it was stopped: then it starts over as any
    /// buffer, played through until it is refilled as it plays.
    ///
    /// COMI's SMUSH player (issue 2147) stops its stream buffer when it runs low and plays it
    /// again once it has written half a second more; it also stops it as the page is hidden and
    /// plays it again as it is shown. Counted from 0 at each restart, the hold was off until
    /// two more Unlocks: a program slow to come back (a page just shown) then heard what the
    /// buffer played before, and the play cursor ran past what was written. SMUSH counts that
    /// as played, sizes its next Lock from it, and asked for more than the buffer
    /// (DSERR_INVALIDPARAM, its fatal "Error 80070057 while locking the sound buffer!").
    // Wine has no hold: dlls/dsound/mixer.c DSOUND_MixInBuffer mixes whatever the buffer
    // holds, as DirectSound's mixer does (see `mix_chunk`); this only keeps our hold's state
    // across Stop and Play (buffer.c IDirectSoundBufferImpl_Play keeps the buffer's data and
    // position as they are).
    fn stays_streaming(&self) -> bool {
        self.refills >= 2 && self.ahead < self.frame_count()
    }

    /// Stop, given the host's queued frames: the mixer's cursor goes back to the play cursor
    /// GetCurrentPosition would report now, so a stopped buffer reports play = write = where it
    /// was heard to, and the next Play mixes again what the host's queue (or the resampler's
    /// history) still held of it. Those frames count as unread again (`ahead`). Before this, the
    /// play cursor jumped forward at Stop to the mixer's cursor (issue 2147: COMI's SMUSH player
    /// stops its stream when it runs low, then restarts it at the play cursor it last read).
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Stop: sec_mixpos = sec_playpos for a
    // buffer not already stopped; GetCurrentPosition then reports sec_playpos for both cursors.
    fn stop(&mut self, host_queued_frames: u32) {
        let frames = self.frame_count();
        if self.playing
            && frames > 0.0
            && let Some(play) = self
                .positions(host_queued_frames)
                .0
                .checked_div(self.format.frame_bytes())
        {
            let play = f64::from(play);
            let back = (self.cursor - play).rem_euclid(frames);
            self.ahead = (self.ahead + back).min(frames);
            self.cursor = play;
        }
        self.playing = false;
    }

    /// How far behind the mixer's cursor the play cursor is, given what `positions` would put it
    /// (`behind`): never more than was mixed, nor further back than a play cursor reported
    /// already (`played`). The host's queue can grow while this buffer's cursor stands: a
    /// stream held to what the program wrote (`fresh_only`), or a queue that restarted empty
    /// (the page's audio stopped or played again: host::RingQueue). Play is the cursor less
    /// that queue, so it would step back, and a program counting the loops of its buffer
    /// counts a backward step as a whole loop: COMI's SMUSH player (issue 2147) then locked
    /// more than the buffer and stopped with DSERR_INVALIDPARAM.
    // Wine: dlls/dsound/mixer.c cp_fields sets sec_playpos only to the mixer's sec_mixpos, which
    // only moves forward while the buffer plays (buffer.c SetCurrentPosition and Stop set it
    // otherwise), so a playing buffer's play cursor never steps back.
    fn behind_reported(&self, behind: f64) -> f64 {
        behind
            .min(self.mixed)
            .min((self.mixed - self.played).max(0.0))
    }

    /// GetCurrentPosition's cursors: `positions`, noting the play cursor reported (`played`).
    fn report_positions(&mut self, host_queued_frames: u32) -> (u32, u32) {
        let pos = self.positions(host_queued_frames);
        if self.playing {
            let frames = self.frame_count();
            if let Some(play) = pos.0.checked_div(self.format.frame_bytes())
                && frames > 0.0
            {
                // The play cursor `positions` gave, as frames since Play: `mixed` less how far
                // it was behind the mixer's cursor, in the loop's frames.
                let play = play as f64;
                let gap = (self.cursor.floor() - play).rem_euclid(frames);
                self.played = self.played.max(self.mixed - gap);
            }
        }
        pos
    }

    /// The play and write cursors, in bytes, given the host's queued frames. Play is what is
    /// being heard: the read position less what still waits in the host queue. Write is the
    /// read position, the first byte the mixer hasn't taken yet and so safe to change.
    fn positions(&self, host_queued_frames: u32) -> (u32, u32) {
        let frame_bytes = self.format.frame_bytes();
        let frames = self.frame_count();
        if frames == 0.0 {
            return (0, 0);
        }
        // The first frame the mixer hasn't read: resampling reads a few past the cursor.
        let mut read = self.cursor.ceil();
        if self.format.rate != HOST_RATE {
            read += resample::lookahead(self.format.rate, HOST_RATE) as f64;
        }
        if read >= frames {
            read = if self.looping {
                read.rem_euclid(frames)
            } else {
                frames - 1.0
            };
        }
        let mut play = self.cursor;
        if self.playing {
            let step = self.format.rate as f64 / HOST_RATE as f64;
            // Behind the cursor: what the host still holds, but at least the frames the filter
            // reads before it, which a program refilling up to the play cursor mustn't rewrite.
            let mut behind = host_queued_frames as f64 * step;
            {
                // A one-shot too: Blood Money polls each one-shot's play cursor and takes a
                // cursor still at 0 one game tick after Play for a finished sound. With the
                // cursor a whole host queue (100 ms) behind, it released most short one-shots
                // after ~80 ms and started the next at once: 10-16x Wine's one-shots at the
                // M00 jetty. Wine's play cursor is one mixing period behind for every buffer.
                //
                // A program streaming through a short looping buffer refills each part once the
                // play cursor has left it. With the play cursor a whole host queue behind the
                // mixer (100 ms; Blood Money streams music and speech through 200 ms buffers,
                // refilled by halves), it leaves a half just as the mixer needs that half again,
                // so every refill comes late: a gap in each voice and a click in the music every
                // 100 ms. Hardware reports a play cursor a few ms behind its mixer; here at most
                // an eighth of the buffer, leaving the program most of a half to refill in. What
                // the mixer has read is in the host queue already, so rewriting it is safe.
                //
                // And at most PLAY_LAG_MS whatever the buffer's size, so the gap from play to
                // write stays what the program saw when it started. Galaxy (Unreal-engine games)
                // mixes into one 1 s looping buffer and anchors its writes to the cursors it
                // reads at the first refill: it then writes each block Latency (40 ms) past the
                // play cursor. With the play cursor a whole host queue (100 ms) behind the
                // mixer, every block landed in what the mixer had already read: Deus Ex's
                // conversation speech (streamed MP3) was heard only in 17-40 ms bursts, when the
                // host queue ran low.
                // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCurrentPosition reports
                // sec_playpos, which mixer.c cp_fields sets to where the mixer's last chunk began:
                // one mixing period behind the write cursor, never the device's queue behind
                // that. We differ only in capping at PLAY_LAG_MS rather than one period.
                behind = behind
                    .min(frames / 8.0)
                    .min(self.format.rate as f64 * PLAY_LAG_MS / 1000.0);
            }
            if self.format.rate != HOST_RATE {
                let history = resample::history(self.format.rate, HOST_RATE) as f64;
                behind = behind.max(history + self.cursor.fract());
            }
            play -= self.behind_reported(behind);
            play = if self.looping {
                play.rem_euclid(frames)
            } else {
                play.max(0.0)
            };
        }
        let play = (play.floor() as u32).min(frames as u32 - 1);
        if !self.playing {
            // Stopped, or past a one-shot's natural end (the mixer then set the cursor to 0):
            // the write cursor is the play cursor. Wine: dlls/dsound/buffer.c
            // IDirectSoundBufferImpl_Stop (sec_mixpos = sec_playpos) and mixer.c cp_fields (at
            // a one-shot's end ipos = 0, then sec_playpos = sec_mixpos).
            let at = play.wrapping_mul(frame_bytes);
            return (at, at);
        }
        (play * frame_bytes, read as u32 * frame_bytes)
    }

    /// Per-channel amplitude, combining volume and pan.
    fn gains(&self) -> (f32, f32) {
        if let Some((left, right)) = self.gains3d {
            let volume = gain(self.volume);
            return (volume * left, volume * right);
        }
        self.volume_pan_gains()
    }

    /// Per-channel amplitude from volume and pan alone, without any 3D position: what a
    /// primary buffer applies to the whole mix (a CTRL3D primary is how a game gets the
    /// listener; its own 3D gains are not a mix level, issue 1781 review).
    fn volume_pan_gains(&self) -> (f32, f32) {
        let volume = gain(self.volume);
        // Panning attenuates the channel you're panning away from.
        let left = if self.pan > 0 {
            gain(self.pan.saturating_neg())
        } else {
            1.0
        };
        let right = if self.pan < 0 { gain(self.pan) } else { 1.0 };
        (volume * left, volume * right)
    }

    /// The sample pair of one whole frame, in i16 scale.
    fn frame_at(&self, mem: &Memory, index: u32) -> (i32, i32) {
        let base = self.addr + index * self.format.frame_bytes();
        let stereo = self.format.channels >= 2;
        if self.format.bits > 16 || self.format.float {
            // 24/32-bit integer and 32-bit float, to the 16-bit scale the mixer works in.
            // Wine: dlls/dsound/mixer.c get24, get32, getieee32.
            let bytes = self.format.bits >> 3;
            let sample = |at: u32| -> i32 {
                match (self.format.float, self.format.bits) {
                    (true, 32) => {
                        let f = f32::from_bits(mem.read::<u32>(at));
                        (f * 32768.0).clamp(-32768.0, 32767.0) as i32
                    }
                    // The top 16 of the 24 bits.
                    (false, 24) => {
                        i32::from(mem.read::<i8>(at.wrapping_add(2))) << 8
                            | i32::from(mem.read::<u8>(at.wrapping_add(1)))
                    }
                    (false, 32) => mem.read::<i32>(at) >> 16,
                    // Refused loudly at CreateSoundBuffer (WaveFormat::mixable): silence.
                    _ => 0,
                }
            };
            let left = sample(base);
            let right = if stereo {
                sample(base.wrapping_add(bytes))
            } else {
                left
            };
            return (left, right);
        }
        if self.format.bits >= 16 {
            let left = mem.read::<i16>(base) as i32;
            let right = if stereo {
                mem.read::<i16>(base + 2) as i32
            } else {
                left
            };
            (left, right)
        } else {
            // 8-bit PCM is unsigned, centered on 128.
            let left = (mem[base] as i32 - 128) << 8;
            let right = if stereo {
                (mem[base + 1] as i32 - 128) << 8
            } else {
                left
            };
            (left, right)
        }
    }

    /// Mix this buffer's next frames into `out` at its volume and pan. A one-shot that reaches
    /// its end stops and rewinds, so playing it again starts it over rather than replaying the
    /// silence past its end.
    ///
    /// At a rate other than the host's, `filter` resamples it (resample.rs). Its frames for this
    /// chunk are decoded into `scratch` first: each output reads 32 or more of them.
    fn mix(
        &mut self,
        mem: &Memory,
        out: &mut [(f32, f32)],
        filter: &Filter,
        scratch: &mut [Vec<f32>; 2],
    ) {
        let before = self.mixed;
        let from_frame = self.cursor.floor();
        let was_playing = self.playing;
        if tracing() {
            // This buffer's own contribution: mixed into a scratch copy first.
            let mut own = vec![(0f32, 0f32); out.len()];
            self.mix_frames(mem, &mut own, filter, scratch);
            for (o, v) in out.iter_mut().zip(&own) {
                o.0 += v.0;
                o.1 += v.1;
                let a = v.0.abs().max(v.1.abs());
                if a >= 1.0 {
                    self.trace.mixed_nonzero += 1;
                }
                self.trace.peak = self.trace.peak.max(a);
            }
            self.trace.mixed += own.len() as u64;
        } else {
            self.mix_frames(mem, out, filter, scratch);
        }
        // A one-shot this chunk leaves at its end, or within END_SLACK_BYTES of it, is read to its
        // end now, not by the next chunk: its notifies near the end and its stop then come from
        // the same chunk, so the program never sees the end notification while it reads
        // PLAYING. Windows reads it stopped once that notification fired (dsound.c:1786,
        // test_notifications_noloop's notify 4 bytes before the end). What is skipped, at most a
        // couple of frames, counts as mixed, so its notifies are passed.
        if self.playing && !self.looping && !out.is_empty() {
            let left = self.frame_count() - self.cursor;
            let slack = f64::from(
                END_SLACK_BYTES
                    .checked_div(self.format.frame_bytes())
                    .unwrap_or(0),
            );
            if left <= slack {
                self.mixed += left.max(0.0);
                self.playing = false;
                self.cursor = 0.0;
            }
        }
        self.ahead = (self.ahead - (self.mixed - before)).max(0.0);
        if self.caps_flags.contains(DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY) && !self.notifies.is_empty()
        {
            let fb = f64::from(self.format.frame_bytes());
            let size = f64::from(self.size);
            let pos = (from_frame * fb).rem_euclid(size.max(1.0));
            let len = ((self.mixed - before).max(0.0) * fb).min(size);
            self.events.extend(notify_crossed(
                &self.notifies,
                pos as u32,
                len as u32,
                self.size,
            ));
            // A one-shot buffer that played to its end stopped: its DSBPN_OFFSETSTOP events
            // too, as a Stop signals them (issue 0929).
            // Wine: dlls/dsound/mixer.c cp_fields (STATE_STOPPING at the end), DSOUND_MixToTemp
            // -> DSOUND_CheckEvent signalling the OFFSETSTOP notifies once stopped
            if was_playing && !self.playing {
                self.events.extend(
                    self.notifies
                        .iter()
                        .filter(|n| n.0 == DSBPN_OFFSETSTOP)
                        .map(|n| n.1),
                );
            }
        }
    }

    fn mix_frames(
        &mut self,
        mem: &Memory,
        out: &mut [(f32, f32)],
        filter: &Filter,
        scratch: &mut [Vec<f32>; 2],
    ) {
        // Nothing to mix: below, `out.len() - 1` would wrap and the scratch frames grow until the
        // allocation fails (UT on the web: "capacity overflow" at 3.2 GB of wasm memory).
        if out.is_empty() {
            return;
        }
        let frames = self.frame_count();
        let step = self.format.rate as f64 / HOST_RATE as f64;
        let (left_gain, right_gain) = self.gains();
        if step == 1.0 && self.cursor.fract() == 0.0 {
            // The host's rate: the frames as they are.
            for slot in out.iter_mut() {
                if self.cursor >= frames {
                    if !self.looping {
                        self.playing = false;
                        self.cursor = 0.0;
                        return;
                    }
                    self.cursor %= frames;
                }
                let (left, right) = self.frame_at(mem, self.cursor as u32);
                slot.0 += left as f32 * left_gain;
                slot.1 += right as f32 * right_gain;
                self.cursor += 1.0;
                self.mixed += 1.0;
            }
            return;
        }

        // The frames the outputs read, from the filter's span before the cursor's frame to its
        // span past the last output's. Frames from before this Play read as silence: neither
        // what a looping buffer holds at its end nor memory before a one-shot is part of the
        // sound. Past a one-shot's end is silence too, so it decays rather than stops dead.
        // One frame more than the outputs' positions need: the cursor adds `step` once per
        // output, and the sum can land a hair past (n - 1) * step, a frame further than the
        // product said (a 22050 Hz one-shot in Blood Money's M00 panicked one frame short).
        let first = self.cursor.floor() - filter.before() as f64;
        let count =
            ((out.len() - 1) as f64 * step + self.cursor.fract()) as usize + filter.taps + 1;
        let played_from = (self.cursor - self.mixed).floor();
        let stereo = self.format.channels >= 2;
        for s in scratch.iter_mut() {
            s.clear();
        }
        for i in 0..count {
            let at = first + i as f64;
            let (left, right) = if at < played_from || (!self.looping && at >= frames) {
                (0, 0)
            } else {
                self.frame_at(mem, at.rem_euclid(frames) as u32)
            };
            scratch[0].push(left as f32);
            if stereo {
                scratch[1].push(right as f32);
            }
        }

        let start = self.cursor.floor();
        for slot in out.iter_mut() {
            if self.cursor >= frames && !self.looping {
                self.playing = false;
                self.cursor = 0.0;
                return;
            }
            // (A looping buffer's cursor wraps after the chunk: scratch is in unwrapped frames.)
            let k = (self.cursor.floor() - start) as usize;
            let frac = self.cursor.fract();
            let left = filter.apply(&scratch[0][k..], frac);
            let right = if stereo {
                filter.apply(&scratch[1][k..], frac)
            } else {
                left
            };
            slot.0 += left * left_gain;
            slot.1 += right * right_gain;
            self.cursor += step;
            self.mixed += step;
        }
        if self.looping && self.cursor >= frames {
            self.cursor %= frames;
        }
    }
}

struct State {
    buffers: HashMap<u32, Buffer>,
    stream: Option<host::AudioStream>,
    /// Heap holding the buffers' PCM data.
    heap: Option<Heap>,
    write: Option<WavWrite>,
    /// Resampling filters by source rate (all rates below the host's share one, see
    /// `mix_chunk`), and the frames a buffer's chunk reads.
    filters: HashMap<u32, Filter>,
    scratch: [Vec<f32>; 2],
    /// The 3D listener (one per device), and its settings made with DS3D_DEFERRED.
    listener: Listener3d,
    listener_pending: Option<Listener3d>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
type Lock = LockedState<State>;

fn lock() -> Lock {
    crate::register_hooks();
    LockedState::from_ranked(
        &STATE,
        crate::gil::lock_audit::D3D_GDI_AUDIO,
        "dsound::STATE",
    )
}

/// What the primary buffer's SetFormat refuses: below DSSCL_PRIORITY DSERR_PRIOLEVELNEEDED; an
/// inconsistent format (bits not whole bytes, no channels, rate or byte rate, a block that isn't
/// channels x bytes) or an extensible one with more valid bits than bits DSERR_INVALIDPARAM; more
/// than two channels without WAVE_FORMAT_EXTENSIBLE DSERR_ALLOCATED.
// Wine: dlls/dsound/primary.c primarybuffer_SetFormat (tests/dsound.c:1297-1546)
fn check_primary_format(
    ctx: &Context,
    buffer: u32,
    at: u32,
    fmt: &WAVEFORMATEX,
) -> Result<(), u32> {
    const DSERR_ALLOCATED: u32 = make_dserror(10);
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
    if device::priolevel_of_primary(buffer) == Some(device::DSSCL_NORMAL) {
        return Err(DSERR_PRIOLEVELNEEDED);
    }
    let (ch, bits) = (u32::from(fmt.nChannels), u32::from(fmt.wBitsPerSample));
    if bits < 8
        || bits % 8 != 0
        || ch == 0
        || fmt.nSamplesPerSec == 0
        || fmt.nAvgBytesPerSec == 0
        || Some(u32::from(fmt.nBlockAlign)) != ch.saturating_mul(bits).checked_div(8)
    {
        return Err(DSERR_INVALIDPARAM);
    }
    if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
        // WAVEFORMATEXTENSIBLE.Samples.wValidBitsPerSample, just after the WAVEFORMATEX.
        let valid = crate::Ptr::<u16>::new(at.wrapping_add(18))
            .read(&ctx.memory)
            .unwrap_or(0);
        if u32::from(valid) > bits {
            return Err(DSERR_INVALIDPARAM);
        }
    }
    if ch > 2 && fmt.wFormatTag != WAVE_FORMAT_EXTENSIBLE {
        return Err(DSERR_ALLOCATED);
    }
    Ok(())
}

/// Whether `obj` is an IDirectSound8 (made by DirectSoundCreate8: its vtable is IDirectSound8's).
// Wine: dlls/dsound/dsound.c IDirectSoundImpl has_ds8
fn has_ds8(ctx: &Context, obj: u32) -> bool {
    let ds8_vtable = com::built(
        ctx,
        std::ptr::addr_of!(crate::dsound8::IDirectSound8::VTABLE),
        crate::dsound8::DLL,
        crate::dsound8::IDirectSound8::EXPORTS,
    );
    ds8_vtable != 0
        && crate::guest::bytes(&ctx.memory, obj, 4).is_some_and(|b| b == ds8_vtable.to_le_bytes())
}

/// The 3D parameters of `buffer` (a CTRL3D buffer), or None.
pub(crate) fn get_3d(buffer: u32) -> Option<Params3d> {
    let state = lock();
    state
        .buffers
        .get(&buffer)?
        .ds3d
        .as_ref()
        .map(|d| d.pending.unwrap_or(d.params))
}

/// Change the 3D parameters of `buffer`, now or (`deferred`, DS3D_DEFERRED) at the listener's
/// CommitDeferredSettings. False for a buffer without 3D control.
pub(crate) fn set_3d(buffer: u32, deferred: bool, f: impl FnOnce(&mut Params3d)) -> bool {
    let mut state = lock();
    let Some(d) = state.buffers.get_mut(&buffer).and_then(|b| b.ds3d.as_mut()) else {
        return false;
    };
    if deferred {
        let mut p = d.pending.unwrap_or(d.params);
        f(&mut p);
        d.pending = Some(p);
    } else {
        // Wine keeps one set of values (deferred ones stored in place, only the recalculation
        // waits), so an immediate change takes the deferred ones with it (issue 0930: they
        // were dropped).
        // Wine: dlls/dsound/sound3d.c IDirectSound3DBufferImpl_Set* (dwApply == DS3D_IMMEDIATE:
        // DSOUND_Mix3DBuffer with every stored value)
        // provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3DBufferImpl_SetPosition
        let mut p = d.pending.take().unwrap_or(d.params);
        f(&mut p);
        d.params = p;
        state.update_3d(buffer);
    }
    true
}

pub(crate) fn get_listener() -> Listener3d {
    let state = lock();
    state.listener_pending.unwrap_or(state.listener)
}

pub(crate) fn set_listener(deferred: bool, f: impl FnOnce(&mut Listener3d)) {
    let mut state = lock();
    if deferred {
        let mut l = state.listener_pending.unwrap_or(state.listener);
        f(&mut l);
        state.listener_pending = Some(l);
    } else {
        // As set_3d: the deferred values go with an immediate change, so a later commit has
        // nothing stale to put back (issue 0930: it reverted the immediate change).
        // Wine: dlls/dsound/sound3d.c IDirectSound3DListenerImpl_Set* (values in place)
        // provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3DListenerImpl_SetPosition
        let mut l = state.listener_pending.take().unwrap_or(state.listener);
        f(&mut l);
        state.listener = l;
        state.update_all_3d();
    }
}

/// CommitDeferredSettings: the 3D settings made with DS3D_DEFERRED take effect.
pub(crate) fn commit_3d() {
    let mut state = lock();
    if let Some(l) = state.listener_pending.take() {
        state.listener = l;
    }
    for b in state.buffers.values_mut() {
        if let Some(d) = b.ds3d.as_mut() {
            if let Some(p) = d.pending.take() {
                d.params = p;
            }
        }
    }
    state.update_all_3d();
}

/// Report the buffer capabilities asked for that the mixer doesn't have: effects (SetFX takes
/// them, but the mixer doesn't run them yet). Notifications at positions (DSBCAPS_CTRLPOSITIONNOTIFY) are the mixer's own, as is 3D
/// (CTRL3D, MUTE3DATMAXDISTANCE): dsound8.rs's DS3D and `update_3d` (issue 0938: notifications
/// were still listed as ignored).
fn report_faked_caps(flags: DSBCAPS_FLAGS) {
    crate::faked::flags(
        "dsound",
        "CreateSoundBuffer",
        flags.bits(),
        &[(DSBCAPS_FLAGS::CTRLFX.bits(), "DSBCAPS_CTRLFX")],
    );
}

fn init() {
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "dsound::STATE");
    let mut state = STATE.lock().unwrap();
    if state.is_none() {
        *state = Some(State {
            buffers: HashMap::default(),
            stream: None,
            heap: None,
            write: wav_debug_path().map(|path| WavWrite::new(&path)),
            filters: HashMap::default(),
            scratch: Default::default(),
            listener: Listener3d::default(),
            listener_pending: None,
        });
    }
}

impl State {
    /// Recompute a 3D buffer's amplitudes from its parameters and the listener's.
    fn update_3d(&mut self, addr: u32) {
        let listener = self.listener;
        if let Some(b) = self.buffers.get_mut(&addr) {
            let mute = b.caps_flags.contains(DSBCAPS_FLAGS::MUTE3DATMAXDISTANCE);
            b.gains3d = b
                .ds3d
                .as_ref()
                .and_then(|d| gains_3d(&d.params, &listener, mute));
        }
    }

    fn update_all_3d(&mut self) {
        let listener = self.listener;
        for b in self.buffers.values_mut() {
            let mute = b.caps_flags.contains(DSBCAPS_FLAGS::MUTE3DATMAXDISTANCE);
            b.gains3d = b
                .ds3d
                .as_ref()
                .and_then(|d| gains_3d(&d.params, &listener, mute));
        }
    }

    fn heap(&mut self) -> &Heap {
        self.heap.get_or_insert_with(|| {
            // Games allocate a buffer per sound instance and are lax about releasing them;
            // the heap grows as they do (heap.rs).
            Heap::create("dsound buffers", 4 << 20, 4 << 20)
        })
    }

    fn stream(&mut self) -> &host::AudioStream {
        self.stream.get_or_insert_with(|| {
            let stream = host::host().create_audio_stream(host::AudioSpec {
                sample_rate: HOST_RATE,
                channels: 2,
            });
            stream.resume();
            stream
        })
    }

    /// Mix `frames` (at most CHUNK_FRAMES) of every playing buffer and hand them to the host.
    /// `fresh_only` (the mixer thread): a streaming buffer contributes only what its program has
    /// written ahead of its cursor (see `Buffer::fresh_frames`), and then waits, silent, for
    /// more, while the other buffers play on: a program refilling it once a frame, at a few
    /// frames a second, would otherwise hear its last refill again (as DirectSound's own mixer
    /// would play it), or, with the whole mix held back, stall every sound.
    fn mix_chunk(&mut self, mem: &Memory, frames: usize, fresh_only: bool) {
        let mut mixed = [(0f32, 0f32); CHUNK_FRAMES];
        let mixed = &mut mixed[..frames];
        // One-shots the mixer reads to their end here: (buffer, output frames of theirs, the
        // index of their first event from this chunk).
        let mut ended: Vec<(u32, usize, usize)> = Vec::new();
        for (&id, buffer) in self.buffers.iter_mut() {
            if !buffer.playing || buffer.ending.is_some() || buffer.primary || buffer.size == 0 {
                continue;
            }
            let mut n = frames;
            if fresh_only && let Some(fresh) = buffer.fresh_frames() {
                let step = buffer.format.rate as f64 / HOST_RATE as f64;
                n = n.min((fresh / step) as usize);
                if n < frames {
                    STALLED_FRAMES.fetch_add(
                        frames.saturating_sub(n) as u32,
                        std::sync::atomic::Ordering::Relaxed,
                    );
                    buffer.hist.held += (frames - n) as f64 * step;
                    if buffer.since_play < 2 && !buffer.kept_logged {
                        buffer.kept_logged = true;
                        log::info!(
                            "dsound {id:#x}: hold kept across restart: {} frames held back \
                             (issue 2147: before Buffer::stays_streaming it played on)",
                            frames.saturating_sub(n)
                        );
                    }
                }
                if n == 0 {
                    continue;
                }
            }
            // Upsampling filters depend only on the source's Nyquist frequency relative to its
            // rate, so every rate up to the host's shares one; downsampling ones are per rate.
            let rate = buffer.format.rate.max(HOST_RATE);
            // A pitch sweep makes a filter per rate above the host's: kept to a few dozen
            // (issue 0931).
            if self.filters.len() >= 64 && !self.filters.contains_key(&rate) {
                self.filters.retain(|&r, _| r == HOST_RATE);
            }
            let filter = self
                .filters
                .entry(rate)
                .or_insert_with(|| Filter::new(rate, HOST_RATE));
            let (before, first_event) = (buffer.mixed, buffer.events.len());
            buffer.mix(mem, &mut mixed[..n], filter, &mut self.scratch);
            if fresh_only {
                buffer.hist.mix_thread += buffer.mixed - before;
            } else {
                buffer.hist.mix_app += buffer.mixed - before;
            }
            if !buffer.playing {
                let step = buffer.format.rate as f64 / HOST_RATE as f64;
                let frames = ((buffer.mixed - before) / step).ceil() as usize;
                ended.push((id, frames, first_event));
            }
        }
        if !ended.is_empty() {
            // Heard to its end once the host has played what it holds now and this chunk's
            // frames of it; at most PLAY_LAG_MS on, as its play cursor (Buffer::positions).
            let queued = f64::from(self.stream().queued_bytes()) / f64::from(HOST_FRAME_BYTES);
            let now = ending_clock();
            for (id, frames, first_event) in ended {
                let Some(buffer) = self.buffers.get_mut(&id) else {
                    continue;
                };
                let ms = ((queued + frames as f64) * 1000.0 / f64::from(HOST_RATE))
                    .min(PLAY_LAG_MS)
                    .ceil() as u32;
                let events = buffer
                    .events
                    .get(first_event..)
                    .map(<[u32]>::to_vec)
                    .unwrap_or_default();
                buffer.events.truncate(first_event);
                buffer.playing = true;
                buffer.ending = Some(Ending {
                    at: now.wrapping_add(ms),
                    events,
                });
            }
        }

        let bytes = host_bytes(mixed, self.master_gains());
        if tracing() {
            trace_report(self);
        }
        if let Some(write) = self.write.as_mut() {
            write.write(&bytes);
        }
        self.stream().put_data(&bytes);
    }

    /// The primary buffer's volume and pan, applied to the whole mix: Wine's
    /// PrimaryBufferImpl_SetVolume/SetPan set the device's channel volumes (issue 1781). Each
    /// device has one primary; with several (rare) their amplitudes multiply.
    // Wine: dlls/dsound/primary.c PrimaryBufferImpl_SetVolume, PrimaryBufferImpl_SetPan
    fn master_gains(&self) -> (f32, f32) {
        self.buffers
            .values()
            .filter(|b| b.primary)
            .fold((1.0, 1.0), |(l, r), b| {
                let (gl, gr) = b.volume_pan_gains();
                (l * gl, r * gr)
            })
    }

    /// The notification events the last mixes passed, taken: the caller signals them once the
    /// lock is let go (signal_events).
    /// THESEUS_DSOUND_HIST's line a second for each streaming buffer (see `Hist`).
    fn hist_tick(&mut self) {
        if !histlog() {
            return;
        }
        let now = host::host().time();
        let running = self.stream.as_ref().map(|s| s.is_playing());
        let queued = self.stream.as_ref().map_or(0, |s| {
            s.queued_bytes().checked_div(HOST_FRAME_BYTES).unwrap_or(0)
        });
        for (&id, b) in self.buffers.iter_mut() {
            if b.primary || !b.looping || b.size == 0 {
                continue;
            }
            let since = *b.hist.since.get_or_insert(now);
            if now.wrapping_sub(since) < 1000 {
                continue;
            }
            let h = b.hist;
            log::info!(
                "dsound hist {id:#x} t{now}: {} ms: polls {} locks {} unlocked {} B | mixed by thread {:.0} app {:.0}, held {:.0} | {} | page audio {running:?}",
                now.wrapping_sub(since),
                h.polls,
                h.locks,
                h.unlocked,
                h.mix_thread,
                h.mix_app,
                h.held,
                b.hist_state(queued)
            );
            b.hist = Hist {
                since: Some(now),
                last_play: h.last_play,
                ..Hist::default()
            };
        }
    }

    fn take_events(&mut self) -> Vec<u32> {
        self.buffers
            .values_mut()
            .flat_map(|b| std::mem::take(&mut b.events))
            .collect()
    }

    /// Stop the one-shots heard to their end by now (`Buffer::ending`): their held events, to
    /// signal once the lock is let go.
    fn settle(&mut self) -> Vec<u32> {
        if !self.buffers.values().any(|b| b.ending.is_some()) {
            return Vec::new();
        }
        let now = ending_clock();
        self.buffers
            .values_mut()
            .filter(|b| {
                b.ending
                    .as_ref()
                    .is_some_and(|e| now.wrapping_sub(e.at) as i32 >= 0)
            })
            .flat_map(|b| b.end_now())
            .collect()
    }
}

/// Position notifications passed by the mixer, signalled outside the dsound lock. A handle the
/// program closed meanwhile is skipped without touching its last error (issue 0934).
// Wine: dlls/dsound/mixer.c DSOUND_CheckEvent (SetEvent on each notify's hEventNotify)
fn signal_events(events: Vec<u32>) {
    if events.is_empty() {
        return;
    }
    for event in events {
        let h = crate::HANDLE::from_raw(event);
        let is_event = matches!(
            crate::kernel32::lock().objects.get(h),
            Some(crate::kernel32::Object::Event(_))
        );
        if is_event {
            crate::kernel32::signal_event(h);
        }
    }
}

/// The mix as the host stream's 16-bit stereo bytes, scaled by the primary buffer's amplitudes
/// (`State::master_gains`) and clipped.
fn host_bytes(mixed: &[(f32, f32)], (gl, gr): (f32, f32)) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(mixed.len().saturating_mul(4));
    for &(left, right) in mixed {
        for sample in [left * gl, right * gr] {
            let sample = sample.clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
    }
    bytes
}

/// Whether a waiting thread has something to mix for: a playing buffer with position
/// notifications (DSBCAPS_CTRLPOSITIONNOTIFY), whose events only come as it is mixed.
/// False before DirectSound is used at all (no state yet): waits never need it then.
fn notify_pending() -> bool {
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "dsound::STATE");
    let Ok(state) = STATE.lock() else {
        return false;
    };
    state.as_ref().is_some_and(|state| {
        state.buffers.values().any(|b| {
            b.playing
                && b.caps_flags.contains(DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY)
                && !b.notifies.is_empty()
        })
    })
}

/// A thread's kernel32 wait calls this as it runs its winmm timers (kernel32 event.rs
/// wait_handles_held), so a buffer with position notifications keeps playing while the
/// program's only thread waits for them (issue 1341): Windows' mixer thread mixes on and
/// signals them meanwhile (Wine: dlls/dsound/mixer.c DSOUND_mixthread -> DSOUND_CheckEvent).
/// Mixed as a buffer method does (no timer callbacks: the wait runs those itself).
pub(crate) fn wait_pump(ctx: &mut Context) {
    if notify_pending() {
        pump_from_app(ctx);
    }
}

/// Milliseconds until a waiting thread should call `wait_pump` again: 10 (Wine's mixer period,
/// dsound_private.h DS_TIME_DEL) while a buffer waits to be mixed for its
/// notifications, else None and the wait wakes only as it did before (issue 1341).
pub(crate) fn next_mix_in() -> Option<u32> {
    notify_pending().then_some(10)
}

/// Top the host's output queue up to `target_queue_bytes`.
///
/// Cheap and safe to call as often as you like: with a full queue it does
/// nothing, and with no sound buffers it returns immediately. Call it where the
/// program is between tasks (message pump, presenting a frame): it may run the
/// program's audio timer callbacks.
pub fn pump(ctx: &mut Context) {
    pump_with(ctx, true);
}

/// `pump` for a buffer method the program calls in the middle of its own work: no
/// timer callbacks then, since winapi's critical sections don't keep them out.
fn pump_from_app(ctx: &mut Context) {
    pump_with(ctx, false);
}

/// THESEUS_DSOUND_STATS=1: which threads lock buffers and ask for positions (once every 10 s),
/// and how often the mixer thread mixed.
fn note_thread(ctx: &Context, what: usize) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| host::env_var("THESEUS_DSOUND_STATS").as_deref() == Some("1")) {
        return;
    }
    static COUNTS: Mutex<(u32, Vec<(u32, [u32; 3])>)> = Mutex::new((0, Vec::new()));
    let mut c = COUNTS.lock().unwrap();
    let id = ctx.thread_id;
    match c.1.iter_mut().find(|e| e.0 == id) {
        Some(e) => e.1[what] += 1,
        None => {
            let mut n = [0; 3];
            n[what] = 1;
            c.1.push((id, n));
        }
    }
    let now = host::host().time();
    if now.wrapping_sub(c.0) >= 10_000 {
        c.0 = now;
        let mixed = MIXER_CHUNKS.swap(0, std::sync::atomic::Ordering::Relaxed);
        let stalled = STALLED_FRAMES.swap(0, std::sync::atomic::Ordering::Relaxed);
        log::info!(
            "dsound: by thread [Lock, GetCurrentPosition, pump chunks]: {:?}; mixer thread chunks {mixed}, streams waiting for data {} ms (summed over streams)",
            c.1,
            stalled as u64 * 1000 / HOST_RATE as u64
        );
        c.1.clear();
    }
}

/// The mixer thread holds streaming buffers to what was written (see `mix_chunk`), unless
/// THESEUS_DSOUND_FRESH=0 (then they play on, through what they played already, as DirectSound's
/// mixer would).
fn fresh_only() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DSOUND_FRESH").as_deref() != Some("0"))
}

/// Host frames a streaming buffer sat out for want of written data (THESEUS_DSOUND_STATS).
static STALLED_FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Chunks the mixer thread mixed (THESEUS_DSOUND_STATS).
static MIXER_CHUNKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Buffers released since the test bots' last `audio` report (bot_report).
/// (Their reports, at most 256; how many more were dropped.)
static RELEASED: Mutex<(Vec<String>, u64)> = Mutex::new((Vec::new(), 0));

fn buffer_json(id: u32, b: &Buffer, released: bool) -> String {
    format!(
        "{{\"id\":{id},\"size\":{},\"rate\":{},\"ch\":{},\"bits\":{},\"flags\":{},\"primary\":{},\"playing\":{},\"looping\":{},\"vol\":{},\"pan\":{},\"plays\":{},\"created_ms\":{},\"written\":{},\"hash\":\"{:08x}\",\"released\":{released}}}",
        b.size,
        b.format.rate,
        b.format.channels,
        b.format.bits,
        b.caps_flags.bits(),
        b.primary,
        b.playing,
        b.looping,
        b.volume,
        b.pan,
        b.plays_total,
        b.created_ms,
        b.written.bytes,
        b.written.hash
    )
}

/// The virtual clock's time in ms (a buffer's creation, the bots' reports).
fn vclock_ms() -> u64 {
    host::vclock::elapsed_ns()
        .checked_div(1_000_000)
        .unwrap_or(0)
}

/// The test bots' `audio` command (bot.rs): every live buffer, and those released since the
/// last report. Counters are totals since each buffer's creation (the controller diffs them);
/// `hash` is the FNV-1a hash of the first 256 KiB written to it (see `Written`).
pub fn bot_report() -> String {
    let (mut items, dropped) = std::mem::take(&mut *RELEASED.lock().unwrap());
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "dsound::STATE");
    if let Some(state) = STATE.lock().unwrap().as_ref() {
        let mut ids: Vec<u32> = state.buffers.keys().copied().collect();
        ids.sort();
        for id in ids {
            items.push(buffer_json(id, &state.buffers[&id], false));
        }
    }
    format!(
        "{{\"vms\":{},\"released_dropped\":{dropped},\"buffers\":[{}]}}",
        host::vclock::elapsed_ns() / 1_000_000,
        items.join(",")
    )
}

/// THESEUS_DSOUND_TRACE: every 2 s, each buffer that played, locked or mixed since the last.
fn trace_report(state: &mut State) {
    static LAST: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let now = host::host().time();
    if now.wrapping_sub(LAST.load(std::sync::atomic::Ordering::Relaxed)) < 2000 {
        return;
    }
    LAST.store(now, std::sync::atomic::Ordering::Relaxed);
    let mut ids: Vec<u32> = state.buffers.keys().copied().collect();
    ids.sort();
    for id in ids {
        let b = state.buffers.get_mut(&id).unwrap();
        let t = std::mem::take(&mut b.trace);
        // (A playing stream that neither mixed nor was written to is stuck: report it too.)
        if t.plays == 0
            && t.locks == 0
            && t.mixed == 0
            && t.stops == 0
            && !(b.playing && b.refills >= 2)
        {
            continue;
        }
        trace_line(format!(
            "dsound trace {id:#x}: {} B {} Hz {} ch {} bit flags {:#x} {}{} vol {} pan {} | play {} stop {} setpos {} lock {} unlocked {} B ({} nonzero samples) | mixed {} frames, {} audible, peak {:.0} | refills {} ahead {:.0} | written {} B, first 256 KiB hash {:08x}",
            b.size,
            b.format.rate,
            b.format.channels,
            b.format.bits,
            b.caps_flags.bits(),
            if b.playing { "playing" } else { "stopped" },
            if b.looping { " looping" } else { "" },
            b.volume,
            b.pan,
            t.plays,
            t.stops,
            t.set_pos,
            t.locks,
            t.unlocked_bytes,
            t.unlocked_nonzero,
            t.mixed,
            t.mixed_nonzero,
            t.peak,
            b.refills,
            b.ahead,
            b.written.bytes,
            b.written.hash
        ));
    }
}

/// How often the mixer thread tops the host's queue up.
const MIXER_PERIOD: std::time::Duration = std::time::Duration::from_millis(10);

/// Start the mixer thread (once): it mixes as the host's queue drains, whatever the program is
/// doing. On the web only (natively frames come fast enough, and the SDL stream stays on the
/// program's thread); not under the virtual clock (deterministic runs: playback follows the
/// program there), nor with THESEUS_DSOUND_THREAD=0 (then only `pump` mixes, as before).
fn start_mixer(ctx: &mut Context) {
    if !cfg!(target_family = "wasm") {
        return;
    }
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if host::vclock::on() || host::env_var("THESEUS_DSOUND_THREAD").as_deref() == Some("0") {
        return;
    }
    // See Memory about sharing it between threads; the mixer only reads the buffers' samples.
    let mem = ctx.memory.unsafe_clone();
    let body = Box::new(move || {
        loop {
            std::thread::sleep(MIXER_PERIOD);
            // Programs that mix for themselves from a timer: their callbacks run on the
            // program's thread before each chunk (pump), so the chunks are left to it.
            if crate::hooks::has_audio_timers() {
                continue;
            }
            top_up(&mem);
        }
    });
    if let Err(err) = host::spawn_thread("dsound mixer".into(), body) {
        log::warn!("dsound: no mixer thread: {err}");
    }
}

/// The mixer thread's turn: top the host's queue up to `target_queue_bytes`, if the program has
/// a stream playing.
fn top_up(mem: &Memory) {
    let open = device::any_open();
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "dsound::STATE");
    let Ok(mut guard) = STATE.lock() else { return };
    let Some(state) = guard.as_mut() else { return };
    // Nothing plays (no touch yet, or the page paused or suspended): the program's own pumps
    // keep their pace then, as before this thread. A device with no buffers left keeps its
    // output running on silence (`idle`).
    if !state.stream.as_ref().is_some_and(|s| s.is_playing()) || idle(state, open) {
        return;
    }
    let mut events = state.settle();
    let target = target_queue_bytes();
    for _ in 0..MAX_CHUNKS_PER_PUMP {
        let queued = state.stream().queued_bytes();
        let frames = (target.saturating_sub(queued) / HOST_FRAME_BYTES) as usize;
        if frames == 0 {
            break;
        }
        state.mix_chunk(mem, frames.min(CHUNK_FRAMES), fresh_only());
        MIXER_CHUNKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    events.extend(state.take_events());
    state.hist_tick();
    drop(guard);
    signal_events(events);
}

/// Whether there's nothing to feed the host: no buffer, and no open device whose output already
/// runs. A device's output runs on while the device is open, mixing silence when none of its
/// buffers plays (as a sound card's DMA does, and Wine's mixer thread for its device): the
/// page's player never runs dry because a program went quiet or released its last buffer
/// (soundfix A/B: COMI's dsound stream starved for good once its buffers went). Not a stream
/// that never started: a device made but never played has nothing to keep running.
// Wine: dlls/dsound/mixer.c DSOUND_PerformMix (below DSSCL_WRITEPRIMARY each period mixes
// DSOUND_MixToPrimary into the client's buffer, zeros when no buffer plays, for as long as the
// device's mixer thread runs)
fn idle(state: &State, device_open: bool) -> bool {
    state.buffers.is_empty() && !(device_open && state.stream.is_some())
}

fn pump_with(ctx: &mut Context, run_timers: bool) {
    // A timer callback asking where playback is sees it as of the callback's start. Mixing
    // here would take what the callback is about to write.
    if crate::hooks::in_timer() {
        return;
    }
    let open = device::any_open();
    let settled = {
        let _audit =
            crate::gil::lock_audit::push(crate::gil::lock_audit::D3D_GDI_AUDIO, "dsound::STATE");
        let Ok(mut state) = STATE.lock() else { return };
        if state.as_ref().is_none_or(|state| idle(state, open)) {
            return;
        }
        state.as_mut().map(State::settle).unwrap_or_default()
    };
    signal_events(settled);

    let target = target_queue_bytes();
    for _ in 0..MAX_CHUNKS_PER_PUMP {
        // Idle again under each lock before stream(), which would open a stream nothing feeds:
        // a timer callback between chunks may have released the last device (and its
        // buffers), whose stream went with it.
        let open = device::any_open();
        let mut state = lock();
        if idle(&state, open) {
            break;
        }
        let queued = state.stream().queued_bytes();
        drop(state);
        if queued >= target {
            break;
        }
        // Programs that mix for themselves keep a streaming buffer filled a little ahead of
        // the write cursor from a timer. Run those timers before taking each chunk, so the
        // chunk is one they have written, however long the program went between pumps.
        if run_timers {
            crate::hooks::run_audio_timers(ctx);
        }
        // Measured again under the lock that mixes: the mixer thread may have topped it up.
        // Less than a frame short (the queue's estimate while the host's output is stopped
        // needn't be whole frames): full enough.
        let open = device::any_open();
        let mut state = lock();
        if idle(&state, open) {
            break;
        }
        let queued = state.stream().queued_bytes();
        let frames = (target.saturating_sub(queued) / HOST_FRAME_BYTES) as usize;
        if frames == 0 {
            break;
        }
        state.mix_chunk(&ctx.memory, frames.min(CHUNK_FRAMES), false);
        let events = state.take_events();
        drop(state);
        signal_events(events);
        note_thread(ctx, 2);
    }
    start_mixer(ctx);
}

/// The host's queued output, in host frames.
fn host_queued_frames(state: &mut State) -> u32 {
    state.stream().queued_bytes() / HOST_FRAME_BYTES
}

#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCreate(ctx: &mut Context, lpGuid: u32, ppDS: u32, pUnkOuter: u32) -> u32 {
    // Wine: dlls/dsound/dsound.c DirectSoundCreate
    if ppDS == 0 {
        return DSERR_INVALIDPARAM;
    }
    if pUnkOuter != 0 {
        ctx.memory.write::<u32>(ppDS, 0);
        return DSERR_INVALIDPARAM;
    }
    if let Err(hr) = check_device(ctx, lpGuid) {
        ctx.memory.write::<u32>(ppDS, 0);
        return hr;
    }
    let addr = create(ctx);
    ctx.memory.write(ppDS, addr);
    DS_OK
}

// provenance: wine-data include/dsound.h DSDEVID_WinePlayback (line 123) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The one playback device's GUID (what GetDeviceID gives for DSDEVID_DefaultPlayback, and
/// DirectSoundEnumerate reports), and the capture device's (last byte 0xff).
pub(crate) const PLAYBACK_DEVICE: [u8; 16] = crate::hooks::AUDIO_PLAYBACK_DEVICE;

/// The device a DirectSoundCreate(8) GUID names: none (null or GUID_NULL), the default playback
/// aliases and the playback device's own GUID are the one device; the capture aliases are
/// DSERR_NODRIVER and any other GUID DSERR_INVALIDPARAM.
// Wine: dlls/dsound/dsound.c DirectSoundDevice_Initialize, dsound_main.c GetDeviceID,
// get_mmdevice
fn check_device(ctx: &Context, lpGuid: u32) -> Result<(), u32> {
    if lpGuid == 0 {
        return Ok(());
    }
    let g: [u8; 16] = ctx.memory.read(lpGuid);
    // DSDEVID_Default{Playback,Capture,VoicePlayback,VoiceCapture}: DEF0000n-9C6D-47ED-AAF1-
    // 4DDA8F2B5C03, n = 0..3 (even: playback).
    const DEFAULT_TAIL: [u8; 12] = [
        0x6d, 0x9c, 0xed, 0x47, 0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b, 0x5c, 0x03,
    ];
    let data1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    if g[4..] == DEFAULT_TAIL && (0xdef00000..=0xdef00003).contains(&data1) {
        return if data1 & 1 == 0 {
            Ok(())
        } else {
            Err(DSERR_NODRIVER)
        };
    }
    if g == [0; 16] || g == PLAYBACK_DEVICE {
        return Ok(());
    }
    Err(DSERR_INVALIDPARAM)
}

/// A new IDirectSound object (DirectSoundCreate, or CoCreateInstance of CLSID_DirectSound).
pub fn create(ctx: &mut Context) -> u32 {
    init();
    let obj = IDirectSound::new(ctx);
    device::register(obj, true);
    obj
}

/// A new object as CoCreateInstance and the class factory make it: not initialized until its
/// Initialize. Wine: dlls/dsound/dsound.c IDirectSoundImpl_Create (no device until
/// DirectSoundDevice_Initialize).
pub(crate) fn uninitialized(obj: u32) -> u32 {
    device::register(obj, false);
    obj
}

/// CoCreateInstance's IDirectSound: REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in
/// to "dynamic dsound" (com::try_new_object, issue 302).
pub fn try_create(ctx: &mut Context) -> Result<u32, u32> {
    init();
    IDirectSound::try_new(ctx).map(uninitialized)
}

/// try_create for DirectSound8's class: the object with IDirectSound8's vtable when those
/// methods can be handed out (dsound8_has), else as IDirectSound (faked: IDirectSound8 refused).
pub fn try_create8(ctx: &mut Context) -> Result<u32, u32> {
    let ds = try_create(ctx)?;
    let vt = com::built(
        ctx,
        std::ptr::addr_of!(crate::dsound8::IDirectSound8::VTABLE),
        crate::dsound8::DLL,
        crate::dsound8::IDirectSound8::EXPORTS,
    );
    if dsound8_has(vt, crate::dsound8::IDirectSound8::EXPORTS) {
        Ok(crate::dsound8::upgrade_device(ctx, ds))
    } else {
        crate::faked::faked!(
            "dsound",
            "CoCreateInstance(CLSID_DirectSound8): no IDirectSound8 methods in this layout: an IDirectSound"
        );
        Ok(ds)
    }
}

/// CoCreateInstance handler for DirectSound classes, registered in `crate::com_classes`.
// provenance: wine-informed dlls/dsound/dsound_main.c DSCF_CreateInstance
// Wine: CoCreateInstanceEx -> dsound's DSCF_CreateInstance: an outer unknown
// CLASS_E_NOAGGREGATION; IUnknown, IDirectSound, (DirectSound8's class) IDirectSound8,
// else E_NOINTERFACE.
pub fn com_create_instance(
    ctx: &mut Context,
    _rclsid: u32,
    clsid: u128,
    pUnkOuter: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    const CLSID_DIRECTSOUND: u128 = 0x47d4d946_62e8_11cf_93bc_444553540000;
    const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
    const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
    const IID_IDIRECTSOUND: u128 = 0x279afa83_4981_11ce_a521_0020af0be560;
    const IID_IDIRECTSOUND8: u128 = 0xc50a7e93_f395_4834_9ef6_7fa99de50966;

    // Wine: dlls/dsound/duplex.c DSOUND_FullDuplexCreate, through the same factory.
    if clsid == crate::dsound8::CLSID_DIRECTSOUNDFULLDUPLEX {
        if pUnkOuter != 0 {
            ctx.memory.write::<u32>(ppv, 0);
            return Some(0x8004_0110); // CLASS_E_NOAGGREGATION
        }
        return Some(crate::dsound8::full_duplex_create(ctx, riid, ppv));
    }
    if clsid != CLSID_DIRECTSOUND && clsid != CLSID_DIRECTSOUND8 {
        return None;
    }
    if pUnkOuter != 0 {
        ctx.memory.write::<u32>(ppv, 0);
        return Some(0x8004_0110); // CLASS_E_NOAGGREGATION
    }
    let (d1, d2, d3, d4) = ctx.memory.read::<crate::ddraw::GUID>(riid).0;
    let iid = ((d1 as u128) << 96)
        | ((d2 as u128) << 80)
        | ((d3 as u128) << 64)
        | (u64::from_be_bytes(d4) as u128);
    let ds8 = clsid == CLSID_DIRECTSOUND8;
    if !(iid == IID_IUNKNOWN || iid == IID_IDIRECTSOUND || (ds8 && iid == IID_IDIRECTSOUND8)) {
        ctx.memory.write::<u32>(ppv, 0);
        return Some(0x8000_4002); // E_NOINTERFACE
    }
    // A layout without "dynamic dsound": refused, faked (com::try_new_object, issue 302).
    // DirectSound8's class makes a DirectSound8 object (its vtable has IDirectSound8's
    // methods), as DirectSoundCreate8 does. Was: an IDirectSound for both, so a program
    // calling VerifyCertification through it jumped past the vtable (dsound8.c).
    // Wine: dlls/dsound/dsound_main.c DSCF_CreateInstance -> IDirectSoundImpl_Create(.., TRUE)
    let res = if ds8 {
        try_create8(ctx)
    } else {
        try_create(ctx)
    };
    Some(match res {
        Ok(obj) => {
            ctx.memory.write::<u32>(ppv, obj);
            if obj == 0 {
                crate::com::REGDB_E_CLASSNOTREG
            } else {
                0
            }
        }
        Err(hr) => {
            ctx.memory.write::<u32>(ppv, 0);
            hr
        }
    })
}

/// CoGetClassObject handler for DirectSound classes, registered in `crate::com_classes`.
pub fn com_get_class_object(
    ctx: &mut Context,
    rclsid: u32,
    clsid: u128,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    const CLSID_DIRECTSOUND: u128 = 0x47d4d946_62e8_11cf_93bc_444553540000;
    const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
    const DSOUND_CLASSES: [u128; 5] = [
        CLSID_DIRECTSOUND,
        CLSID_DIRECTSOUND8,
        crate::dsound8::CLSID_DIRECTSOUNDFULLDUPLEX,
        0xb0210780_89cd_11d0_af08_00a0c925cd16, // CLSID_DirectSoundCapture
        0xe4bcac13_7f99_4908_9a8e_74e3bf24b6e1, // CLSID_DirectSoundCapture8
    ];
    if DSOUND_CLASSES.contains(&clsid) {
        Some(crate::dsound8::get_class_object(ctx, rclsid, riid, ppv))
    } else {
        None
    }
}

/// QueryInterface for an interface we don't implement (IKsPropertySet for EAX, 3D buffers...):
/// refused, and counted as faked (faked.rs; in strict mode a failure, for a known interface).
/// Whether a dsound8.rs interface can be handed out: its vtable is built already (a translated
/// exe's, or one made before), or its methods are registered (the "dsound8" pseudo-DLL: always
/// under pe-interp; a program translated whole when its layout opts in, "dynamic dsound8").
/// Without them the query is refused (logged by `no_interface`).
fn dsound8_has(vtable: u32, exports: &[&str]) -> bool {
    vtable != 0
        || exports
            .iter()
            .all(|m| crate::kernel32::lookup_export(crate::dsound8::DLL, m).is_some())
}

fn no_interface(ctx: &mut Context, iface: &str, riid: u32, ppv: u32) -> u32 {
    const E_NOINTERFACE: u32 = 0x8000_4002;
    crate::faked::qi_refused(&ctx.memory, "dsound", iface, riid);
    if ppv != 0 {
        ctx.memory.write::<u32>(ppv, 0);
    }
    E_NOINTERFACE
}

// Wine: dlls/dsound/dsound.c DirectSoundCreate
#[win32_derive::dllexport(nolock)]
pub fn ordinal1(ctx: &mut Context, lpGuid: u32, ppDS: u32, pUnkOuter: u32) -> u32 {
    DirectSoundCreate(ctx, lpGuid, ppDS, pUnkOuter)
}

/// DirectSoundCreate8 (dsound.dll exports it by ordinal 11 as well as by name).
// Wine: dlls/dsound/dsound.c DirectSoundCreate8
#[win32_derive::dllexport(nolock)]
pub fn ordinal11(ctx: &mut Context, lpGuid: u32, ppDS8: u32, pUnkOuter: u32) -> u32 {
    DirectSoundCreate8(ctx, lpGuid, ppDS8, pUnkOuter)
}

#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCreate8(ctx: &mut Context, lpGuid: u32, ppDS8: u32, pUnkOuter: u32) -> u32 {
    // Wine: dlls/dsound/dsound.c DirectSoundCreate8
    if ppDS8 == 0 {
        return DSERR_INVALIDPARAM;
    }
    if pUnkOuter != 0 {
        ctx.memory.write::<u32>(ppDS8, 0);
        return DSERR_INVALIDPARAM;
    }
    if let Err(hr) = check_device(ctx, lpGuid) {
        ctx.memory.write::<u32>(ppDS8, 0);
        return hr;
    }
    let addr = crate::dsound8::create(ctx);
    ctx.memory.write(ppDS8, addr);
    DS_OK
}

// provenance: wine-informed dlls/dsound/duplex.c DirectSoundFullDuplexCreate
/// DirectSoundFullDuplexCreate: a full-duplex object, initialized (render, then capture); on
/// failure released and *ppDSFD NULL. Without a capture device it always fails (as
/// IDirectSoundFullDuplex::Initialize does, faked there).
// Wine: dlls/dsound/duplex.c DirectSoundFullDuplexCreate (NULL ppDSFD: DSERR_INVALIDPARAM; an
// outer unknown: *ppDSFD NULL, DSERR_NOAGGREGATION; DSOUND_FullDuplexCreate, then Initialize)
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundFullDuplexCreate(
    ctx: &mut Context,
    pcGuidCaptureDevice: u32,
    pcGuidRenderDevice: u32,
    pcDSCBufferDesc: u32,
    pcDSBufferDesc: u32,
    hWnd: u32,
    dwLevel: u32,
    ppDSFD: u32,
    ppDSCBuffer8: u32,
    ppDSBuffer8: u32,
    pUnkOuter: u32,
) -> u32 {
    const DSERR_NOAGGREGATION: u32 = 0x8004_0110;
    if ppDSFD == 0 {
        return DSERR_INVALIDPARAM;
    }
    if pUnkOuter != 0 {
        ctx.memory.write::<u32>(ppDSFD, 0);
        return DSERR_NOAGGREGATION;
    }
    let dsfd = crate::dsound8::full_duplex_new(ctx);
    ctx.memory.write::<u32>(ppDSFD, dsfd);
    let hr = crate::dsound8::IDirectSoundFullDuplex::Initialize(
        ctx,
        dsfd,
        pcGuidCaptureDevice,
        pcGuidRenderDevice,
        pcDSCBufferDesc,
        pcDSBufferDesc,
        hWnd,
        dwLevel,
        ppDSCBuffer8,
        ppDSBuffer8,
    );
    if hr != DS_OK {
        crate::dsound8::IDirectSoundFullDuplex::Release(ctx, dsfd);
        ctx.memory.write::<u32>(ppDSFD, 0);
    }
    hr
}

/// GetDeviceID (dsound.dll exports it by ordinal only, 9): the device GUID behind one of the
/// DSDEVID_Default* aliases, or the given GUID itself. There is one playback and one capture
/// device; their GUIDs are made up (Wine's DSDEVID_WinePlayback/Capture style), and
/// DirectSoundCreate(8) ignores the GUID anyway.
// Wine: dlls/dsound/dsound_main.c GetDeviceID
#[win32_derive::dllexport(nolock)]
pub fn ordinal9(ctx: &mut Context, pGuidSrc: u32, pGuidDest: u32) -> u32 {
    const DSERR_INVALIDPARAM: u32 = 0x80070057;
    if pGuidSrc == 0 || pGuidDest == 0 {
        return DSERR_INVALIDPARAM;
    }
    let mut guid: [u8; 16] = ctx.memory.read(pGuidSrc);
    // DSDEVID_Default{Playback,Capture,VoicePlayback,VoiceCapture}: DEF0000n-9C6D-47ED-AAF1-
    // 4DDA8F2B5C03.
    const DEFAULT_TAIL: [u8; 12] = [
        0x6d, 0x9c, 0xed, 0x47, 0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b, 0x5c, 0x03,
    ];
    let data1 = u32::from_le_bytes(guid[..4].try_into().unwrap());
    if guid[4..] == DEFAULT_TAIL && (0xdef00000..=0xdef00003).contains(&data1) {
        // Even: playback; odd: capture.
        let capture = data1 & 1 != 0;
        guid = [
            0x1d,
            0x6a,
            0x31,
            0x40,
            0x5b,
            0x60,
            0x11,
            0xd6,
            0x87,
            0xc6,
            0x00,
            0x80,
            0xad,
            0x00,
            0x02,
            if capture { 0xff } else { 0xfe },
        ];
    }
    ctx.memory.write(pGuidDest, guid);
    DS_OK
}

/// DirectSoundEnumerateA by ordinal (2).
// Wine: dlls/dsound/dsound_main.c DirectSoundEnumerateA
#[win32_derive::dllexport(nolock)]
pub fn ordinal2(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    DirectSoundEnumerateA(ctx, lpCallback, lpContext)
}

/// DirectSoundCaptureCreate: there is no capture device (games don't record), so every device
/// answers as Wine's does on a system without one: the default and playback aliases
/// DSERR_NODRIVER, any other GUID DSERR_INVALIDPARAM (no such device). Wine captures: faked.
// Wine: dlls/dsound/capture.c DirectSoundCaptureCreate, DirectSoundCaptureDevice_Initialize;
// dsound_main.c GetDeviceID, get_mmdevice
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCaptureCreate(ctx: &mut Context, lpGuid: u32, ppDSC: u32, pUnkOuter: u32) -> u32 {
    capture_create(ctx, lpGuid, ppDSC, pUnkOuter, false)
}

/// DirectSoundCaptureCreate8: as DirectSoundCaptureCreate.
// Wine: dlls/dsound/capture.c DirectSoundCaptureCreate8
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCaptureCreate8(
    ctx: &mut Context,
    lpGuid: u32,
    ppDSC8: u32,
    pUnkOuter: u32,
) -> u32 {
    capture_create(ctx, lpGuid, ppDSC8, pUnkOuter, true)
}

/// `clear_on_aggregation`: DirectSoundCaptureCreate8 sets *pp to NULL when refusing an outer
/// object; DirectSoundCaptureCreate leaves it as it was (Wine: capture.c, tests/capture.c:745-748).
fn capture_create(
    ctx: &mut Context,
    lpGuid: u32,
    pp: u32,
    pUnkOuter: u32,
    clear_on_aggregation: bool,
) -> u32 {
    const DSERR_NOAGGREGATION: u32 = 0x8004_0110;
    if pp == 0 {
        return DSERR_INVALIDPARAM;
    }
    if pUnkOuter != 0 {
        if clear_on_aggregation {
            ctx.memory.write::<u32>(pp, 0);
        }
        return DSERR_NOAGGREGATION;
    }
    ctx.memory.write::<u32>(pp, 0);
    crate::faked::faked!(
        "dsound",
        "no capture device: DirectSoundCaptureCreate fails"
    );
    capture_device_error(ctx, lpGuid)
}

/// What initializing a capture object on device `lpGuid` answers with no capture device: the
/// default devices DSERR_NODRIVER, any other GUID DSERR_INVALIDPARAM.
pub(crate) fn capture_device_error(ctx: &Context, lpGuid: u32) -> u32 {
    let default = if lpGuid == 0 {
        true
    } else {
        let g: [u8; 16] = ctx.memory.read(lpGuid);
        const DEFAULT_TAIL: [u8; 12] = [
            0x6d, 0x9c, 0xed, 0x47, 0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b, 0x5c, 0x03,
        ];
        let data1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
        g == [0; 16] || (g[4..] == DEFAULT_TAIL && (0xdef00000..=0xdef00003).contains(&data1))
    };
    if default {
        DSERR_NODRIVER
    } else {
        DSERR_INVALIDPARAM
    }
}

/// DirectSoundCaptureEnumerateA: no capture devices, so no callback (Wine reports none, not
/// even the primary driver, when there are none).
// Wine: dlls/dsound/dsound_main.c DirectSoundCaptureEnumerateA, enumerate_mmdevices
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCaptureEnumerateA(_ctx: &mut Context, lpCallback: u32, _lpContext: u32) -> u32 {
    if lpCallback == 0 {
        return DSERR_INVALIDPARAM;
    }
    crate::faked::faked!(
        "dsound",
        "no capture device: DirectSoundCaptureEnumerate lists none"
    );
    DS_OK
}

/// DirectSoundCaptureEnumerateW: as DirectSoundCaptureEnumerateA.
// Wine: dlls/dsound/dsound_main.c DirectSoundCaptureEnumerateW
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundCaptureEnumerateW(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    DirectSoundCaptureEnumerateA(ctx, lpCallback, lpContext)
}

/// DllGetClassObject: DirectSound's and DirectSound8's class factories (dsound8.rs).
// Wine: dlls/dsound/dsound_main.c DllGetClassObject
#[win32_derive::dllexport(nolock)]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    crate::dsound8::get_class_object(ctx, rclsid, riid, ppv)
}

/// DirectSoundEnumerateA: the devices, as Wine reports them with a working driver: first the
/// "Primary Sound Driver" (no GUID: the default device), then each device with its GUID; here the
/// one playback device. Stops when the callback returns FALSE.
// Wine: dlls/dsound/dsound_main.c DirectSoundEnumerateA, enumerate_mmdevices, send_device
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    enumerate(ctx, lpCallback, lpContext, false)
}

/// DirectSoundEnumerateW: DirectSoundEnumerateA with UTF-16 strings.
// Wine: dlls/dsound/dsound_main.c DirectSoundEnumerateW
#[win32_derive::dllexport(nolock)]
pub fn DirectSoundEnumerateW(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    enumerate(ctx, lpCallback, lpContext, true)
}

/// The playback device's name, as Wine's mmdevapi names a default device, and its module (the
/// device id Wine's send_device passes: "{0.0.0.00000000}.{guid}").
pub(crate) const DEVICE_NAME: &str = crate::hooks::AUDIO_DEVICE_NAME;
pub(crate) const DEVICE_MODULE: &str = crate::hooks::AUDIO_DEVICE_MODULE;

fn enumerate(ctx: &mut Context, lpCallback: u32, lpContext: u32, wide: bool) -> u32 {
    if lpCallback == 0 {
        return DSERR_INVALIDPARAM;
    }
    // The strings and the GUID live below the stack pointer for the callbacks' duration (Wine
    // mallocs them for the call), out of the callbacks' way.
    let saved_esp = ctx.cpu.regs.esp;
    let mut top = saved_esp & !3;
    let mut put = |ctx: &mut Context, bytes: &[u8]| -> u32 {
        top = top.wrapping_sub(bytes.len() as u32) & !3;
        for (i, b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(top.wrapping_add(i as u32), *b);
        }
        top
    };
    let mut string = |ctx: &mut Context, s: &str| -> u32 {
        let bytes: Vec<u8> = if wide {
            s.encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect()
        } else {
            s.bytes().chain(std::iter::once(0)).collect()
        };
        put(ctx, &bytes)
    };
    let primary = string(ctx, "Primary Sound Driver");
    let empty = string(ctx, "");
    let name = string(ctx, DEVICE_NAME);
    let module = string(ctx, DEVICE_MODULE);
    let guid = put(ctx, &PLAYBACK_DEVICE);
    ctx.cpu.regs.esp = top.wrapping_sub(16);
    let callback = ctx.indirect32(lpCallback);
    if ctx.call_guest(callback, &[0, primary, empty, lpContext]) != 0 {
        ctx.call_guest(callback, &[guid, name, module, lpContext]);
    }
    ctx.cpu.regs.esp = saved_esp;
    DS_OK
}

pub mod IDirectSound {
    use super::*;

    com_methods!(
        "IDirectSound",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateSoundBuffer",
            "GetCaps",
            "DuplicateSoundBuffer",
            "SetCooperativeLevel",
            "Compact",
            "GetSpeakerConfig",
            "SetSpeakerConfig",
            "Initialize",
        ]
    );

    /// IUnknown and IDirectSound give the object itself, IDirectSound8 only on an object made by
    /// DirectSoundCreate8 (its vtable is dsound8's); E_NOINTERFACE for IDirectSound8 on a
    /// DirectSoundCreate object is Wine's answer, not a fake. Anything else is refused (logged).
    // provenance: wine-informed dlls/dsound/dsound.c IUnknownImpl_QueryInterface (LGPL-2.1-or-later)
    // Wine: dlls/dsound/dsound.c:611-634 IUnknownImpl_QueryInterface (has_ds8)
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        const E_NOINTERFACE: u32 = 0x8000_4002;
        if ppv == 0 {
            return 0x8007_0057; // E_INVALIDARG
        }
        let Some(g) =
            crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
        else {
            return no_interface(ctx, "IDirectSound", riid, ppv);
        };
        match crate::faked::guid_name(&g) {
            // Its separate IUnknown. Wine: dsound.c IUnknownImpl_QueryInterface.
            Some("IID_IUnknown") => {
                let (unk, counted) = device::unknown(ctx, this);
                if !counted {
                    AddRef(ctx, this);
                }
                ctx.memory.write::<u32>(ppv, unk);
                return DS_OK;
            }
            Some("IID_IDirectSound") => {}
            Some("IID_IDirectSound8") => {
                if !has_ds8(ctx, this) {
                    ctx.memory.write::<u32>(ppv, 0);
                    return E_NOINTERFACE;
                }
            }
            _ => return no_interface(ctx, "IDirectSound", riid, ppv),
        }
        // (Asked of the IUnknown: the object it belongs to.)
        let obj = device::main_object(this);
        AddRef(ctx, obj);
        ctx.memory.write::<u32>(ppv, obj);
        DS_OK
    }

    /// The shared count of IDirectSound/IDirectSound8, or the IUnknown's own.
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_AddRef, IUnknownImpl_AddRef
    // provenance: wine-informed dlls/dsound/dsound.c IDirectSound8Impl_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        device::add_ref(this)
    }

    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_Release, IUnknownImpl_Release
    // provenance: wine-informed dlls/dsound/dsound.c IDirectSound8Impl_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let (left, buffers) = device::release_device(this);
        // Dropping the last DirectSound device releases its MTA usage hold; revoke any
        // ended MTA immediately rather than waiting for the next CoInitialize/CoUninitialize.
        crate::ole32::revoke_ended(ctx);
        // Its buffers go with it, playing or not, with any interfaces still held (issue 1777).
        for buffer in buffers {
            super::IDirectSoundBuffer::destroy_with_device(ctx, buffer);
        }
        // The last device gone with nothing left to play: its output ends, and the host's stream
        // is let go (Wine: DirectSoundDevice_Release stops its mixer and releases the audio
        // client), rather than left open with nothing feeding it. The next device opens another.
        // Wine: dlls/dsound/dsound.c DirectSoundDevice_destroy (mixer thread ended,
        // DSOUND_PrimaryDestroy, IAudioClient_Release)
        if left == 0 && !device::any_open() {
            let mut state = lock();
            if state.buffers.is_empty() {
                state.stream = None;
            }
        }
        left
    }

    // Wine: dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer
    #[win32_derive::dllexport(nolock)]
    pub fn CreateSoundBuffer(
        ctx: &mut Context,
        this: u32,
        lpcDSBufferDesc: u32,
        lplpDirectSoundBuffer: u32,
        pUnkOuter: u32,
    ) -> u32 {
        const DSERR_NOAGGREGATION: u32 = 0x8004_0110;
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        // Wine: DirectSoundDevice_CreateSoundBuffer: a NULL dsbd is DSERR_INVALIDPARAM; a bad one
        // faults (guest::bad_pointer: DSERR_INVALIDPARAM too).
        let Some(mut desc) = crate::Ptr::<DSBUFFERDESC>::new(lpcDSBufferDesc).read(&ctx.memory)
        else {
            if lpcDSBufferDesc != 0 {
                crate::guest::bad_pointer("IDirectSound::CreateSoundBuffer", lpcDSBufferDesc);
            }
            return DSERR_INVALIDPARAM;
        };
        // DSBUFFERDESC (36 bytes) or DSBUFFERDESC1 (20: without guid3DAlgorithm, as DirectX 3-6
        // programs pass), and somewhere to put it.
        if (desc.dwSize != 36 && desc.dwSize != 20) || lplpDirectSoundBuffer == 0 {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write::<u32>(lplpDirectSoundBuffer, 0);
        // Microsoft: IDirectSound8::CreateSoundBuffer (pUnkOuter "must be NULL";
        // DSERR_NOAGGREGATION). Wine doesn't check it.
        if pUnkOuter != 0 {
            return DSERR_NOAGGREGATION;
        }
        match check_desc(ctx, &desc) {
            Err(hr) => return hr,
            Ok(()) => {}
        }
        // Wine: dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer (from8): through
        // IDirectSound8, a 3D secondary buffer must be mono and can't have CTRLPAN (issue 1254;
        // tests/ds3d8.c:635, 643).
        // (A LOCHARDWARE one is refused first, below, as Wine refuses it before these checks.)
        if !desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER)
            && !desc.dwFlags.contains(DSBCAPS_FLAGS::LOCHARDWARE)
            && desc.dwFlags.contains(DSBCAPS_FLAGS::CTRL3D)
            && has_ds8(ctx, this)
        {
            let channels = crate::Ptr::<WAVEFORMATEX>::new(desc.lpwfxFormat)
                .read(&ctx.memory)
                .map_or(0, |f| f.nChannels);
            if channels != 1 || desc.dwFlags.contains(DSBCAPS_FLAGS::CTRLPAN) {
                return DSERR_INVALIDPARAM;
            }
        }
        // A device has one primary buffer: asked for again, the same one, AddRef'd atomically
        // under dsound::STATE (rank 33) -> dsound::DEVICES (rank 37).
        if desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER) {
            let mut state = lock();
            let have = device::primary(this);
            if have != 0
                && let Some(buf) = state.buffers.get_mut(&have)
            {
                buf.refs = buf.refs.saturating_add(1);
                drop(state);
                ctx.memory.write::<u32>(lplpDirectSoundBuffer, have);
                return DS_OK;
            }
        }
        // No hardware mixing: a secondary buffer that must be in hardware is refused, so a game
        // probing for hardware (3D) voices falls back to software ones, as under Wine and under
        // Windows since Vista (Blood Money probes with 0x300b4 and then uses 0x300b0 voices, as
        // under Wine).
        // Wine: dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer ("unable to create
        // hardware buffer").
        let primary = desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER);
        if !primary && desc.dwFlags.contains(DSBCAPS_FLAGS::LOCHARDWARE) {
            log::warn!(
                "dsound: CreateSoundBuffer flags {:#x}: unable to create hardware buffer: DSERR_UNSUPPORTED",
                desc.dwFlags.bits()
            );
            return DSERR_UNSUPPORTED;
        }
        // The primary buffer ignores DSBCAPS_LOC* and is always in software.
        // Wine: dlls/dsound/dsound.c DirectSoundDevice_CreateSoundBuffer (primary branch).
        if primary {
            desc.dwFlags.remove(DSBCAPS_FLAGS::LOCHARDWARE);
            desc.dwFlags.insert(DSBCAPS_FLAGS::LOCSOFTWARE);
        }
        // A secondary buffer of DSBSIZE_MIN (4) to DSBSIZE_MAX (0x0FFFFFFF) bytes, as DirectSound
        // checks: 0 is no buffer to play, and a garbage size would be gigabytes of heap.
        let bytes = desc.dwBufferBytes;
        if !desc.dwFlags.contains(DSBCAPS_FLAGS::PRIMARYBUFFER)
            && !(4..=0x0FFF_FFFF).contains(&bytes)
        {
            log::warn!("dsound: CreateSoundBuffer of {bytes} bytes: DSERR_INVALIDPARAM");
            return DSERR_INVALIDPARAM;
        }

        // The format is read before the buffer object exists, so a bad pointer leaves none.
        // Wine reads *dsbd->lpwfxFormat (a bad pointer faults: guest::bad_pointer,
        // DSERR_INVALIDPARAM).
        let wave = if desc.lpwfxFormat != 0 {
            let Some(fmt) = crate::Ptr::<WAVEFORMATEX>::new(desc.lpwfxFormat).read(&ctx.memory)
            else {
                crate::guest::bad_pointer("IDirectSound::CreateSoundBuffer", desc.lpwfxFormat);
                return DSERR_INVALIDPARAM;
            };
            Some(fmt)
        } else {
            None
        };
        // Wine: dlls/dsound/buffer.c secondarybuffer_create (dsb->pwfx = DSOUND_CopyFormat).
        let raw_format = match &wave {
            Some(fmt) if !primary => copy_format(&ctx.memory, desc.lpwfxFormat, fmt),
            _ => Vec::new(),
        };
        let addr = IDirectSoundBuffer::new(ctx);

        let format = if let Some(fmt) = wave {
            let mut format = WaveFormat::from_wave(&fmt);
            // WAVEFORMATEXTENSIBLE's SubFormat (its first byte: 1 PCM, 3 IEEE float; check_desc
            // refused any other) at offset 24.
            if fmt.wFormatTag == 0xfffe && !primary {
                format.float =
                    crate::guest::bytes(&ctx.memory, desc.lpwfxFormat.wrapping_add(24), 1)
                        == Some(&[3][..]);
            }
            if !primary && !format.mixable() {
                // Wine's mixer has no reader for it either (mixer.c getbpp, 1 to 4 bytes).
                let (tag, bits) = (fmt.wFormatTag, format.bits);
                log::warn!("dsound: format {tag} with {bits}-bit samples is mixed as silence");
                crate::faked::faked!(
                    "dsound",
                    "CreateSoundBuffer: samples over 32 bits, or float other than 32-bit: mixed \
                     as silence (Wine's mixer reads none of them either)"
                );
            }
            format
        } else {
            WaveFormat::default()
        };

        log::info!(
            "dsound: {} buffer, {} bytes, {} Hz, {} ch, {} bit, flags {:#x}",
            if primary { "primary" } else { "secondary" },
            desc.dwBufferBytes,
            format.rate,
            format.channels,
            format.bits,
            desc.dwFlags.bits()
        );
        report_faked_caps(desc.dwFlags);
        let mut state = lock();
        if primary
            && let Some(existing) =
                device::set_primary_if_absent(this, addr, |p| state.buffers.contains_key(&p))
        {
            if let Some(buf) = state.buffers.get_mut(&existing) {
                buf.refs = buf.refs.saturating_add(1);
            }
            drop(state);
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, addr);
            ctx.memory.write(lplpDirectSoundBuffer, existing);
            return DS_OK;
        }
        // The primary buffer describes the output mix rather than holding
        // samples, so it gets no memory of its own.
        let (data, size) = if primary {
            (0, 0)
        } else {
            // Wine: dlls/dsound/buffer.c secondarybuffer_create: a size that isn't a whole
            // number of blocks (nBlockAlign) is rounded up to one.
            let block = format.frame_bytes().max(1);
            let size = match desc.dwBufferBytes.checked_rem(block).unwrap_or(0) {
                0 => desc.dwBufferBytes,
                r => desc.dwBufferBytes.saturating_add(block.saturating_sub(r)),
            };
            (state.heap().alloc(&mut ctx.memory, size), size)
        };
        state.buffers.insert(
            addr,
            Buffer {
                refs: 1,
                addr: data,
                size,
                orig_rate: format.rate,
                locks: Vec::new(),
                placed: false,
                ending: None,
                raw_format,
                format,
                primary,
                caps_flags: desc.dwFlags,
                playing: false,
                looping: false,
                cursor: 0.0,
                mixed: 0.0,
                played: 0.0,
                volume: 0,
                pan: 0,
                refills: 0,
                since_play: 0,
                kept_logged: false,
                ahead: 0.0,
                trace: Trace::default(),
                hist: Hist::default(),
                written: Written::default(),
                plays_total: 0,
                created_ms: vclock_ms(),
                ds3d: desc
                    .dwFlags
                    .contains(DSBCAPS_FLAGS::CTRL3D)
                    .then(Default::default),
                gains3d: None,
                notifies: Vec::new(),
                events: Vec::new(),
            },
        );
        if desc.dwFlags.contains(DSBCAPS_FLAGS::CTRL3D) {
            state.update_3d(addr);
        }
        if !primary {
            device::adopt(this, addr);
        }
        drop(state);

        ctx.memory.write(lplpDirectSoundBuffer, addr);
        DS_OK
    }

    // provenance: wine-data dlls/dsound/dsound.c DirectSoundDevice_Create (lines 294-313), IDirectSound8Impl_GetCaps (lines 730-760) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_GetCaps, with the caps DirectSoundDevice_Create
    // sets: a software mixer (every format, continuous rate, "certified"), one primary buffer,
    // one hardware mixing buffer at most and none free, no hardware 3D buffers or memory.
    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDSCaps: u32) -> u32 {
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        if lpDSCaps == 0 {
            return DSERR_INVALIDPARAM;
        }
        const DSCAPS_PRIMARYMONO: u32 = 0x0000_0001;
        const DSCAPS_PRIMARYSTEREO: u32 = 0x0000_0002;
        const DSCAPS_PRIMARY8BIT: u32 = 0x0000_0004;
        const DSCAPS_PRIMARY16BIT: u32 = 0x0000_0008;
        const DSCAPS_CONTINUOUSRATE: u32 = 0x0000_0010;
        const DSCAPS_CERTIFIED: u32 = 0x0000_0040;
        const DSCAPS_SECONDARYMONO: u32 = 0x0000_0100;
        const DSCAPS_SECONDARYSTEREO: u32 = 0x0000_0200;
        const DSCAPS_SECONDARY8BIT: u32 = 0x0000_0400;
        const DSCAPS_SECONDARY16BIT: u32 = 0x0000_0800;
        const DSBFREQUENCY_MIN: u32 = 100;
        const DSBFREQUENCY_MAX: u32 = 200_000;
        let size = ctx.memory.read::<u32>(lpDSCaps);
        if (size as usize) < std::mem::size_of::<DSCAPS>() {
            log::warn!("dsound: GetCaps dwSize {size}: DSERR_INVALIDPARAM");
            return DSERR_INVALIDPARAM;
        }
        // Wine sets every field but dwSize and the two reserved ones (left as the caller had
        // them).
        let caps = DSCAPS {
            dwSize: size,
            dwFlags: DSCAPS_PRIMARY8BIT
                | DSCAPS_PRIMARY16BIT
                | DSCAPS_PRIMARYMONO
                | DSCAPS_PRIMARYSTEREO
                | DSCAPS_SECONDARY8BIT
                | DSCAPS_SECONDARY16BIT
                | DSCAPS_SECONDARYMONO
                | DSCAPS_SECONDARYSTEREO
                | DSCAPS_CONTINUOUSRATE
                | DSCAPS_CERTIFIED,
            dwMinSecondarySampleRate: DSBFREQUENCY_MIN,
            dwMaxSecondarySampleRate: DSBFREQUENCY_MAX,
            dwPrimaryBuffers: 1,
            dwMaxHwMixingAllBuffers: 1,
            dwMaxHwMixingStaticBuffers: 1,
            dwMaxHwMixingStreamingBuffers: 1,
            dwReserved1: ctx.memory.read::<u32>(lpDSCaps.wrapping_add(88)),
            dwReserved2: ctx.memory.read::<u32>(lpDSCaps.wrapping_add(92)),
            ..Default::default()
        };
        ctx.memory.write(lpDSCaps, caps);
        DS_OK
    }

    // Wine: dlls/dsound/dsound.c DirectSoundDevice_DuplicateSoundBuffer
    #[win32_derive::dllexport(nolock)]
    pub fn DuplicateSoundBuffer(
        ctx: &mut Context,
        this: u32,
        pDSBufferOriginal: u32,
        ppDSBufferDuplicate: u32,
    ) -> u32 {
        // Wine: dlls/dsound/dsound.c DirectSoundDevice_DuplicateSoundBuffer (no device:
        // DSERR_UNINITIALIZED)
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        if pDSBufferOriginal == 0 || ppDSBufferDuplicate == 0 {
            return DSERR_INVALIDPARAM;
        }
        match lock().buffers.get(&pDSBufferOriginal) {
            None => return DSERR_INVALIDPARAM,
            Some(original) if original.primary => {
                log::warn!("dsound: DuplicateSoundBuffer of the primary buffer: DSERR_INVALIDCALL");
                ctx.memory.write::<u32>(ppDSBufferDuplicate, 0);
                return DSERR_INVALIDCALL;
            }
            Some(_) => {}
        }
        let addr = IDirectSoundBuffer::new(ctx);

        let mut state = lock();
        let Some(original) = state.buffers.get(&pDSBufferOriginal) else {
            return DSERR_INVALIDPARAM;
        };
        // A duplicate shares the original's samples but plays independently.
        let duplicate = Buffer {
            refs: 1,
            addr: original.addr,
            size: original.size,
            format: original.format,
            orig_rate: original.orig_rate,
            locks: Vec::new(),
            placed: false,
            ending: None,
            raw_format: original.raw_format.clone(),
            primary: original.primary,
            caps_flags: original.caps_flags,
            playing: false,
            looping: false,
            cursor: 0.0,
            mixed: 0.0,
            played: 0.0,
            volume: original.volume,
            pan: original.pan,
            refills: 0,
            since_play: 0,
            kept_logged: false,
            ahead: 0.0,
            trace: Trace::default(),
            hist: Hist::default(),
            // The same samples: what was written to the original (and its hash).
            written: original.written,
            plays_total: 0,
            created_ms: vclock_ms(),
            ds3d: original.ds3d.clone(),
            gains3d: original.gains3d,
            notifies: Vec::new(),
            events: Vec::new(),
        };
        state.buffers.insert(addr, duplicate);
        drop(state);
        device::adopt(this, addr);

        ctx.memory.write(ppDSBufferDuplicate, addr);
        DS_OK
    }

    /// The level is recorded (Compact needs DSSCL_PRIORITY); we always have exclusive use of
    /// the host's audio output, so no level reopens anything (Wine reopens the device for
    /// DSSCL_WRITEPRIMARY).
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_SetCooperativeLevel
    // provenance: wine-informed dlls/dsound/dsound.c IDirectSound8Impl_SetCooperativeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn SetCooperativeLevel(_ctx: &mut Context, this: u32, _hwnd: u32, dwLevel: u32) -> u32 {
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        if dwLevel == DSSCL_WRITEPRIMARY {
            // Issue 1782: no self-mixed primary (Lock refuses it below).
            crate::faked::faked!(
                "dsound",
                "SetCooperativeLevel(DSSCL_WRITEPRIMARY): accepted, but the primary buffer can't \
                 be locked (DSERR_UNSUPPORTED): a program mixing into it is silent"
            );
        }
        device::set_priolevel(this, dwLevel);
        DS_OK
    }

    /// Nothing to defragment: DS_OK at DSSCL_PRIORITY or above, else DSERR_PRIOLEVELNEEDED.
    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_Compact
    // provenance: wine-informed dlls/dsound/dsound.c IDirectSound8Impl_Compact
    #[win32_derive::dllexport(nolock)]
    pub fn Compact(_ctx: &mut Context, this: u32) -> u32 {
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        if device::priolevel(this) < device::DSSCL_PRIORITY {
            return DSERR_PRIOLEVELNEEDED;
        }
        DS_OK
    }

    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_GetSpeakerConfig (NULL: DSERR_INVALIDPARAM)
    // provenance: wine-informed dlls/dsound/dsound.c IDirectSound8Impl_GetSpeakerConfig
    #[win32_derive::dllexport(nolock)]
    pub fn GetSpeakerConfig(ctx: &mut Context, this: u32, lpdwSpeakerConfig: u32) -> u32 {
        const DSSPEAKER_STEREO: u32 = 2;
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        if lpdwSpeakerConfig == 0 {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write::<u32>(lpdwSpeakerConfig, DSSPEAKER_STEREO);
        DS_OK
    }

    // Wine: dlls/dsound/dsound.c IDirectSound8Impl_SetSpeakerConfig ("NOP on Vista and above")
    #[win32_derive::dllexport(nolock)]
    pub fn SetSpeakerConfig(_ctx: &mut Context, this: u32, _dwSpeakerConfig: u32) -> u32 {
        if !device::initialized(this) {
            return DSERR_UNINITIALIZED;
        }
        DS_OK
    }

    /// Makes the device of an object CoCreateInstance made (DSERR_ALREADYINITIALIZED for one
    /// that has it); the device a GUID names as DirectSoundCreate checks it.
    // Wine: dlls/dsound/dsound.c DirectSoundDevice_Initialize
    // provenance: wine-informed dlls/dsound/dsound.c DirectSoundDevice_Initialize
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(ctx: &mut Context, this: u32, lpGuid: u32) -> u32 {
        if device::initialized(this) {
            return DSERR_ALREADYINITIALIZED;
        }
        if let Err(hr) = check_device(ctx, lpGuid) {
            return hr;
        }
        device::initialize(this);
        DS_OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "dsound", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, "dsound", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

pub mod IDirectSoundBuffer {
    use super::*;

    com_methods!(
        "IDirectSoundBuffer",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetCaps",
            "GetCurrentPosition",
            "GetFormat",
            "GetVolume",
            "GetPan",
            "GetFrequency",
            "GetStatus",
            "Initialize",
            "Lock",
            "Play",
            "SetCurrentPosition",
            "SetFormat",
            "SetVolume",
            "SetPan",
            "SetFrequency",
            "Stop",
            "Unlock",
            "Restore",
        ]
    );

    /// The buffer itself as IUnknown or IDirectSoundBuffer, its IKsPropertySet (no property
    /// set supported, as Wine's), a CTRL3D secondary buffer's IDirectSound3DBuffer and the
    /// primary buffer's IDirectSound3DListener (dsound8.rs's objects), anything else refused
    /// (logged).
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            return 0x8007_0057; // E_INVALIDARG
        }
        let g: [u8; 16] = ctx.memory.read(riid);
        let found = match crate::faked::guid_name(&g) {
            Some("IID_IUnknown" | "IID_IDirectSoundBuffer")
                if lock().buffers.contains_key(&this) =>
            {
                AddRef(ctx, this);
                Some(this)
            }
            Some("IID_IKsPropertySet") => crate::dsound_propset::for_buffer(ctx, this),
            // Wine: primary.c PrimaryBufferImpl_QueryInterface: the primary buffer has no
            // IDirectSoundBuffer8 (tests/dsound8.c:504, :1002-1005), Wine's answer, not a fake.
            Some("IID_IDirectSoundBuffer8") if is_primary(this) => {
                ctx.memory.write::<u32>(ppv, 0);
                return 0x8000_4002; // E_NOINTERFACE
            }
            // Wine: buffer.c hands a secondary CTRL3D buffer its IDirectSound3DBuffer;
            // primary.c hands the primary buffer the device's IDirectSound3DListener.
            Some("IID_IDirectSound3DBuffer") => {
                let (live, is_3d) = {
                    let state = lock();
                    let b = state.buffers.get(&this);
                    (
                        b.is_some(),
                        b.is_some_and(|b| {
                            !b.primary && b.caps_flags.contains(DSBCAPS_FLAGS::CTRL3D)
                        }),
                    )
                };
                // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
                // Wine: buffer.c:920-928 (no DSBCAPS_CTRL3D: E_NOINTERFACE) and primary.c (the
                // primary buffer has none): Wine's answers for a live buffer, not fakes (issue
                // 1985); a `this` that isn't one stays a logged refusal.
                if live && !is_3d {
                    ctx.memory.write::<u32>(ppv, 0);
                    return 0x8000_4002; // E_NOINTERFACE
                }
                (is_3d
                    && dsound8_has(
                        com::built(
                            ctx,
                            std::ptr::addr_of!(crate::dsound8::IDirectSound3DBuffer::VTABLE),
                            crate::dsound8::DLL,
                            crate::dsound8::IDirectSound3DBuffer::EXPORTS,
                        ),
                        crate::dsound8::IDirectSound3DBuffer::EXPORTS,
                    ))
                .then(|| crate::dsound8::IDirectSound3DBuffer::of_buffer(ctx, this))
            }
            // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_QueryInterface
            // Wine: buffer.c:909-917: a CTRLPOSITIONNOTIFY buffer's IDirectSoundNotify (one
            // interface, AddRef'd); without the flag E_NOINTERFACE, Wine's answer (not a fake).
            Some("IID_IDirectSoundNotify") => {
                let notify = lock().buffers.get(&this).is_some_and(|b| {
                    !b.primary && b.caps_flags.contains(DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY)
                });
                if !notify {
                    ctx.memory.write::<u32>(ppv, 0);
                    return 0x8000_4002; // E_NOINTERFACE
                }
                dsound8_has(
                    com::built(
                        ctx,
                        std::ptr::addr_of!(crate::dsound8::IDirectSoundNotify::VTABLE),
                        crate::dsound8::DLL,
                        crate::dsound8::IDirectSoundNotify::EXPORTS,
                    ),
                    crate::dsound8::IDirectSoundNotify::EXPORTS,
                )
                .then(|| crate::dsound8::IDirectSoundNotify::of_buffer(ctx, this))
            }
            Some("IID_IDirectSound3DListener") => {
                let (live, primary) = {
                    let state = lock();
                    let b = state.buffers.get(&this);
                    (b.is_some(), b.is_some_and(|b| b.primary))
                };
                // Wine: buffer.c:930-933: a secondary buffer has no listener (E_NOINTERFACE),
                // Wine's answer for a live buffer, not a fake (issue 1985); a `this` that isn't
                // one stays a logged refusal.
                if live && !primary {
                    ctx.memory.write::<u32>(ppv, 0);
                    return 0x8000_4002; // E_NOINTERFACE
                }
                (primary
                    && dsound8_has(
                        com::built(
                            ctx,
                            std::ptr::addr_of!(crate::dsound8::IDirectSound3DListener::VTABLE),
                            crate::dsound8::DLL,
                            crate::dsound8::IDirectSound3DListener::EXPORTS,
                        ),
                        crate::dsound8::IDirectSound3DListener::EXPORTS,
                    ))
                .then(|| crate::dsound8::IDirectSound3DListener::new(ctx, this))
            }
            _ => None,
        };
        match found {
            Some(obj) => {
                ctx.memory.write::<u32>(ppv, obj);
                DS_OK
            }
            None => no_interface(ctx, "IDirectSoundBuffer", riid, ppv),
        }
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        match state.buffers.get_mut(&this) {
            Some(buffer) => {
                buffer.refs += 1;
                buffer.refs
            }
            None => 0,
        }
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        if let Some(buffer) = state.buffers.get_mut(&this) {
            buffer.refs = buffer.refs.saturating_sub(1);
            // The primary buffer is the device's: released to 0 it stays, and an AddRef
            // after that counts from 0 again (Wine: dlls/dsound/primary.c
            // PrimaryBufferImpl_Release, which only drops the device's reference count).
            // A buffer whose IDirectSound3DBuffer, IDirectSoundNotify or IKsPropertySet is
            // still referenced lives on (Wine's numIfaces: buffer.c
            // IDirectSoundBufferImpl_Release, sound3d.c:419-430, IKsPropertySetImpl_AddRef).
            if buffer.refs > 0
                || buffer.primary
                || crate::dsound8::IDirectSound3DBuffer::holds(this)
                || crate::dsound8::IDirectSoundNotify::holds(this)
                || crate::dsound_propset::holds(this)
            {
                return buffer.refs;
            }
        }
        destroy(ctx, &mut state, this);
        drop(state);
        // The buffer's effects go with it (Wine: buffer.c secondarybuffer_destroy releases each
        // filter's IMediaObject), outside the lock: their Release is the program's code.
        crate::dsound8::release_fx(ctx, this);
        0
    }

    // provenance: wine-informed dlls/dsound/sound3d.c IDirectSound3DBufferImpl_Release (LGPL-2.1-or-later)
    /// The last of `this`'s interfaces is released: it goes, with its 3D interface.
    fn destroy(ctx: &mut Context, state: &mut State, this: u32) {
        crate::dsound8::IDirectSound3DBuffer::forget(this);
        crate::dsound8::IDirectSoundNotify::forget(this);
        crate::dsound_propset::forget(this);
        device::forget_buffer(this);
        if let Some(buffer) = state.buffers.remove(&this) {
            if crate::bot::on() {
                let mut released = RELEASED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if released.0.len() < 256 {
                    released.0.push(buffer_json(this, &buffer, true));
                } else {
                    released.1 = released.1.saturating_add(1);
                }
            }
            if tracing() && buffer.size > 32 {
                trace_line(format!(
                    "dsound trace {this:#x}: released, {} B {} Hz, {}, mixed {:.0} frames since Play, ahead {:.0}, written {} B, first 256 KiB hash {:08x}",
                    buffer.size,
                    buffer.format.rate,
                    if buffer.playing { "playing" } else { "stopped" },
                    buffer.mixed,
                    buffer.ahead,
                    buffer.written.bytes,
                    buffer.written.hash
                ));
            }
            // Duplicates share their original's samples, so only free memory
            // that no surviving buffer still points at.
            let shared = state
                .buffers
                .values()
                .any(|other| other.addr == buffer.addr);
            if buffer.addr != 0 && !shared {
                state.heap().free(&mut ctx.memory, buffer.addr);
            }
        }
    }

    /// `this`'s device was released: the buffer goes whatever its counts, its 3D and notify
    /// interfaces and effects with it.
    // Wine: dlls/dsound/dsound.c DirectSoundDevice_Release -> buffer.c secondarybuffer_destroy,
    // primary.c DSOUND_PrimaryDestroy
    pub(crate) fn destroy_with_device(ctx: &mut Context, this: u32) {
        let mut state = lock();
        if !state.buffers.contains_key(&this) {
            return;
        }
        destroy(ctx, &mut state, this);
        drop(state);
        crate::dsound8::release_fx(ctx, this);
    }

    /// `this`'s IDirectSound3DBuffer was released to 0: the buffer goes too if its own count is
    /// 0 already (sound3d.c:419-430).
    pub(crate) fn destroy_if_released(ctx: &mut Context, this: u32) {
        let mut state = lock();
        if state
            .buffers
            .get(&this)
            .is_some_and(|b| b.refs == 0 && !b.primary)
            && !crate::dsound8::IDirectSound3DBuffer::holds(this)
            && !crate::dsound8::IDirectSoundNotify::holds(this)
            && !crate::dsound_propset::holds(this)
        {
            destroy(ctx, &mut state, this);
            drop(state);
            crate::dsound8::release_fx(ctx, this);
        }
    }

    #[win32_derive::dllexport(nolock)]
    pub fn GetCaps(ctx: &mut Context, this: u32, lpDSBufferCaps: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let (flags, size) = (buffer.caps_flags, buffer.size);
        drop(state);
        // Wine: buffer.c IDirectSoundBufferImpl_GetCaps: caps == NULL is DSERR_INVALIDPARAM
        // (issue 1783: it read and wrote guest address 0).
        if lpDSBufferCaps == 0 {
            return DSERR_INVALIDPARAM;
        }
        // dwSize is the caller's, and it tells us how much it expects back.
        let dwSize = ctx.memory.read::<u32>(lpDSBufferCaps);
        if (dwSize as usize) < std::mem::size_of::<DSBCAPS>() {
            return DSERR_INVALIDPARAM;
        }
        // Every buffer is mixed in software (CreateSoundBuffer refuses LOCHARDWARE ones).
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCaps.
        let flags = flags | DSBCAPS_FLAGS::LOCSOFTWARE;
        ctx.memory.write(
            lpDSBufferCaps,
            DSBCAPS {
                dwSize,
                dwFlags: flags,
                dwBufferBytes: size,
                dwUnlockTransferRate: 0,
                dwPlayCpuOverhead: 0,
            },
        );
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetCurrentPosition (the cursors from
    // mixer.c's cp_fields); the mixer is pumped at most once per host ms here, with the same answers.
    #[win32_derive::dllexport(nolock)]
    pub fn GetCurrentPosition(
        ctx: &mut Context,
        this: u32,
        pdwCurrentPlayCursor: u32,
        pdwCurrentWriteCursor: u32,
    ) -> u32 {
        // Asking where playback is has to move it along first, or an app that
        // polls in a tight loop would never see it advance. At most once a host ms: a game that
        // polls every voice each tick (Blood Money's sound thread), or spins on one cursor
        // (Bink), would otherwise mix in tiny steps under the lock on every call. (Wine's
        // GetCurrentPosition only reads the cursors its mixer thread keeps: dlls/dsound/buffer.c
        // IDirectSoundBufferImpl_GetCurrentPosition.)
        let now = host::host().time();
        if position_pump_due(now) {
            pump_from_app(ctx);
        }
        crate::hooks::mark_audio_timer();
        note_thread(ctx, 1);
        let mut state = lock();
        let queued = host_queued_frames(&mut state);
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let (play, write) = buffer.report_positions(queued);
        if poslog() {
            log_position(this, buffer, (play, write), queued, now);
        }
        if histlog() {
            hist_position(this, buffer, play, queued, now);
            state.hist_tick();
        }
        drop(state);

        if pdwCurrentPlayCursor != 0 {
            ctx.memory.write(pdwCurrentPlayCursor, play);
        }
        if pdwCurrentWriteCursor != 0 {
            ctx.memory.write(pdwCurrentWriteCursor, write);
        }
        DS_OK
    }

    #[win32_derive::dllexport(nolock)]
    pub fn GetFormat(
        ctx: &mut Context,
        this: u32,
        lpwfxFormat: u32,
        dwSizeAllocated: u32,
        lpdwSizeWritten: u32,
    ) -> u32 {
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetFormat and primary.c
        // PrimaryBufferImpl_GetFormat: the copy SetFormat/CreateSoundBuffer kept (issue 1340),
        // sizeof(WAVEFORMATEX) + cbSize bytes. A NULL format reports that size (and needs
        // lpdwSizeWritten); too small a buffer is DSERR_INVALIDPARAM, a secondary buffer copying
        // what fits and the primary writing 0.
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        let primary = buffer.primary;
        let bytes = format_bytes(buffer);
        drop(state);

        let size = bytes.len() as u32;
        if lpwfxFormat == 0 {
            if lpdwSizeWritten == 0 {
                return DSERR_INVALIDPARAM;
            }
            ctx.memory.write::<u32>(lpdwSizeWritten, size);
            return DS_OK;
        }
        let (n, hr) = if dwSizeAllocated >= size {
            (size, DS_OK)
        } else if primary {
            (0, DSERR_INVALIDPARAM)
        } else {
            (dwSizeAllocated, DSERR_INVALIDPARAM)
        };
        let n = n as usize;
        for (i, b) in bytes.iter().take(n).enumerate() {
            ctx.memory
                .write::<u8>(lpwfxFormat.wrapping_add(i as u32), *b);
        }
        if lpdwSizeWritten != 0 {
            ctx.memory.write::<u32>(lpdwSizeWritten, n as u32);
        }
        hr
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetVolume (DSBCAPS_CTRLVOLUME or
    // DSERR_CONTROLUNAVAIL, then a NULL pointer DSERR_INVALIDPARAM).
    #[win32_derive::dllexport(nolock)]
    pub fn GetVolume(ctx: &mut Context, this: u32, lplVolume: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLVOLUME) {
            return DSERR_CONTROLUNAVAIL;
        }
        if lplVolume == 0 {
            return DSERR_INVALIDPARAM;
        }
        let volume = buffer.volume;
        drop(state);
        ctx.memory.write::<i32>(lplVolume, volume);
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetPan (DSBCAPS_CTRLPAN or
    // DSERR_CONTROLUNAVAIL, then a NULL pointer DSERR_INVALIDPARAM).
    #[win32_derive::dllexport(nolock)]
    pub fn GetPan(ctx: &mut Context, this: u32, lplPan: u32) -> u32 {
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLPAN) {
            return DSERR_CONTROLUNAVAIL;
        }
        if lplPan == 0 {
            return DSERR_INVALIDPARAM;
        }
        let pan = buffer.pan;
        drop(state);
        ctx.memory.write::<i32>(lplPan, pan);
        DS_OK
    }

    #[win32_derive::dllexport(nolock)]
    pub fn GetFrequency(ctx: &mut Context, this: u32, lpdwFrequency: u32) -> u32 {
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetFrequency (NULL:
        // DSERR_INVALIDPARAM)
        if lpdwFrequency == 0 {
            return DSERR_INVALIDPARAM;
        }
        let state = lock();
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Wine: dlls/dsound/primary.c PrimaryBufferImpl_GetFrequency (without
        // DSBCAPS_CTRLFREQUENCY: DSERR_CONTROLUNAVAIL)
        if buffer.primary && !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLFREQUENCY) {
            return DSERR_CONTROLUNAVAIL;
        }
        let rate = buffer.format.rate;
        drop(state);
        ctx.memory.write::<u32>(lpdwFrequency, rate);
        DS_OK
    }

    #[win32_derive::dllexport(nolock)]
    pub fn GetStatus(ctx: &mut Context, this: u32, lpdwStatus: u32) -> u32 {
        const DSBSTATUS_PLAYING: u32 = 0x0001;
        const DSBSTATUS_LOOPING: u32 = 0x0004;
        const DSBSTATUS_LOCSOFTWARE: u32 = 0x0010;
        // Games wait for a sound to finish by polling this, without pumping
        // messages meanwhile. Mixing here is what lets that wait end: otherwise
        // the app waits for playback that only advances when the app moves on.
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetStatus (NULL: DSERR_INVALIDPARAM)
        if lpdwStatus == 0 {
            return DSERR_INVALIDPARAM;
        }
        pump_from_app(ctx);
        let mut state = lock();
        // A one-shot heard to its end stops here too (pump doesn't run inside a timer callback).
        let settled = state.settle();
        let Some(buffer) = state.buffers.get(&this) else {
            drop(state);
            signal_events(settled);
            return DSERR_INVALIDPARAM;
        };
        let mut status = 0;
        if buffer.playing {
            status |= DSBSTATUS_PLAYING;
            if buffer.looping {
                status |= DSBSTATUS_LOOPING;
            }
        }
        // A deferred buffer, once placed, is in software. Wine: dlls/dsound/buffer.c
        // IDirectSoundBufferImpl_GetStatus reports it from creation (todo_wine at dsound8.c:1902);
        // Windows only after AcquireResources or Play (issue 1365).
        if buffer.caps_flags.contains(DSBCAPS_FLAGS::LOCDEFER) && buffer.placed {
            status |= DSBSTATUS_LOCSOFTWARE;
        }
        drop(state);
        signal_events(settled);
        ctx.memory.write::<u32>(lpdwStatus, status);
        DS_OK
    }

    /// A buffer CreateSoundBuffer made is initialized already.
    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Initialize (DSERR_ALREADYINITIALIZED).
    #[win32_derive::dllexport(nolock)]
    pub fn Initialize(
        _ctx: &mut Context,
        _this: u32,
        _lpDirectSound: u32,
        _lpcDSBufferDesc: u32,
    ) -> u32 {
        DSERR_ALREADYINITIALIZED
    }

    /// Hand out pointers straight into the buffer's memory. The app writes
    /// samples there and the mixer reads them from the same place, so Unlock
    /// has nothing to copy back. A region running past the end of the buffer
    /// continues at its start, in the second pointer.
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        dwOffset: u32,
        dwBytes: u32,
        ppvAudioPtr1: u32,
        pdwAudioBytes1: u32,
        ppvAudioPtr2: u32,
        pdwAudioBytes2: u32,
        dwFlags: DSBLOCK,
    ) -> u32 {
        crate::hooks::mark_audio_timer();
        note_thread(ctx, 0);
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Lock. Both first-region pointers
        // are required; the results start out null and 0. Windows (tests/dsound.c:1920/1928,
        // todo_wine) nulls *ppvAudioPtr1 before refusing a missing pdwAudioBytes1, and leaves
        // the second pair alone.
        if ppvAudioPtr1 == 0 {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write::<u32>(ppvAudioPtr1, 0);
        if pdwAudioBytes1 == 0 {
            return DSERR_INVALIDPARAM;
        }
        ctx.memory.write::<u32>(pdwAudioBytes1, 0);
        if ppvAudioPtr2 != 0 {
            ctx.memory.write::<u32>(ppvAudioPtr2, 0);
        }
        if pdwAudioBytes2 != 0 {
            ctx.memory.write::<u32>(pdwAudioBytes2, 0);
        }
        let mut state = lock();
        let queued = host_queued_frames(&mut state);
        if let Some(b) = state.buffers.get_mut(&this) {
            b.trace.locks += 1;
            b.hist.locks = b.hist.locks.saturating_add(1);
        }
        let Some(buffer) = state.buffers.get(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if buffer.primary {
            // Wine: dlls/dsound/primary.c PrimaryBufferImpl_Lock: below DSSCL_WRITEPRIMARY
            // DSERR_PRIOLEVELNEEDED. Under it Wine hands out the device buffer to mix into; we
            // have none (issue 1782): refused, logged.
            if device::priolevel_of_primary(this) != Some(DSSCL_WRITEPRIMARY) {
                return DSERR_PRIOLEVELNEEDED;
            }
            crate::faked::faked!(
                "dsound",
                "primary buffer Lock under DSSCL_WRITEPRIMARY: no device buffer to mix into, \
                 DSERR_UNSUPPORTED (Wine hands one out)"
            );
            return DSERR_UNSUPPORTED;
        }

        let size = buffer.size;
        let offset = if dwFlags.contains(DSBLOCK::FROMWRITECURSOR) {
            buffer.positions(queued).1
        } else {
            dwOffset
        };
        let len = if dwFlags.contains(DSBLOCK::ENTIREBUFFER) {
            size
        } else {
            dwBytes
        };
        // A cursor past the buffer or more bytes than it holds: refused, as Wine's. Logged with
        // the cursors: a program that sizes its locks from them (issue 2147) shows why.
        if offset >= size || len > size {
            let (play, write) = buffer.positions(queued);
            log::warn!(
                "dsound: Lock {this:#x} of {len} B at {offset} (flags {:#x}) on {size} B: \
                 DSERR_INVALIDPARAM; play {play} write {write}, {}",
                dwFlags.bits(),
                buffer.hist_state(queued)
            );
            return DSERR_INVALIDPARAM;
        }
        // Zero bytes without DSBLOCK_ENTIREBUFFER: refused, every out-parameter left null and 0
        // (Windows, tests/dsound.c:1912, todo_wine: Wine hands out the cursor's pointer).
        if len == 0 {
            return DSERR_INVALIDPARAM;
        }
        // The second region is non-null only when the region wraps; otherwise it stays null, as
        // some callers expect.
        let len1 = len.min(size.saturating_sub(offset));
        let len2 = len.saturating_sub(len1);
        let ptr1 = buffer.addr.wrapping_add(offset);
        let ptr2 = if len2 == 0 { 0 } else { buffer.addr };
        // Windows refuses a lock overlapping a region still locked (tests/dsound.c:1944/1951,
        // todo_wine: Wine takes it). A wrapping lock is two regions, unlocked one at a time.
        let new = [(offset, len1), (0, len2)];
        let overlaps = |(a, n): (u32, u32), (b, m): (u32, u32)| {
            n != 0 && m != 0 && a < b.saturating_add(m) && b < a.saturating_add(n)
        };
        // Issue 1270: a duplicate's regions count too (Wine: lockedbytes on the shared buffer).
        let addr = buffer.addr;
        if state
            .buffers
            .iter()
            .filter(|&(&k, b)| k == this || (addr != 0 && b.addr == addr))
            .flat_map(|(_, b)| b.locks.iter())
            .any(|&held| new.iter().any(|&r| overlaps(held, r)))
        {
            // The first 16, then every 1024th: a program retrying in a loop mustn't flood the log.
            static OVERLAPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = OVERLAPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 16 || n % 1024 == 0 {
                log::warn!(
                    "dsound: Lock {this:#x} of {len} B at {offset} overlaps a region still \
                     locked ({:?}): DSERR_INVALIDPARAM ({} so far)",
                    buffer.locks,
                    n.saturating_add(1)
                );
            }
            return DSERR_INVALIDPARAM;
        }
        // The wrap's second region is locked only when the caller can see it: Wine counts
        // lockedbytes through a non-NULL audiobytes2 (buffer.c IDirectSoundBufferImpl_Lock).
        let second = ppvAudioPtr2 != 0 || pdwAudioBytes2 != 0;
        if let Some(b) = state.buffers.get_mut(&this).filter(|b| b.addr != 0) {
            for (i, r) in new.into_iter().enumerate() {
                if i == 0 || (second && r.1 != 0) {
                    b.locks.push(r);
                }
            }
        }
        drop(state);

        ctx.memory.write(ppvAudioPtr1, ptr1);
        ctx.memory.write(pdwAudioBytes1, len1);
        if ppvAudioPtr2 != 0 {
            ctx.memory.write(ppvAudioPtr2, ptr2);
        }
        if pdwAudioBytes2 != 0 {
            ctx.memory.write(pdwAudioBytes2, len2);
        }
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Unlock
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(
        ctx: &mut Context,
        this: u32,
        pvAudioPtr1: u32,
        dwAudioBytes1: u32,
        pvAudioPtr2: u32,
        dwAudioBytes2: u32,
    ) -> u32 {
        if tracing() || crate::bot::on() {
            let mut state = lock();
            if let Some(b) = state.buffers.get_mut(&this) {
                for (p, n) in [(pvAudioPtr1, dwAudioBytes1), (pvAudioPtr2, dwAudioBytes2)] {
                    // The second region is often unused (pointer left as anything, length 0);
                    // the program's pointers are only read when in range.
                    let mem = &ctx.memory.bytes[..];
                    let (p, n) = (p as usize, n as usize);
                    let data = p.checked_add(n).and_then(|e| mem.get(p..e));
                    if let Some(data) = data.filter(|_| p != 0 && n != 0) {
                        b.trace.unlocked_nonzero += data
                            .chunks_exact(2)
                            .filter(|c| c[0] != 0 || c[1] != 0)
                            .count() as u64;
                        b.written.add(data);
                    }
                }
                b.trace.unlocked_bytes = b
                    .trace
                    .unlocked_bytes
                    .saturating_add(dwAudioBytes1 as u64)
                    .saturating_add(dwAudioBytes2 as u64);
            }
        }
        // Lock exposed the buffer's real memory, so the app's writes are already visible to the
        // mixer once `lock()` acquires/releases `STATE`.
        let mut state = lock();
        let mut hr = DS_OK;
        // Windows (tests/dsound.c:1945-1983, partly todo_wine) takes each non-null pointer in
        // turn as the start of a locked region, sizes ignored, and stops at the first that isn't
        // one with DSERR_INVALIDPARAM (one before it stays unlocked). The primary buffer keeps no
        // regions (Lock), so its Unlock is taken as before.
        let addr = state.buffers.get(&this).map_or(0, |b| b.addr);
        if addr != 0 {
            for p in [pvAudioPtr1, pvAudioPtr2] {
                if p == 0 {
                    continue;
                }
                if !take_region(&mut state, this, addr, p.wrapping_sub(addr)) {
                    hr = DSERR_INVALIDPARAM;
                    break;
                }
            }
        }
        if let Some(buffer) = state.buffers.get_mut(&this) {
            // What follows is the mixer's estimate of what was written, whatever the regions
            // say (see `Buffer::fresh_frames`).
            let bytes = dwAudioBytes1.saturating_add(dwAudioBytes2).min(buffer.size);
            buffer.hist.unlocked = buffer.hist.unlocked.saturating_add(u64::from(bytes));
            if bytes != 0 {
                let frames = buffer.frame_count();
                buffer.ahead =
                    (buffer.ahead + (bytes / buffer.format.frame_bytes()) as f64).min(frames);
                if buffer.playing {
                    buffer.refills = buffer.refills.saturating_add(1);
                    buffer.since_play = buffer.since_play.saturating_add(1);
                }
            }
        }
        hr
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Play
    #[win32_derive::dllexport(nolock)]
    pub fn Play(
        ctx: &mut Context,
        this: u32,
        _dwReserved1: u32,
        _dwPriority: u32,
        dwFlags: u32,
    ) -> u32 {
        const DSBPLAY_LOOPING: u32 = 0x0001;
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Play resumes from wherever the cursor was left, which is the start
        // for a fresh buffer and where Stop left off otherwise. A buffer
        // stopped exactly at its end has nothing left to resume, so start it
        // over instead of playing nothing.
        buffer.trace.plays += 1;
        buffer.trace.polls = 0;
        buffer.trace.play_ms = host::host().time();
        buffer.plays_total = buffer.plays_total.saturating_add(1);
        buffer.placed = true;
        if tracing() && buffer.size > 32 {
            let (size, rate, flags, was) = (
                buffer.size,
                buffer.format.rate,
                buffer.caps_flags.bits(),
                buffer.playing,
            );
            let host = state.stream.as_ref().map(|s| s.is_playing());
            trace_line(format!(
                "dsound trace {this:#x}: Play{}, {size} B {rate} Hz flags {flags:#x}{}, host audio {}",
                if dwFlags & DSBPLAY_LOOPING != 0 {
                    " looping"
                } else {
                    ""
                },
                if was { " (already playing)" } else { "" },
                match host {
                    None => "not started",
                    Some(true) => "playing",
                    Some(false) => "paused",
                }
            ));
        }
        let buffer = state.buffers.get_mut(&this).unwrap();
        // A one-shot still being heard to its end stops first, its held position events
        // signalled: this Play starts it over, as one after its end. Its DSBPN_OFFSETSTOP ones
        // are dropped (issue 1779): signalled after `playing` is set below, a notify thread
        // would read "stopped" for the restarted buffer and Stop or reuse it. (Wine's Play
        // leaves a STATE_STOPPING buffer to stop, buffer.c IDirectSoundBufferImpl_Play; here
        // the ending is a stopped one-shot still being heard, so it restarts.)
        let mut ended = buffer.end_now();
        // The held events are the passed offsets', then the DSBPN_OFFSETSTOP ones (Ending):
        // one trailing occurrence per OFFSETSTOP notify goes, so a position event sharing the
        // stop's handle is kept (issue 1779 review).
        let mut shared_handle = false;
        for &(o, n) in buffer.notifies.iter().rev() {
            if o != DSBPN_OFFSETSTOP {
                continue;
            }
            if let Some(i) = ended.iter().rposition(|&e| e == n) {
                ended = ended
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| j != i)
                    .map(|(_, &e)| e)
                    .collect();
            }
            shared_handle |= ended.contains(&n);
        }
        if shared_handle {
            // The kept position event is also the stop's handle: a notify thread waiting on
            // it may read the restarted buffer's status as it wakes, as on any position event.
            crate::faked::faked!(
                "dsound",
                "IDirectSoundBuffer::Play during a one-shot's ending: a passed position event \
                 shares the DSBPN_OFFSETSTOP event handle; it is signalled (the stop is not)"
            );
        }
        if !buffer.playing {
            buffer.mixed = 0.0;
            buffer.played = 0.0;
            if !buffer.stays_streaming() {
                buffer.refills = 0;
            }
            buffer.since_play = 0;
            buffer.kept_logged = false;
        }
        buffer.playing = true;
        buffer.looping = dwFlags & DSBPLAY_LOOPING != 0;
        if buffer.cursor >= buffer.frame_count() {
            buffer.cursor = 0.0;
        }
        if histlog() {
            let queued = host_queued_frames(&mut state);
            if let Some(b) = state.buffers.get(&this) {
                log::info!(
                    "dsound hist {this:#x} t{}: Play flags {dwFlags:#x}: {}",
                    host::host().time(),
                    b.hist_state(queued)
                );
            }
        }
        drop(state);
        signal_events(ended);
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Play: IMediaObject::Discontinuity(0)
        // on each effect, every Play (dsound8.c test_effects counts one per Play).
        crate::dsound8::fx_discontinuity(ctx, this);
        DS_OK
    }

    #[win32_derive::dllexport(nolock)]
    pub fn Stop(_ctx: &mut Context, this: u32) -> u32 {
        let mut state = lock();
        // The host's queue, without opening an output for a buffer that never played.
        let queued = state.stream.as_ref().map_or(0, |s| {
            s.queued_bytes().checked_div(HOST_FRAME_BYTES).unwrap_or(0)
        });
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Stop leaves the play cursor where it is (`Buffer::stop`); a later Play resumes from
        // there. A one-shot being heard to its end stops now, signalling the events its end
        // held (DSBPN_OFFSETSTOP among them), once.
        let ended = buffer.end_now();
        let was_playing = buffer.playing;
        buffer.stop(queued);
        buffer.trace.stops += 1;
        // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_Stop
        // Wine: buffer.c IDirectSoundBufferImpl_Stop -> DSOUND_CheckEvent(This, 0, 0): a buffer
        // that was playing signals its DSBPN_OFFSETSTOP events.
        let mut stops: Vec<u32> = if was_playing {
            buffer
                .notifies
                .iter()
                .filter(|&&(o, _)| o == DSBPN_OFFSETSTOP)
                .map(|&(_, e)| e)
                .collect()
        } else {
            Vec::new()
        };
        stops.extend(ended);
        if histlog() {
            let queued = host_queued_frames(&mut state);
            if let Some(b) = state.buffers.get(&this) {
                log::info!(
                    "dsound hist {this:#x} t{}: Stop: {}",
                    host::host().time(),
                    b.hist_state(queued)
                );
            }
        }
        drop(state);
        signal_events(stops);
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetCurrentPosition: a position at or
    // past the end is E_INVALIDARG; others are rounded down to a block.
    #[win32_derive::dllexport(nolock)]
    pub fn SetCurrentPosition(_ctx: &mut Context, this: u32, dwNewPosition: u32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if !buffer.primary && dwNewPosition >= buffer.size {
            return DSERR_INVALIDPARAM; // E_INVALIDARG, the same value
        }
        buffer.trace.set_pos += 1;
        let frames = buffer.frame_count();
        let cursor = (dwNewPosition / buffer.format.frame_bytes()) as f64;
        // Clamped: a position past the end would sample outside the buffer.
        buffer.cursor = if frames > 0.0 { cursor % frames } else { 0.0 };
        // The play cursor is then where it was set, not behind it by what the host queued
        // before: nothing reported earlier holds it back (`played`).
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetCurrentPosition (sec_mixpos and
        // sec_playpos both newpos)
        buffer.played = buffer.mixed;
        if histlog() {
            let queued = host_queued_frames(&mut state);
            if let Some(b) = state.buffers.get(&this) {
                log::info!(
                    "dsound hist {this:#x} t{}: SetCurrentPosition {dwNewPosition}: {}",
                    host::host().time(),
                    b.hist_state(queued)
                );
            }
        }
        DS_OK
    }

    #[win32_derive::dllexport(nolock)]
    pub fn SetFormat(ctx: &mut Context, this: u32, pcfxFormat: u32) -> u32 {
        // Wine: dlls/dsound/primary.c PrimaryBufferImpl_SetFormat -> primarybuffer_SetFormat: a
        // NULL format is DSERR_INVALIDPARAM; a bad one faults (guest::bad_pointer,
        // DSERR_INVALIDPARAM).
        let Some(fmt) = crate::Ptr::<WAVEFORMATEX>::new(pcfxFormat).read(&ctx.memory) else {
            if pcfxFormat != 0 {
                crate::guest::bad_pointer("IDirectSoundBuffer::SetFormat", pcfxFormat);
            }
            return DSERR_INVALIDPARAM;
        };
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        // Only the primary buffer's format is settable (a secondary one's changed under its
        // samples made the frame size 0 and the cursor NaN: issue 0937); since we always mix to
        // the host's own format, recording it is all we need to do.
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFormat (secondary:
        // DSERR_INVALIDCALL)
        // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFormat
        if !buffer.primary {
            return DSERR_INVALIDCALL;
        }
        drop(state);
        if let Err(hr) = check_primary_format(ctx, this, pcfxFormat, &fmt) {
            return hr;
        }
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        buffer.format = WaveFormat::from_wave(&fmt);
        // Wine: dlls/dsound/primary.c primarybuffer_SetFormat (primary_pwfx =
        // DSOUND_CopyFormat(passed_fmt)), returned by PrimaryBufferImpl_GetFormat.
        buffer.raw_format = copy_format(&ctx.memory, pcfxFormat, &fmt);
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetVolume: DSBCAPS_CTRLVOLUME or
    // DSERR_CONTROLUNAVAIL; a volume outside DSBVOLUME_MIN..=DSBVOLUME_MAX DSERR_INVALIDPARAM.
    #[win32_derive::dllexport(nolock)]
    pub fn SetVolume(_ctx: &mut Context, this: u32, lVolume: i32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLVOLUME) {
            return DSERR_CONTROLUNAVAIL;
        }
        if !(DSBVOLUME_MIN..=0).contains(&lVolume) {
            return DSERR_INVALIDPARAM;
        }
        buffer.volume = lVolume;
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetPan: a pan outside
    // DSBPAN_LEFT..=DSBPAN_RIGHT is DSERR_INVALIDPARAM, then DSBCAPS_CTRLPAN or
    // DSERR_CONTROLUNAVAIL.
    #[win32_derive::dllexport(nolock)]
    pub fn SetPan(_ctx: &mut Context, this: u32, lPan: i32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if !(DSBVOLUME_MIN..=-DSBVOLUME_MIN).contains(&lPan) {
            return DSERR_INVALIDPARAM;
        }
        if !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLPAN) {
            return DSERR_CONTROLUNAVAIL;
        }
        buffer.pan = lPan;
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFrequency: the primary buffer and a
    // buffer without DSBCAPS_CTRLFREQUENCY are DSERR_CONTROLUNAVAIL.
    #[win32_derive::dllexport(nolock)]
    pub fn SetFrequency(_ctx: &mut Context, this: u32, dwFrequency: u32) -> u32 {
        let mut state = lock();
        let Some(buffer) = state.buffers.get_mut(&this) else {
            return DSERR_INVALIDPARAM;
        };
        if buffer.primary || !buffer.caps_flags.contains(DSBCAPS_FLAGS::CTRLFREQUENCY) {
            return DSERR_CONTROLUNAVAIL;
        }
        // DSBFREQUENCY_ORIGINAL (0): the rate it was created with; else 100..=200000 Hz, as
        // Wine's (a rate of billions made the mixer read billions of frames: issue 0931).
        // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFrequency
        // provenance: wine-informed dlls/dsound/buffer.c IDirectSoundBufferImpl_SetFrequency
        const DSBFREQUENCY_MIN: u32 = 100;
        const DSBFREQUENCY_MAX: u32 = 200_000;
        let freq = if dwFrequency == 0 {
            buffer.orig_rate
        } else {
            dwFrequency
        };
        if !(DSBFREQUENCY_MIN..=DSBFREQUENCY_MAX).contains(&freq) {
            return DSERR_INVALIDPARAM;
        }
        buffer.format.rate = freq;
        DS_OK
    }

    // Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_Restore (DS_OK).
    #[win32_derive::dllexport(nolock)]
    pub fn Restore(_ctx: &mut Context, _this: u32) -> u32 {
        // Buffers live in our own memory and are never lost.
        DS_OK
    }

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, "dsound", std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }
}

win32flags! {
    pub struct DSBCAPS_FLAGS {
        const PRIMARYBUFFER       = 0x00000001;
        const STATIC              = 0x00000002;
        const LOCHARDWARE         = 0x00000004;
        const LOCSOFTWARE         = 0x00000008;
        const CTRL3D              = 0x00000010;
        const CTRLFREQUENCY       = 0x00000020;
        const CTRLPAN             = 0x00000040;
        const CTRLVOLUME          = 0x00000080;
        const CTRLPOSITIONNOTIFY  = 0x00000100;
        const CTRLFX              = 0x00000200;
        const STICKYFOCUS         = 0x00004000;
        const GLOBALFOCUS         = 0x00008000;
        const GETCURRENTPOSITION2 = 0x00010000;
        const MUTE3DATMAXDISTANCE = 0x00020000;
        const LOCDEFER            = 0x00040000;
    }
}

win32flags! {
    pub struct DSBLOCK {
        const FROMWRITECURSOR = 0x00000001;
        const ENTIREBUFFER    = 0x00000002;
    }
}

#[derive(
    Debug, zerocopy::FromBytes, zerocopy::Immutable, zerocopy::KnownLayout, zerocopy::IntoBytes,
)]
#[repr(C)]
pub struct DSBUFFERDESC {
    pub dwSize: u32,
    pub dwFlags: DSBCAPS_FLAGS,
    pub dwBufferBytes: u32,
    pub dwReserved: u32,
    pub lpwfxFormat: u32,
    // pub guid3DAlgorithm: GUID,
}

/// What IDirectSoundBuffer::GetCaps reports.
#[repr(C)]
#[derive(Debug, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct DSBCAPS {
    pub dwSize: u32,
    pub dwFlags: DSBCAPS_FLAGS,
    pub dwBufferBytes: u32,
    pub dwUnlockTransferRate: u32,
    pub dwPlayCpuOverhead: u32,
}

/// What IDirectSound::GetCaps reports (include/dsound.h, 96 bytes).
#[repr(C)]
#[derive(
    Debug, Default, Clone, Copy, zerocopy::IntoBytes, zerocopy::FromBytes, zerocopy::Immutable,
)]
pub struct DSCAPS {
    pub dwSize: u32,
    pub dwFlags: u32,
    pub dwMinSecondarySampleRate: u32,
    pub dwMaxSecondarySampleRate: u32,
    pub dwPrimaryBuffers: u32,
    pub dwMaxHwMixingAllBuffers: u32,
    pub dwMaxHwMixingStaticBuffers: u32,
    pub dwMaxHwMixingStreamingBuffers: u32,
    pub dwFreeHwMixingAllBuffers: u32,
    pub dwFreeHwMixingStaticBuffers: u32,
    pub dwFreeHwMixingStreamingBuffers: u32,
    pub dwMaxHw3DAllBuffers: u32,
    pub dwMaxHw3DStaticBuffers: u32,
    pub dwMaxHw3DStreamingBuffers: u32,
    pub dwFreeHw3DAllBuffers: u32,
    pub dwFreeHw3DStaticBuffers: u32,
    pub dwFreeHw3DStreamingBuffers: u32,
    pub dwTotalHwMemBytes: u32,
    pub dwFreeHwMemBytes: u32,
    pub dwMaxContigFreeHwMemBytes: u32,
    pub dwUnlockTransferRateHwBuffers: u32,
    pub dwPlayCpuOverheadSwBuffers: u32,
    pub dwReserved1: u32,
    pub dwReserved2: u32,
}
const _: () = assert!(std::mem::size_of::<DSCAPS>() == 96);

/// Packed because Windows' WAVEFORMATEX is 18 bytes: cbSize sits at offset 16
/// with nothing after it, and callers size their buffers by that.
#[repr(C, packed)]
#[derive(
    Debug, zerocopy::FromBytes, zerocopy::IntoBytes, zerocopy::Immutable, zerocopy::KnownLayout,
)]
pub struct WAVEFORMATEX {
    pub wFormatTag: u16,
    pub nChannels: u16,
    pub nSamplesPerSec: u32,
    pub nAvgBytesPerSec: u32,
    pub nBlockAlign: u16,
    pub wBitsPerSample: u16,
    pub cbSize: u16,
}

pub const VTABLES: [(&'static str, &[&str]); 2] = [
    ("IDirectSound", IDirectSound::VTABLE_ENTRIES),
    ("IDirectSoundBuffer", IDirectSoundBuffer::VTABLE_ENTRIES),
];

/// Debug helper: dumps the mixed output to a .wav.
struct WavWrite {
    f: std::fs::File,
}

impl WavWrite {
    fn new(path: &str) -> Self {
        let f = std::fs::File::create(path).unwrap();
        let mut w = Self { f };
        w.write_header().unwrap();
        w
    }

    fn write_header(&mut self) -> std::io::Result<()> {
        use std::io::Write;

        use zerocopy::IntoBytes;

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
        struct Chunk {
            id: [u8; 4],
            chunk_size: u32,
        }

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable, Default)]
        struct Fmt {
            format: u16,
            channels: u16,
            sample_rate: u32,
            byte_per_sec: u32,
            byte_per_block: u16,
            bits_per_sample: u16,
        }

        #[repr(C)]
        #[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
        struct Header {
            file_header: Chunk,
            format: [u8; 4],
            fmt_header: Chunk,
            fmt: Fmt,
            data_header: Chunk,
        }

        let mut header = Header {
            file_header: Chunk {
                id: *b"RIFF",
                chunk_size: 0xffff_ffff,
            },
            format: *b"WAVE",
            fmt_header: Chunk {
                id: *b"fmt ",
                chunk_size: std::mem::size_of::<Fmt>() as u32,
            },
            fmt: Fmt {
                format: 1,
                channels: 2,
                sample_rate: HOST_RATE,
                bits_per_sample: 16,
                ..Default::default()
            },
            data_header: Chunk {
                id: *b"data",
                chunk_size: 0xffff_ffff,
            },
        };

        let fmt = &mut header.fmt;
        fmt.byte_per_block = fmt.channels * fmt.bits_per_sample / 8;
        fmt.byte_per_sec = fmt.sample_rate * fmt.byte_per_block as u32;

        self.f.write_all(header.as_bytes())?;

        Ok(())
    }

    fn write(&mut self, data: &[u8]) {
        use std::io::Write;
        self.f.write_all(data).unwrap();
    }
}

#[cfg(test)]
mod tests {
    /// Wine's dsound tests (dlls/dsound/tests/dsound.c test_dsound, ds3d.c): DirectSoundCreate
    /// takes no GUID, GUID_NULL, the default playback aliases and an enumerated device's GUID;
    /// the capture aliases are DSERR_NODRIVER, an unknown GUID DSERR_INVALIDPARAM.
    /// Wine's dlls/dsound/tests/ds3d.c and dsound.c enumerate the devices: first the primary
    /// driver (no GUID, empty module), then the playback device with its GUID, which
    /// DirectSoundCreate takes; a callback returning FALSE stops it.
    #[test]
    fn enumerate_reports_one_device() {
        use crate::test_util::{CALLBACK_4, ON_CALLBACK, context};
        let mut ctx = context();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        for (keep_going, expect) in [(1, 2), (0, 1)] {
            seen.borrow_mut().clear();
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _, args| {
                    let text = |a: u32| -> String {
                        (0..)
                            .map(|i| ctx.memory.read::<u8>(a + i))
                            .take_while(|&b| b != 0)
                            .map(char::from)
                            .collect()
                    };
                    let guid: Option<[u8; 16]> = (args[0] != 0).then(|| ctx.memory.read(args[0]));
                    s.borrow_mut()
                        .push((guid, text(args[1]), text(args[2]), args[3]));
                    ctx.cpu.regs.eax = keep_going;
                }))
            });
            let esp = ctx.cpu.regs.esp;
            assert_eq!(
                super::DirectSoundEnumerateA(&mut ctx, CALLBACK_4, 77),
                super::DS_OK
            );
            assert_eq!(ctx.cpu.regs.esp, esp);
            let seen = seen.borrow();
            assert_eq!(seen.len(), expect);
            assert_eq!(
                seen[0],
                (None, "Primary Sound Driver".into(), "".into(), 77)
            );
            if expect == 2 {
                assert_eq!(seen[1].0, Some(super::PLAYBACK_DEVICE));
                assert_eq!(seen[1].1, super::DEVICE_NAME);
                assert_eq!(seen[1].2, super::DEVICE_MODULE);
            }
        }
        ON_CALLBACK.with(|c| *c.borrow_mut() = None);
        assert_eq!(
            super::DirectSoundEnumerateA(&mut ctx, 0, 0),
            super::DSERR_INVALIDPARAM
        );
    }

    #[test]
    fn device_guids() {
        let mut ctx = crate::test_util::context();
        let at = 0x4000;
        let check = |ctx: &mut runtime::Context, g: [u8; 16]| {
            ctx.memory.write(at, g);
            super::check_device(ctx, at)
        };
        assert_eq!(super::check_device(&ctx, 0), Ok(()));
        assert_eq!(check(&mut ctx, [0; 16]), Ok(()));
        assert_eq!(check(&mut ctx, super::PLAYBACK_DEVICE), Ok(()));
        let mut default = [
            0x00, 0x00, 0xf0, 0xde, 0x6d, 0x9c, 0xed, 0x47, 0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b,
            0x5c, 0x03,
        ];
        assert_eq!(check(&mut ctx, default), Ok(())); // DSDEVID_DefaultPlayback
        default[0] = 1;
        assert_eq!(check(&mut ctx, default), Err(super::DSERR_NODRIVER)); // DefaultCapture
        default[0] = 2;
        assert_eq!(check(&mut ctx, default), Ok(())); // DefaultVoicePlayback
        let mut other = super::PLAYBACK_DEVICE;
        other[15] = 0x12;
        assert_eq!(check(&mut ctx, other), Err(super::DSERR_INVALIDPARAM));
    }

    use super::*;

    const ADDR: u32 = 0x10000;

    /// A playing 16-bit buffer at `rate` holding `frames` frames of `tone(channel, frame)`.
    fn buffer(mem: &mut Memory, rate: u32, channels: u32, frames: u32, looping: bool) -> Buffer {
        for i in 0..frames {
            for c in 0..channels {
                let at = ADDR + (i * channels + c) * 2;
                mem.write::<i16>(at, tone(c, i as f64 / rate as f64) as i16);
            }
        }
        Buffer {
            refs: 1,
            addr: ADDR,
            size: frames * channels * 2,
            format: WaveFormat {
                channels,
                bits: 16,
                rate,
                float: false,
            },
            orig_rate: rate,
            locks: Vec::new(),
            placed: false,
            ending: None,
            raw_format: Vec::new(),
            primary: false,
            caps_flags: DSBCAPS_FLAGS::empty(),
            playing: true,
            looping,
            cursor: 0.0,
            mixed: 0.0,
            played: 0.0,
            volume: 0,
            pan: 0,
            refills: 0,
            since_play: 0,
            kept_logged: false,
            ahead: 0.0,
            trace: Trace::default(),
            hist: Hist::default(),
            written: Written::default(),
            plays_total: 0,
            created_ms: 0,
            ds3d: None,
            gains3d: None,
            notifies: Vec::new(),
            events: Vec::new(),
        }
    }

    /// 1 kHz on the left, 9 kHz (near the top of 22 kHz sound) on the right, at time `t`.
    fn tone(channel: u32, t: f64) -> f64 {
        8000.0 * (2.0 * std::f64::consts::PI * frequency(channel) * t).sin()
    }

    fn frequency(channel: u32) -> f64 {
        if channel == 0 { 1000.0 } else { 9000.0 }
    }

    /// The tone `channel` of `out` over host frames `range`, fitted to the source's tone (least
    /// squares on a sine and cosine): its gain in dB, its phase in radians (0: in time with the
    /// source), and what the fit leaves (images, clicks, noise) in dB relative to the tone.
    fn fit(out: &[(f32, f32)], range: std::ops::Range<usize>, channel: u32) -> (f64, f64, f64) {
        let w = 2.0 * std::f64::consts::PI * frequency(channel) / HOST_RATE as f64;
        let sample = |n: usize| if channel == 0 { out[n].0 } else { out[n].1 } as f64;
        let (mut ss, mut sc, mut cc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for n in range.clone() {
            let (s, c, y) = ((w * n as f64).sin(), (w * n as f64).cos(), sample(n));
            (ss, sc, cc, ys, yc) = (ss + s * s, sc + s * c, cc + c * c, ys + y * s, yc + y * c);
        }
        let det = ss * cc - sc * sc;
        let (a, b) = ((ys * cc - yc * sc) / det, (yc * ss - ys * sc) / det);
        let (mut left, mut tone) = (0.0, 0.0);
        for n in range {
            let (s, c) = ((w * n as f64).sin(), (w * n as f64).cos());
            left += (sample(n) - a * s - b * c).powi(2);
            tone += (8000.0 * s).powi(2);
        }
        let gain = 20.0 * (a.hypot(b) / 8000.0).log10();
        (gain, b.atan2(a), 10.0 * (left / tone).log10())
    }

    /// In time with the source (a 1/256-frame shift at 9 kHz is 0.01 rad), at its level (the
    /// filter is down 0.04 dB at 9 kHz, the top of its passband), and nothing else above -70 dB.
    fn check(out: &[(f32, f32)], range: std::ops::Range<usize>, what: &str) {
        for channel in [0, 1] {
            let (gain, phase, left) = fit(out, range.clone(), channel);
            let msg = format!(
                "{what}, {} Hz: gain {gain:.3} dB, phase {phase:.4}, rest {left:.1} dB",
                frequency(channel)
            );
            println!("{msg}"); // (cargo test -- --nocapture)
            assert!(
                gain.abs() < 0.1 && phase.abs() < 0.002 && left < -70.0,
                "{msg}"
            );
        }
    }

    /// Mixing a chunk at a time gives what mixing everything at once does, and the output is
    /// the source's tones at the host's rate, in time with them: the filter's span is centered
    /// on each output's position, from a row of the table (22050 Hz: half-frame steps) or
    /// between rows (22000 Hz).
    #[test]
    fn resampled_in_chunks_is_the_tone() {
        for rate in [22050, 22000] {
            let mut mem = Memory::leak_new(1 << 20);
            let frames = 8000;
            let filter = Filter::new(HOST_RATE, HOST_RATE);
            let mut scratch = Default::default();
            let mut whole = buffer(&mut mem, rate, 2, frames, false);
            let n = 15000;
            let mut once = vec![(0f32, 0f32); n];
            whole.mix(&mem, &mut once, &filter, &mut scratch);

            let mut chunked = buffer(&mut mem, rate, 2, frames, false);
            let mut out = vec![(0f32, 0f32); n];
            let mut at = 0;
            for size in [1024, 7, 333, 1].iter().cycle() {
                let end = (at + size).min(n);
                chunked.mix(&mem, &mut out[at..end], &filter, &mut scratch);
                at = end;
                if at == n {
                    break;
                }
            }
            assert_eq!(once, out, "{rate} Hz");

            // Away from the start, where the sound starts from silence.
            check(&out, 64..n, &format!("{rate} Hz"));
        }
    }

    /// An empty chunk mixes nothing, even for a buffer that needs resampling (it used to read
    /// frames until the allocation failed).
    #[test]
    fn empty_chunk() {
        let mut mem = Memory::leak_new(1 << 20);
        let mut buf = buffer(&mut mem, 22050, 2, 4400, true);
        let filter = Filter::new(HOST_RATE, HOST_RATE);
        let mut scratch: [Vec<f32>; 2] = Default::default();
        buf.mix(&mem, &mut [], &filter, &mut scratch);
        assert!(scratch[0].len() < 1 << 16 && buf.playing && buf.cursor == 0.0);
    }

    /// A looping buffer plays on across its end with nothing lost or repeated, and its
    /// cursor wraps.
    #[test]
    fn loops_seamlessly() {
        let mut mem = Memory::leak_new(1 << 20);
        // 100 cycles of 1 kHz, 900 of 9 kHz: the tones run on across the loop.
        let frames = 2205;
        let mut buf = buffer(&mut mem, 22050, 2, frames, true);
        let filter = Filter::new(HOST_RATE, HOST_RATE);
        let mut scratch = Default::default();
        let n = 3 * 2 * frames as usize + 100;
        let mut out = vec![(0f32, 0f32); n];
        for chunk in out.chunks_mut(CHUNK_FRAMES) {
            buf.mix(&mem, chunk, &filter, &mut scratch);
        }
        assert!(buf.playing && buf.cursor < frames as f64);
        check(&out, 64..n, "looping");
    }

    /// A 3D sound is quieter with distance (by the distance squared past the minimum distance,
    /// so -6 dB a doubling), silent past the maximum distance if it mutes there, and panned by
    /// its direction from the listener (constant power: each side at -3 dB straight ahead).
    #[test]
    fn positioned_3d() {
        let l = Listener3d::default();
        let at = |position: [f32; 3]| Params3d {
            position,
            min_distance: 2.0,
            max_distance: 100.0,
            ..Default::default()
        };
        let close = |(a, b): (f32, f32), (c, d): (f32, f32)| {
            assert!(
                (a - c).abs() < 1e-3 && (b - d).abs() < 1e-3,
                "{a} {b} vs {c} {d}"
            )
        };
        let h = std::f32::consts::FRAC_1_SQRT_2;
        // Ahead, within the minimum distance: full volume, centered.
        close(gains_3d(&at([0.0, 0.0, 1.0]), &l, false).unwrap(), (h, h));
        // Ahead at 10x the minimum distance: -20 dB.
        close(
            gains_3d(&at([0.0, 0.0, 20.0]), &l, false).unwrap(),
            (0.1 * h, 0.1 * h),
        );
        // To the right (x), and to the left; behind is centered again.
        close(
            gains_3d(&at([4.0, 0.0, 0.0]), &l, false).unwrap(),
            (0.0, 0.5),
        );
        close(
            gains_3d(&at([-4.0, 0.0, 0.0]), &l, false).unwrap(),
            (0.5, 0.0),
        );
        close(gains_3d(&at([0.0, 0.0, -2.0]), &l, false).unwrap(), (h, h));
        // Past the maximum distance: muted, or held at the maximum's level.
        close(
            gains_3d(&at([0.0, 0.0, 200.0]), &l, true).unwrap(),
            (0.0, 0.0),
        );
        close(
            gains_3d(&at([0.0, 0.0, 200.0]), &l, false).unwrap(),
            (0.02 * h, 0.02 * h),
        );
        // The listener's rolloff factor scales the distance past the minimum.
        let half = Listener3d {
            rolloff_factor: 0.5,
            ..l
        };
        close(
            gains_3d(&at([0.0, 0.0, 6.0]), &half, false).unwrap(),
            (0.5 * h, 0.5 * h),
        );
        // Head-relative: the position is from the listener, wherever the listener is.
        let away = Listener3d {
            position: [100.0, 0.0, 0.0],
            ..l
        };
        let rel = Params3d {
            mode: DS3DMODE_HEADRELATIVE,
            ..at([0.0, 0.0, 1.0])
        };
        close(gains_3d(&rel, &away, false).unwrap(), (h, h));
        // Disabled: the buffer's own volume and pan.
        let off = Params3d {
            mode: DS3DMODE_DISABLE,
            ..at([50.0, 0.0, 0.0])
        };
        assert_eq!(gains_3d(&off, &l, true), None);
    }

    /// A short streaming buffer refilled by halves (Blood Money's 200 ms music and speech
    /// buffers): with 100 ms queued in the host, the play cursor still reports most of a half
    /// before the mixer comes back to the half the program refills once the cursor leaves it.
    /// The events a mix passes, by Wine's DSOUND_CheckEvent: offsets in [pos, pos + len),
    /// wrapping round the buffer; DSBPN_OFFSETSTOP ones never (Stop signals those).
    // provenance: wine-informed dlls/dsound/mixer.c DSOUND_CheckEvent; dlls/dsound/tests/dsound.c test_notify
    // Wine: dlls/dsound/mixer.c DSOUND_CheckEvent; dlls/dsound/tests/dsound.c test_notify
    // (offsets 0 and half the buffer, both signalled as it plays round)
    #[test]
    fn notify_crossed_as_wine() {
        let n = [(DSBPN_OFFSETSTOP, 9), (0, 1), (500, 2), (999, 3)];
        assert_eq!(notify_crossed(&n, 0, 100, 1000), vec![1]);
        assert_eq!(
            notify_crossed(&n, 100, 400, 1000),
            Vec::<u32>::new(),
            "500 is the end, not in"
        );
        assert_eq!(notify_crossed(&n, 100, 401, 1000), vec![2]);
        assert_eq!(notify_crossed(&n, 900, 200, 1000), vec![1, 3], "wraps to 0");
        assert_eq!(notify_crossed(&n, 0, 1000, 1000), vec![1, 2, 3]);
        assert_eq!(notify_crossed(&n, 0, 0, 1000), Vec::<u32>::new());
    }

    #[test]
    fn play_cursor_leaves_time_to_refill() {
        let mut mem = Memory::leak_new(1 << 20);
        let frames = 8820; // 200 ms at 44100 Hz
        let mut buf = buffer(&mut mem, HOST_RATE, 2, frames, true);
        let filter = Filter::new(HOST_RATE, HOST_RATE);
        let mut scratch = Default::default();
        let mut out = vec![(0f32, 0f32); 3 * frames as usize];
        for chunk in out.chunks_mut(CHUNK_FRAMES) {
            buf.mix(&mem, chunk, &filter, &mut scratch);
        }
        let queued = HOST_RATE / 10; // 100 ms
        let (play, write) = buf.positions(queued);
        let lag = (write / 4 + frames - play / 4) % frames;
        assert!(
            lag <= frames / 8 + 1,
            "play {play} write {write}: {lag} frames behind"
        );
        // A one-shot's play cursor is as close behind (Wine: mixer.c cp_fields sets sec_playpos
        // for every buffer).
        let mut once = buffer(&mut mem, HOST_RATE, 2, frames, false);
        let mut out = vec![(0f32, 0f32); frames as usize / 2];
        for chunk in out.chunks_mut(CHUNK_FRAMES) {
            once.mix(&mem, chunk, &filter, &mut scratch);
        }
        let (play, write) = once.positions(queued);
        let most = (HOST_RATE as f64 * PLAY_LAG_MS / 1000.0) as u32 + 1;
        assert!(
            (write - play) / 4 <= most,
            "one-shot: play {play} write {write}"
        );
    }

    /// A one-shot just started (Blood Money's 3D sounds: it polls the play cursor once a game
    /// tick and takes a cursor still at 0 for a finished sound): after the mixer's first chunk,
    /// with 100 ms queued in the host, the play cursor has left 0, as Wine's (mixer.c cp_fields:
    /// sec_playpos is where the last chunk began). At its natural end the buffer stops and both
    /// cursors read 0 (cp_fields: ipos = 0, then sec_playpos = sec_mixpos).
    #[test]
    fn one_shot_cursor_as_wine() {
        let mut mem = Memory::leak_new(1 << 20);
        let frames = 7243; // Blood Money's 14486-byte one-shot, mono 16-bit
        for rate in [HOST_RATE, 31664] {
            let mut once = buffer(&mut mem, rate, 1, frames, false);
            let filter = Filter::new(rate, HOST_RATE);
            let mut scratch = Default::default();
            let mut out = vec![(0f32, 0f32); CHUNK_FRAMES];
            once.mix(&mem, &mut out, &filter, &mut scratch);
            let queued = HOST_RATE / 10; // 100 ms
            let (play, write) = once.positions(queued);
            assert!(
                play > 0,
                "{rate} Hz: play {play} write {write} after one chunk"
            );
            assert!(once.playing);
            let mut out = vec![(0f32, 0f32); 2 * frames as usize];
            // (The mixer mixes only playing buffers.)
            for chunk in out.chunks_mut(CHUNK_FRAMES) {
                if once.playing {
                    once.mix(&mem, chunk, &filter, &mut scratch);
                }
            }
            assert!(!once.playing, "{rate} Hz: still playing past the end");
            assert_eq!(once.positions(queued), (0, 0), "{rate} Hz: past the end");
        }
    }

    /// Galaxy's 1 s looping buffer (Unreal-engine games): it writes each block 40 ms past the
    /// play cursor it read, so with 100 ms queued in the host the play cursor must still report
    /// only a few ms behind the mixer, or every block lands in what the mixer has read.
    #[test]
    fn play_cursor_lag_is_short_in_a_long_buffer() {
        let mut mem = Memory::leak_new(1 << 20);
        let frames = HOST_RATE; // 1 s
        let mut buf = buffer(&mut mem, HOST_RATE, 2, frames, true);
        let filter = Filter::new(HOST_RATE, HOST_RATE);
        let mut scratch = Default::default();
        let mut out = vec![(0f32, 0f32); frames as usize / 2];
        for chunk in out.chunks_mut(CHUNK_FRAMES) {
            buf.mix(&mem, chunk, &filter, &mut scratch);
        }
        let queued = HOST_RATE / 10; // 100 ms
        let (play, write) = buf.positions(queued);
        let lag = (write / 4 + frames - play / 4) % frames;
        let most = (HOST_RATE as f64 * PLAY_LAG_MS / 1000.0) as u32 + 1;
        assert!(
            lag <= most,
            "play {play} write {write}: {lag} frames behind"
        );
        // 22050 Hz (a resampled buffer): still a few ms.
        let mut slow = buffer(&mut mem, 22050, 2, 22050, true);
        let filter = Filter::new(22050, HOST_RATE);
        for chunk in out.chunks_mut(CHUNK_FRAMES) {
            slow.mix(&mem, chunk, &filter, &mut scratch);
        }
        let (play, write) = slow.positions(queued);
        let lag = (write / 4 + 22050 - play / 4) % 22050;
        assert!(lag <= 22050 * 15 / 1000, "22050 Hz: {lag} frames behind");
    }

    /// A streaming buffer (music, a movie's sound): the program refills a looping buffer behind
    /// the play cursor as it goes, with sound that doesn't repeat with the loop. Whatever the
    /// host has queued, nothing it writes may be what the filter still reads.
    #[test]
    fn streams() {
        for queued in [0, 1, 2048] {
            let mut mem = Memory::leak_new(1 << 20);
            let frames = 4400; // not a whole number of either tone's cycles
            let mut buf = buffer(&mut mem, 22050, 2, frames, true);
            let filter = Filter::new(HOST_RATE, HOST_RATE);
            let mut scratch = Default::default();
            let mut written = frames as u64; // frames of the stream written so far
            let n = 4 * 2 * frames as usize;
            let mut out = vec![(0f32, 0f32); n];
            for chunk in out.chunks_mut(CHUNK_FRAMES) {
                buf.mix(&mem, chunk, &filter, &mut scratch);
                // Up to the play cursor, a loop on: the stream's frame `played + frames`.
                let (play, _) = buf.positions(queued);
                let lap = buf.mixed as u64 - buf.cursor as u64; // stream frames before this loop
                let mut played = lap + (play / 4) as u64;
                if played > buf.mixed as u64 {
                    played -= frames as u64; // the play cursor is still in the previous loop
                }
                while written < played + frames as u64 {
                    for c in 0..2 {
                        let at = ADDR + ((written % frames as u64) as u32 * 2 + c) * 2;
                        mem.write::<i16>(at, tone(c, written as f64 / 22050.0) as i16);
                    }
                    written += 1;
                }
            }
            check(&out, 64..n, &format!("streaming, {queued} frames queued"));
        }
    }
}

#[cfg(test)]
#[path = "dsound_edge_tests.rs"]
mod edge_tests;

#[cfg(test)]
#[path = "dsound_device_tests.rs"]
mod dsound_device_tests;

#[cfg(test)]
#[path = "dsound_ds8_3d_tests.rs"]
mod dsound_ds8_3d_tests;

#[cfg(test)]
#[path = "dsound_mta_tests.rs"]
mod dsound_mta_tests;

#[cfg(test)]
#[path = "dsound_release_tests.rs"]
mod dsound_release_tests;

#[cfg(test)]
#[path = "dsound_idle_tests.rs"]
mod dsound_idle_tests;

#[cfg(test)]
#[path = "dsound_restart_tests.rs"]
mod dsound_restart_tests;

#[cfg(test)]
#[path = "dsound_bits_tests.rs"]
mod dsound_bits_tests;

#[cfg(test)]
#[path = "dsound_master_tests.rs"]
mod dsound_master_tests;

#[cfg(test)]
#[path = "dsound_writeprimary_tests.rs"]
mod dsound_writeprimary_tests;

#[cfg(test)]
#[path = "dsound_primary_format_tests.rs"]
mod dsound_primary_format_tests;

#[cfg(test)]
#[path = "dsound_fix_tests.rs"]
mod dsound_fix_tests;

#[cfg(test)]
#[path = "dsound_lock_regions_tests.rs"]
mod dsound_lock_regions_tests;

#[cfg(test)]
#[path = "dsound_getformat_tests.rs"]
mod dsound_getformat_tests;

#[cfg(test)]
#[path = "dsound_setfx_tests.rs"]
mod dsound_setfx_tests;

#[cfg(test)]
#[path = "dsound_waitpump_tests.rs"]
mod dsound_waitpump_tests;

#[cfg(test)]
#[path = "dsound_ending_tests.rs"]
mod dsound_ending_tests;

#[cfg(test)]
#[path = "dsound_playmono_tests.rs"]
mod dsound_playmono_tests;

#[cfg(test)]
#[path = "dsound_hist_tests.rs"]
mod dsound_hist_tests;

#[cfg(test)]
#[path = "dsound_stop_tests.rs"]
mod dsound_stop_tests;

#[cfg(test)]
#[path = "dsound_smush_tests.rs"]
mod dsound_smush_tests;

/// Whether `buffer` is the primary buffer.
pub(crate) fn is_primary(buffer: u32) -> bool {
    lock().buffers.get(&buffer).is_some_and(|b| b.primary)
}

/// Whether `buffer` is a live (not yet destroyed) buffer.
pub(crate) fn is_buffer(buffer: u32) -> bool {
    lock().buffers.contains_key(&buffer)
}

/// Whether `buffer` is a live buffer created with `flags`.
pub(crate) fn has_caps(buffer: u32, flags: DSBCAPS_FLAGS) -> bool {
    lock()
        .buffers
        .get(&buffer)
        .is_some_and(|b| b.caps_flags.contains(flags))
}

/// A copy of the program's format at `addr` (`fmt` is its header), as Wine keeps it: PCM as a
/// PCMWAVEFORMAT with cbSize 0, anything else with its cbSize bytes after the header; the block
/// size of PCM (plain or WAVE_FORMAT_EXTENSIBLE's KSDATAFORMAT_SUBTYPE_PCM) worked out from the
/// channels and bits. Unreadable extra bytes: the header alone, cbSize 0.
// Wine: dlls/dsound/primary.c DSOUND_CopyFormat
fn copy_format(mem: &Memory, addr: u32, fmt: &WAVEFORMATEX) -> Vec<u8> {
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
    /// KSDATAFORMAT_SUBTYPE_PCM {00000001-0000-0010-8000-00aa00389b71}, at offset 24.
    const SUBTYPE_PCM: [u8; 16] = [
        1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
    ];
    let header = std::mem::size_of::<WAVEFORMATEX>();
    let tag = fmt.wFormatTag;
    let extra = if tag == WAVE_FORMAT_PCM {
        0
    } else {
        usize::from(fmt.cbSize)
    };
    let mut v = crate::guest::bytes(mem, addr, header.saturating_add(extra))
        .map(<[u8]>::to_vec)
        .unwrap_or_else(|| {
            let mut v = zerocopy::IntoBytes::as_bytes(fmt).to_vec();
            v.truncate(header);
            v
        });
    if v.len() == header {
        // No extra bytes kept: cbSize 0 (offset 16).
        if let Some(cb) = v.get_mut(16..18) {
            cb.fill(0);
        }
    }
    let pcm = tag == WAVE_FORMAT_PCM
        || (tag == WAVE_FORMAT_EXTENSIBLE && v.get(24..40) == Some(&SUBTYPE_PCM[..]));
    if pcm {
        let align = u32::from(fmt.nChannels).saturating_mul(u32::from(fmt.wBitsPerSample)) >> 3;
        if let Some([lo, hi]) = v
            .get_mut(12..14)
            .and_then(|a| <&mut [u8; 2]>::try_from(a).ok())
        {
            [*lo, *hi] = (align as u16).to_le_bytes();
        }
    }
    v
}

/// The buffer's format as GetFormat reports it: the copy CreateSoundBuffer/SetFormat kept, or
/// one made from the format it plays at (sizeof(WAVEFORMATEX) + cbSize bytes).
// Wine: dlls/dsound/buffer.c IDirectSoundBufferImpl_GetFormat (the buffer's pwfx)
fn format_bytes(buffer: &Buffer) -> Vec<u8> {
    if !buffer.raw_format.is_empty() {
        return buffer.raw_format.clone();
    }
    let format = buffer.format;
    let block_align = format.frame_bytes() as u16;
    let wfx = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM,
        nChannels: format.channels as u16,
        nSamplesPerSec: format.rate,
        nAvgBytesPerSec: format.rate.saturating_mul(u32::from(block_align)),
        nBlockAlign: block_align,
        wBitsPerSample: format.bits as u16,
        cbSize: 0,
    };
    zerocopy::IntoBytes::as_bytes(&wfx).to_vec()
}

/// `buffer`'s format bytes (format_bytes); an unknown buffer: None. SetFX hands them to each
/// effect as its media type.
pub(crate) fn buffer_format(buffer: u32) -> Option<Vec<u8>> {
    lock().buffers.get(&buffer).map(format_bytes)
}

/// Guest address and byte length of a secondary buffer's PCM data (None for primary/unknown).
pub(crate) fn buffer_pcm(buffer: u32) -> Option<(u32, u32)> {
    lock()
        .buffers
        .get(&buffer)
        .filter(|b| !b.primary && b.addr != 0 && b.size != 0)
        .map(|b| (b.addr, b.size))
}

/// Whether the buffer is playing (an unknown one: no).
pub(crate) fn is_playing(buffer: u32) -> bool {
    lock().buffers.get(&buffer).is_some_and(|b| b.playing)
}

/// Unlock's region starting at `at`, among the buffers over `addr` (issue 1270: a duplicate's
/// too, `this`'s own first): removed, true; none, false. Windows ignores the size.
fn take_region(state: &mut State, this: u32, addr: u32, at: u32) -> bool {
    let mut keys: Vec<u32> = state
        .buffers
        .iter()
        .filter(|(_, b)| b.addr == addr)
        .map(|(&k, _)| k)
        .collect();
    keys.sort_by_key(|&k| k != this);
    for k in keys {
        let Some(b) = state.buffers.get_mut(&k) else {
            continue;
        };
        if let Some(i) = b.locks.iter().position(|&(s, _)| s == at) {
            b.locks.remove(i);
            return true;
        }
    }
    false
}

/// IDirectSoundBuffer8::AcquireResources places a DSBCAPS_LOCDEFER buffer (issue 1365).
pub(crate) fn place(buffer: u32) {
    if let Some(b) = lock().buffers.get_mut(&buffer) {
        b.placed = true;
    }
}

/// Whether part of the buffer is locked (Lock without its Unlock; an unknown one: no).
/// Issue 1270: a duplicate shares its original's samples, so a region locked on any buffer over
/// the same memory counts, an empty one never (Wine: buffer.c lockedbytes lives on the shared
/// buffer).
pub(crate) fn is_locked(buffer: u32) -> bool {
    let state = lock();
    let Some(this) = state.buffers.get(&buffer) else {
        return false;
    };
    let held = |b: &Buffer| b.locks.iter().any(|&(_, n)| n != 0);
    held(this)
        || (this.addr != 0
            && state
                .buffers
                .values()
                .any(|b| b.addr == this.addr && held(b)))
}

/// A plain live test buffer (64 bytes, mono 16-bit, no caps) at `addr`, for other modules'
/// tests.
#[cfg(test)]
pub(crate) fn insert_test_buffer(addr: u32) {
    insert_test_buffer_with(addr, DSBCAPS_FLAGS::empty(), false);
}

#[cfg(test)]
pub(crate) fn insert_test_buffer_with_pcm(addr: u32, pcm: u32, size: u32) {
    insert_test_buffer_with(addr, DSBCAPS_FLAGS::empty(), false);
    if let Some(b) = lock().buffers.get_mut(&addr) {
        b.addr = pcm;
        b.size = size;
    }
}

/// Make the test buffer at `addr` the primary one.
#[cfg(test)]
pub(crate) fn set_test_primary(addr: u32) {
    if let Some(b) = lock().buffers.get_mut(&addr) {
        b.primary = true;
    }
}

/// A plain live test buffer at `addr` with `caps` and playing or not.
#[cfg(test)]
pub(crate) fn insert_test_buffer_with(addr: u32, caps: DSBCAPS_FLAGS, playing: bool) {
    init();
    let mut b = edge_tests::buffer(64, 1, 16);
    b.caps_flags = caps;
    b.playing = playing;
    lock().buffers.insert(addr, b);
}
