// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// waveOutGetDevCaps's field values (out_caps) restate Wine's (found by the provenance review, issue 628
// follow-up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/winmm/waveform.c:
//   Copyright 1993      Martin Ayotte
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::collections::VecDeque;

use runtime::Context;

use crate::{dllexport::win32flags, kernel32, winmm::state};

#[path = "wave_held.rs"]
mod wave_held;
#[path = "wave_trace.rs"]
mod wave_trace;

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_BADDEVICEID: u32 = 2;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALPARAM: u32 = 11;
const WAVERR_BADFORMAT: u32 = 32;
const WAVE_MAPPER: u32 = 0xffff_ffff;
const WAVE_FORMAT_QUERY: u32 = 0x1;
const WAVE_FORMAT_DIRECT: u32 = 0x8;
const CALLBACK_TYPEMASK: u32 = 0x0007_0000;

pub struct State {
    sender: std::sync::mpsc::Sender<u32>,
    /// How the program hears of the device (WOM_CLOSE on waveOutClose).
    notify: Notify,
    /// The device waveOutOpen was given: 0, or WAVE_MAPPER (waveOutGetID's answer).
    device: u32,
    /// waveOutSetVolume's volume: left in the low word, right in the high (0xffff: full).
    volume: std::sync::Arc<std::sync::atomic::AtomicU32>,
    /// waveOutReset: resets asked for, and done by the mixer thread.
    reset: Reset,
    /// waveOutClose: set before WOM_CLOSE, so the mixer thread reports no block after it.
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// waveOutPause/waveOutRestart: while set, the mixer thread plays no more blocks.
    paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// waveOutGetPosition's position and format.
    position: std::sync::Arc<Position>,
}

/// The play position (Wine's played_frames), as the program's bytes played, kept by the mixer
/// thread; with the format, for waveOutGetPosition's conversions.
#[derive(Default)]
struct Position {
    played: std::sync::atomic::AtomicU32,
    sample_rate: u32,
    bytes_per_sec: u32,
    block_align: u32,
}

/// waveOutReset's handshake with the mixer thread: resets asked for, resets done, and the
/// blocks a reset took off the queue (in order), for waveOutReset to report on its own thread.
type Reset = std::sync::Arc<(
    std::sync::atomic::AtomicU32,
    std::sync::atomic::AtomicU32,
    std::sync::Mutex<Vec<u32>>,
)>;

/// The one handle waveOutOpen gives.
const HWO: u32 = 1;

/// Whether `hwo` is the open device's handle (Wine: WINMM_GetDeviceFromHWAVE and
/// WINMM_ValidateAndLock: else MMSYSERR_INVALHANDLE).
// provenance: wine-informed dlls/winmm/waveform.c WINMM_GetDeviceFromHWAVE, WINMM_ValidateAndLock
fn open_device(hwo: u32) -> bool {
    hwo == HWO && state().wave.is_some()
}

// Wine: dlls/winmm/waveform.c waveOutGetNumDevs
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetNumDevs(_ctx: &mut Context) -> u32 {
    1
}

// provenance: wine-data dlls/winmm/waveform.c waveOutGetDevCapsW mapper_caps, WINMM_InitMMDevice out_caps (the field values) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// A WAVEOUTCAPS (A: a 32-byte name; W: 32 UTF-16 units): wMid/wPid 0xff, driver 1.1, the
/// formats, channels and support flags, as Wine fills them.
fn out_caps(name: &str, formats: u32, wide: bool) -> Vec<u8> {
    const WAVECAPS_VOLUME: u32 = 0x4;
    const WAVECAPS_LRVOLUME: u32 = 0x8;
    const WAVECAPS_SAMPLEACCURATE: u32 = 0x20;
    let mut v = Vec::new();
    v.extend_from_slice(&0xffu16.to_le_bytes());
    v.extend_from_slice(&0xffu16.to_le_bytes());
    v.extend_from_slice(&0x0001_0001u32.to_le_bytes());
    if wide {
        v.extend(
            name.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .chain(std::iter::repeat(0))
                .take(64),
        );
    } else {
        v.extend(name.bytes().chain(std::iter::repeat(0)).take(32));
    }
    v.extend_from_slice(&formats.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes()); // wChannels
    v.extend_from_slice(&0u16.to_le_bytes());
    v.extend_from_slice(
        &(WAVECAPS_VOLUME | WAVECAPS_LRVOLUME | WAVECAPS_SAMPLEACCURATE).to_le_bytes(),
    );
    v
}

/// waveOutGetDevCaps: the mapper's caps (WAVE_MAPPER, or its 16-bit form), device 0's, or (as
/// Windows allows) an open handle's device's; MMSYSERR_BADDEVICEID otherwise, a NULL pointer
/// MMSYSERR_INVALPARAM. Copied up to the caller's size.
// Wine: dlls/winmm/waveform.c waveOutGetDevCapsW (mapper_caps; WINMM_InitMMDevice's out_caps:
// every WAVE_FORMAT_* of 11/22/44/48/96 kHz, two channels; uDeviceID past the devices taken as
// an HWAVEOUT: its device's caps, else MMSYSERR_BADDEVICEID). The mapper is named as Windows
// names it ("Microsoft Sound Mapper"; Wine's is "Wine Sound Mapper"); the device's friendly name
// (Wine: the mmdevice's) is ours.
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetDevCapsW, WINMM_InitMMDevice
fn wave_out_caps(ctx: &mut Context, id: u32, caps: u32, size: u32, wide: bool) -> u32 {
    const ALL_FORMATS: u32 = 0x000f_ffff;
    if caps == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let bytes = if id == WAVE_MAPPER || id == 0xffff {
        out_caps("Microsoft Sound Mapper", u32::MAX, wide)
    } else if id == 0 || open_device(id) {
        out_caps("Theseus audio output", ALL_FORMATS, wide)
    } else {
        return MMSYSERR_BADDEVICEID;
    };
    let n = (size as usize).min(bytes.len());
    // (An unwritable buffer: Windows faults, Wine's memcpy too; nothing is written here.)
    crate::guest::write_bytes(&mut ctx.memory, caps, bytes.get(..n).unwrap_or_default());
    MMSYSERR_NOERROR
}

// Wine: dlls/winmm/waveform.c waveOutGetDevCapsA (as waveOutGetDevCapsW, the name narrowed)
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetDevCapsA
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetDevCapsA(ctx: &mut Context, uDeviceID: u32, pwoc: u32, cbwoc: u32) -> u32 {
    wave_out_caps(ctx, uDeviceID, pwoc, cbwoc, false)
}

// Wine: dlls/winmm/waveform.c waveOutGetDevCapsW
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetDevCapsW
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetDevCapsW(ctx: &mut Context, uDeviceID: u32, pwoc: u32, cbwoc: u32) -> u32 {
    wave_out_caps(ctx, uDeviceID, pwoc, cbwoc, true)
}

#[repr(C)]
#[derive(Debug, zerocopy::FromBytes)]
pub struct WAVEFORMATEX {
    pub wFormatTag: u16,
    pub nChannels: u16,
    pub nSamplesPerSec: u32,
    pub nAvgBytesPerSec: u32,
    pub nBlockAlign: u16,
    pub wBitsPerSample: u16,
    pub cbSize: u16,
}

enum MM_WOM {
    OPEN = 0x3BB,
    CLOSE = 0x3BC,
    DONE = 0x3BD,
}

/// How the program hears of its buffers (waveOutOpen's CALLBACK_* type).
// Wine: dlls/winmm/waveform.c WINMM_NotifyClient (DriverCallback's kinds)
#[derive(Clone, Copy, Debug)]
enum Notify {
    None,
    Function { f: u32, instance: u32 },
    Window(u32),
    Thread(u32),
    Event(u32),
}

impl Notify {
    fn from_open(fdwOpen: u32, dwCallback: u32, dwInstance: u32) -> Self {
        match fdwOpen & CALLBACK_TYPEMASK {
            0x0001_0000 if dwCallback != 0 => Notify::Window(dwCallback),
            0x0002_0000 if dwCallback != 0 => Notify::Thread(dwCallback), // CALLBACK_THREAD
            0x0003_0000 if dwCallback != 0 => Notify::Function {
                f: dwCallback,
                instance: dwInstance,
            },
            0x0005_0000 if dwCallback != 0 => Notify::Event(dwCallback),
            _ => Notify::None,
        }
    }

    /// Tell the program `msg` (MM_WOM_*) about `hdr`: a WOM_* call to the function, an MM_WOM_*
    /// message to the window or thread, or the event set.
    fn send(self, ctx: &mut Context, hwo: u32, msg: u32, hdr: u32) {
        match self {
            Notify::None => {}
            Notify::Function { f, instance } => {
                let f = ctx.indirect32(f);
                ctx.call_guest(f, &[hwo, msg, instance, hdr, 0]);
            }
            Notify::Window(hwnd) => {
                crate::user32::PostMessageA(
                    ctx,
                    crate::user32::HWND::from_raw(hwnd),
                    msg,
                    hwo,
                    hdr,
                );
            }
            Notify::Thread(tid) => {
                crate::user32::PostThreadMessageA(ctx, tid, msg, hwo, hdr);
            }
            Notify::Event(h) => {
                crate::kernel32::SetEvent(ctx, crate::HANDLE::from_raw(h));
            }
        }
    }
}

/// Thread procedure to pass data from wave APIs to SDL.
/// We use a win32 thread here because the callbacks to the executable
/// that indicate more data is needed come from a thread.
///
/// Strategy: waveOutWrite pushes the pointer to the buffer to the queue,
/// and we pull it out here and pass it to SDL.
/// The poll step of `recv_within`, in ms.
const RECV_POLL_MS: u32 = 2;

/// The next block written, waiting at most about `ms`: `Receiver::recv_timeout` without its
/// clock. std's timed receive takes its deadline from `Instant::now`, which wasm32 doesn't have
/// (it panics: "time not implemented on this platform", issue 1594); this polls the channel in
/// short sleeps (std's sleep is an atomics wait there) and counts them instead of reading a clock.
fn recv_within(
    receiver: &std::sync::mpsc::Receiver<u32>,
    ms: u32,
) -> Result<u32, std::sync::mpsc::RecvTimeoutError> {
    let mut left = ms;
    loop {
        match receiver.try_recv() {
            Ok(addr) => return Ok(addr),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return Err(std::sync::mpsc::RecvTimeoutError::Disconnected);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        if left == 0 {
            return Err(std::sync::mpsc::RecvTimeoutError::Timeout);
        }
        let step = left.min(RECV_POLL_MS);
        left = left.saturating_sub(step);
        std::thread::sleep(std::time::Duration::from_millis(u64::from(step)));
    }
}

// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WINMM_Reset
fn thread_proc(
    ctx: &mut Context,
    stream: host::AudioStream,
    receiver: std::sync::mpsc::Receiver<u32>,
    notify: Notify,
    layout: wave_format::Layout,
    shared: Shared,
    open_no: u32,
) {
    let mut blocks = Blocks::default();
    let mut held = wave_held::Held::default();
    // (THESEUS_WAVEOUT_TRACE) The blocks this thread leaves undone as it ends.
    let left = |why: &str, blocks: &Blocks, receiver: &std::sync::mpsc::Receiver<u32>| {
        if wave_trace::on() {
            let waiting = receiver.try_iter().count();
            wave_trace::event(format_args!(
                "open #{open_no} (stream {:#x}): mixer thread ends ({why}); {} blocks handed to \
                 the stream and {waiting} not yet taken are left without WHDR_DONE",
                stream.id(),
                blocks.queued.iter().filter(|b| b.0 != 0).count()
            ));
        }
    };
    // The WOM_DONE hand-over between one pass's blocks (wave_handover, issue 1648).
    let mut hand_over = wave_handover::HandOver::default();
    // WHDR_BEGINLOOP..WHDR_ENDLOOP blocks played dwLoops times (wave_loop, issue 1784).
    let mut looper = wave_loop::Looper::default();

    loop {
        // waveOutClose: the device is stopped; nothing more is played or reported.
        if shared.closed.load(std::sync::atomic::Ordering::Acquire) {
            left("closed", &blocks, &receiver);
            return;
        }
        // waveOutReset: every block written so far is done, in order, without playing on.
        // Wine: dlls/winmm/waveform.c WINMM_Reset (the client stopped and reset, then each
        // queued header WHDR_DONE and WOM_DONE). The samples already handed to the host's
        // stream (at most ~8 KB) can't be taken back and play out: faked.
        let (asked, did) = (&shared.reset.0, &shared.reset.1);
        let want = asked.load(std::sync::atomic::Ordering::Acquire);
        if did.load(std::sync::atomic::Ordering::Acquire) != want {
            crate::faked::faked!(
                "winmm",
                "waveOutReset: the samples already queued to the host stream (up to 8 KB) play out"
            );
            let mut taken = blocks.reset(stream.queued_bytes() as u32);
            // A loop's headers no pass has reported yet, then those not yet taken.
            for addr in looper.reset() {
                // A first-pass block still queued was taken already.
                if !taken.contains(&addr) {
                    taken.push(addr);
                }
            }
            taken.extend(receiver.try_iter());
            // The caller reports them (waveOutReset), as Wine's WINMM_Reset does on its thread.
            shared
                .reset
                .2
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(taken);
            // Wine: WINMM_Reset sets played_frames to 0.
            shared
                .position
                .played
                .store(0, std::sync::atomic::Ordering::Release);
            did.store(want, std::sync::atomic::Ordering::Release);
        }
        // waveOutPause: no block is played (or done) until waveOutRestart.
        if shared.paused.load(std::sync::atomic::Ordering::Acquire) {
            crate::gil::sleep(20);
            continue;
        }
        // Whether a block was handed to the stream this pass (wave_held).
        let mut fresh = false;
        while stream.queued_bytes() < 8 << 10 {
            // A loop's next pass comes before any block written after its ENDLOOP. (Its samples
            // were scaled by the volume when first written.)
            if let Some(pass) = looper.replay() {
                for o in pass {
                    stream.put_data(&o.samples);
                    blocks.push(o.addr, o.len, o.samples.len() as u32);
                }
                fresh = true;
                continue;
            }
            // The device was closed or reopened (the sender gone): this stream is done. The
            // wait hands the turn over (crate::gil): holding it, the program could never write
            // the block this waits for. It wakes every 50 ms to see to a waveOutReset.
            let addr = match crate::gil::blocking(|| recv_within(&receiver, 50)) {
                Ok(addr) => addr,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    left("its device closed or reopened", &blocks, &receiver);
                    return;
                }
            };
            // (waveOutWrite checked the header is guest memory; a WAVEHDR needn't be aligned, so
            // it is copied out rather than referenced.)
            let Some(header) = crate::Ptr::<WAVEHDR>::new(addr).read(&ctx.memory) else {
                continue;
            };
            // The samples: a block whose lpData/dwBufferLength run off the guest memory plays
            // nothing but is still marked done, so a program waiting for it goes on (Wine's
            // mixer would fault reading it, in its own thread).
            let buf = match crate::guest::bytes(
                &ctx.memory,
                header.lpData,
                header.dwBufferLength as usize,
            ) {
                Some(buf) => buf,
                None => {
                    log::warn!(
                        "waveOutWrite block {addr:#x}: data {:#x}+{:#x} isn't guest memory: played as nothing",
                        header.lpData,
                        header.dwBufferLength
                    );
                    &[]
                }
            };
            let block_len = buf.len() as u32;
            // The samples as the signed 16-bit ones the stream takes (Wine's mapper converts
            // too: msacm32's PCM converter, e.g. cvtU8S16 in pcmconverter.c).
            let mut samples = layout.to_s16(buf);
            let out_len = samples.len() as u32;
            let volume = shared.volume.load(std::sync::atomic::Ordering::Relaxed);
            if volume != u32::MAX {
                // waveOutSetVolume's volume, as Wine sets the stream's channel volumes (left
                // the low word, right the high, each of 0xffff).
                scale(&mut samples, volume, shared.channels);
            }
            let o = looper.written(
                addr,
                header.dwFlags.bits(),
                header.dwLoops,
                block_len,
                samples,
            );
            stream.put_data(&o.samples);
            blocks.push(o.addr, o.len, out_len);
            fresh = true;
            wave_trace::count(&wave_trace::RECEIVED);
        }

        let in_stream = stream.queued_bytes() as u32;
        let (mut finished, played) = blocks.retire(in_stream);
        // A loop's headers held for its last pass (wave_loop).
        finished.retain(|&addr| looper.played(addr));
        // A tail the page's player holds while the program waits for it: silence after it, as
        // a device plays on (wave_held, issue 1668). Not under THESEUS_VCLOCK: its HELD_MS
        // there is virtual time, which passes with no real time for the player to play in.
        let frame = u32::from(shared.channels).saturating_mul(2);
        let pad = held.pass(
            in_stream,
            blocks.queued.iter().any(|b| b.0 != 0),
            fresh,
            stream.is_playing() && !host::vclock::on(),
            host::host().time(),
            frame,
            shared.position.sample_rate.saturating_mul(frame),
        );
        if pad != 0 {
            log::info!(
                "waveOut: the page's player held the last {in_stream} bytes of a block for \
                 {} ms with no block written since: {pad} bytes of silence after them (issue 1668)",
                wave_held::HELD_MS
            );
            wave_trace::event(format_args!(
                "open #{open_no}: held tail {in_stream} B padded with {pad} B of silence"
            ));
            stream.put_data(&vec![0u8; pad as usize]);
            blocks.push(0, 0, pad);
        }
        if wave_trace::on() {
            use std::sync::atomic::Ordering::Relaxed;
            wave_trace::PASSES.fetch_add(1, Relaxed);
            wave_trace::OPEN_NO.store(open_no, Relaxed);
            wave_trace::STREAM.store(stream.id(), Relaxed);
            wave_trace::QUEUED.store(in_stream, Relaxed);
            wave_trace::PLAYING.store(u32::from(stream.is_playing()), Relaxed);
            wave_trace::PENDING.store(blocks.queued.len() as u32, Relaxed);
            wave_trace::DONE.fetch_add(finished.len() as u32, Relaxed);
            wave_trace::tick("mixer");
        }
        // The position and every finished block's flags at once, as a device reports them;
        // then a WOM_DONE per block, handed over between them (wave_handover).
        shared
            .position
            .played
            .store(played, std::sync::atomic::Ordering::Release);
        let reported = host::host().time();
        report_done(ctx, &notify, &shared.closed, &finished, &mut hand_over);
        let spent = host::host().time().wrapping_sub(reported);

        // (With the turn handed over, as Sleep does.) The hand-overs' waits come off it, so a
        // pass is never longer than with none (issue 1648 review).
        crate::gil::sleep(50u32.saturating_sub(spent));
    }
}

/// The mixer thread's blocks handed to the host stream, oldest first. The stream says only how
/// many bytes it still holds, so a block is done once the bytes taken from the stream since it
/// was queued (its own and those before it) have played. 8-bit blocks go to the stream as 16-bit
/// (twice the bytes), so each block counts its program bytes and its stream bytes apart (issue
/// 0785). After a waveOutReset the bytes already in the stream play out first: they are a
/// leading entry with no block, so a block written after the reset isn't credited with them
/// (issue 0941).
#[derive(Default)]
struct Blocks {
    /// (header address, 0 for the leftover after a reset; program bytes; stream bytes).
    queued: VecDeque<(u32, u32, u32)>,
    /// The stream bytes of everything in `queued`.
    pending: u32,
    /// The program bytes of the blocks done since the open or reset.
    played: u32,
}

impl Blocks {
    fn push(&mut self, addr: u32, len: u32, out_len: u32) {
        self.pending = self.pending.wrapping_add(out_len);
        self.queued.push_back((addr, len, out_len));
    }

    /// A reset: the blocks queued (to report done), and the `left` stream bytes still to play
    /// counted ahead of anything written next.
    fn reset(&mut self, left: u32) -> Vec<u32> {
        // A header queued twice (a loop's first and last pass, wave_loop) is reported once.
        let mut taken: Vec<u32> = Vec::new();
        for (addr, _, _) in std::mem::take(&mut self.queued) {
            if addr != 0 && !taken.contains(&addr) {
                taken.push(addr);
            }
        }
        self.played = 0;
        self.pending = left;
        if left != 0 {
            self.queued.push_back((0, 0, left));
        }
        taken
    }

    /// With `in_stream` bytes still in the stream: the blocks now done, in order, and the
    /// position (program bytes of the blocks done, plus the share of the next one played).
    fn retire(&mut self, in_stream: u32) -> (Vec<u32>, u32) {
        let mut finished = Vec::new();
        let mut partial = 0u32;
        while let Some(&(addr, len, out_len)) = self.queued.front() {
            let consumed = self.pending.saturating_sub(in_stream);
            if consumed >= out_len {
                self.pending = self.pending.saturating_sub(out_len);
                self.played = self.played.wrapping_add(len);
                self.queued.pop_front();
                if addr != 0 {
                    finished.push(addr);
                }
            } else {
                if addr != 0 {
                    // Program bytes: the stream share scaled by the block's sizes (8-bit
                    // doubles, 24/32-bit, float and multichannel shrink). out_len > consumed.
                    partial = u64::from(consumed)
                        .saturating_mul(u64::from(len))
                        .checked_div(u64::from(out_len))
                        .map_or(0, |p| p as u32);
                }
                break;
            }
        }
        (finished, self.played.wrapping_add(partial))
    }
}

/// waveOutOpen on the one output device (0 or WAVE_MAPPER): 8- and 16-bit PCM (8-bit converted,
/// as Wine's mapper does), with Wine's checks: a handle pointer unless only querying, a format,
/// a window callback that is a window, a nonzero rate; other formats are WAVERR_BADFORMAT.
/// Every callback kind gets WOM_OPEN, then WOM_DONE per buffer.
// Wine: dlls/winmm/waveform.c waveOutOpen, WOD_Open, WINMM_OpenDevice;
// dlls/winmm/winmm.c WINMM_CheckCallback
#[win32_derive::dllexport(nolock)]
pub fn waveOutOpen(
    ctx: &mut Context,
    phwo: u32,
    uDeviceID: u32,
    pwfx: u32,
    dwCallback: u32,
    dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    let query = fdwOpen & WAVE_FORMAT_QUERY != 0;
    if (phwo == 0 && !query) || pwfx == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if fdwOpen & CALLBACK_TYPEMASK == 0x0001_0000
        && dwCallback != 0
        && !crate::user32::IsWindow(ctx, crate::user32::HWND::from_raw(dwCallback))
    {
        return MMSYSERR_INVALPARAM;
    }
    let fail = |ctx: &mut Context, r: u32| {
        if phwo != 0 && !query {
            ctx.memory.write::<u32>(phwo, 0);
        }
        r
    };
    if uDeviceID != 0 && uDeviceID != WAVE_MAPPER {
        return fail(ctx, MMSYSERR_BADDEVICEID);
    }
    // Wine reads *lpFormat (a bad pointer faults: guest::bad_pointer, MMSYSERR_INVALPARAM).
    let Some(fmt) = crate::Ptr::<WAVEFORMATEX>::new(pwfx).read(&ctx.memory) else {
        crate::guest::bad_pointer("waveOutOpen", pwfx);
        return fail(ctx, MMSYSERR_INVALPARAM);
    };
    // Only plain PCM: other tags take the format's verdict (WAVERR_BADFORMAT).
    // Wine: dlls/winmm/waveform.c WINMM_OpenDevice (inside wFormatTag == WAVE_FORMAT_PCM)
    if fmt.wFormatTag == 1 && fmt.nSamplesPerSec == 0 {
        return fail(ctx, MMSYSERR_INVALPARAM);
    }
    // A WAVEFORMATEXTENSIBLE's tail, past the 18 bytes of WAVEFORMATEX, when cbSize covers it.
    let ext = if fmt.wFormatTag == 0xfffe && fmt.cbSize >= 22 {
        let tail = pwfx.wrapping_add(18);
        let Some(ext) = crate::Ptr::<wave_format::Extensible>::new(tail).read(&ctx.memory) else {
            crate::guest::bad_pointer("waveOutOpen", tail);
            return fail(ctx, MMSYSERR_INVALPARAM);
        };
        Some(ext)
    } else {
        None
    };
    // 8/16/24/32-bit PCM and 32-bit float, plain or extensible, any channels (Windows' rules:
    // wave_format::classify); the mixer thread makes 16-bit mono or stereo of them.
    let layout = match wave_format::classify(&fmt, ext.as_ref(), fdwOpen & WAVE_FORMAT_DIRECT != 0)
    {
        Ok(layout) => layout,
        Err(e) => return fail(ctx, e),
    };
    if query {
        return MMSYSERR_NOERROR;
    }

    let stream = host::host().create_audio_stream(host::AudioSpec {
        channels: u32::from(layout.out_channels()),
        sample_rate: fmt.nSamplesPerSec,
    });
    stream.resume();

    let (sender, receiver) = std::sync::mpsc::channel::<u32>();
    let notify = Notify::from_open(fdwOpen, dwCallback, dwInstance);
    let shared = Shared {
        volume: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
        reset: std::sync::Arc::default(),
        closed: std::sync::Arc::default(),
        paused: std::sync::Arc::default(),
        channels: layout.out_channels(),
        position: std::sync::Arc::new(Position {
            played: Default::default(),
            sample_rate: fmt.nSamplesPerSec,
            bytes_per_sec: fmt.nAvgBytesPerSec,
            block_align: u32::from(fmt.nBlockAlign),
        }),
    };
    // A device opened again without waveOutClose: the old mixer thread stops (its sender goes
    // too, but a paused thread doesn't wait on it).
    let open_no = if wave_trace::on() {
        wave_trace::OPENS
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1)
    } else {
        0
    };
    wave_trace::event(format_args!(
        "open #{open_no}: {} Hz {} ch {} bit, {notify:?}, stream {:#x}{}",
        fmt.nSamplesPerSec,
        fmt.nChannels,
        fmt.wBitsPerSample,
        stream.id(),
        if state().wave.is_some() {
            ", replacing the open device without waveOutClose"
        } else {
            ""
        }
    ));
    if let Some(old) = state().wave.as_ref() {
        old.closed.store(true, std::sync::atomic::Ordering::Release);
    }
    state().wave = Some(State {
        sender,
        notify,
        device: uDeviceID,
        volume: shared.volume.clone(),
        reset: shared.reset.clone(),
        closed: shared.closed.clone(),
        paused: shared.paused.clone(),
        position: shared.position.clone(),
    });

    kernel32::lock().create_thread(ctx, "winmm thread".to_string(), false, move |ctx| {
        thread_proc(ctx, stream, receiver, notify, layout, shared, open_no)
    });

    let hwo = HWO;
    ctx.memory.write::<u32>(phwo, hwo);
    notify.send(ctx, hwo, MM_WOM::OPEN as u32, 0);
    MMSYSERR_NOERROR
}

/// waveOutReset: playback stops; every block written is marked done (WHDR_DONE, WOM_DONE) in
/// order before this returns. MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutReset -> WINMM_Reset
// provenance: wine-informed dlls/winmm/waveform.c waveOutReset
#[win32_derive::dllexport(nolock)]
pub fn waveOutReset(ctx: &mut Context, hwo: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    wave_trace::event(format_args!("waveOutReset"));
    drain_reset_blocks(ctx);
    let Some((reset, notify, closed, paused)) = state().wave.as_ref().map(|w| {
        (
            w.reset.clone(),
            w.notify,
            w.closed.clone(),
            w.paused.clone(),
        )
    }) else {
        return MMSYSERR_INVALHANDLE;
    };
    // Wine: WINMM_Reset stops the device; the next waveOutWrite starts it again, so a pause
    // doesn't outlive a reset.
    paused.store(false, std::sync::atomic::Ordering::Release);
    let want = reset
        .0
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
        .wrapping_add(1);
    // The mixer thread does it (it holds the blocks), within its 50 ms wait: the turn is
    // handed over meanwhile (crate::gil::sleep), as Wine's call waits on its device thread.
    for _ in 0..100 {
        if (reset
            .1
            .load(std::sync::atomic::Ordering::Acquire)
            .wrapping_sub(want) as i32)
            >= 0
        {
            // Each block the reset took: WHDR_DONE and WOM_DONE, in order, on this thread
            // (Wine: WINMM_Reset notifies after leaving the device lock, in the caller).
            let blocks = std::mem::take(
                &mut *reset
                    .2
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            for addr in blocks {
                block_done(ctx, &notify, &closed, addr);
            }
            return MMSYSERR_NOERROR;
        }
        crate::gil::sleep(10);
    }
    // The blocks it takes back are reported by the next call that drains them (waveOutWrite,
    // waveOutReset, waveOutClose).
    log::warn!("waveOutReset: the mixer thread didn't answer within 1 s");
    MMSYSERR_NOERROR
}

/// waveOutBreakLoop: a no-op (faked!), returning MMSYSERR_NOERROR for the open device and
/// MMSYSERR_INVALHANDLE otherwise; a loop playing keeps looping (until waveOutReset). Ending it
/// is an open follow-up (see wave_loop).
#[win32_derive::dllexport(nolock)]
pub fn waveOutBreakLoop(_ctx: &mut Context, hwo: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    crate::faked::faked!(
        "winmm",
        "waveOutBreakLoop: not emulated; a loop playing keeps looping until waveOutReset"
    );
    MMSYSERR_NOERROR
}

/// waveOutPause: playback stops where it is (blocks written meanwhile wait, not done) until
/// waveOutRestart; MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutPause -> WINMM_Pause (the stream stopped, device->stopped)
// provenance: wine-informed dlls/winmm/waveform.c waveOutPause
#[win32_derive::dllexport(nolock)]
pub fn waveOutPause(_ctx: &mut Context, hwo: u32) -> u32 {
    set_paused(hwo, true)
}

/// Report the blocks a waveOutReset took back that it didn't report itself (it gave up waiting
/// for the mixer thread): WHDR_DONE and WOM_DONE, in order, on this thread, as the reset would
/// have. Issue 0782: left parked, they stayed WHDR_INQUEUE.
fn drain_reset_blocks(ctx: &mut Context) {
    let Some((reset, notify, closed)) = state()
        .wave
        .as_ref()
        .map(|w| (w.reset.clone(), w.notify, w.closed.clone()))
    else {
        return;
    };
    let blocks = std::mem::take(
        &mut *reset
            .2
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    for addr in blocks {
        block_done(ctx, &notify, &closed, addr);
    }
}

/// waveOutRestart: playback goes on after waveOutPause (nothing happens if it wasn't paused);
/// MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutRestart -> WINMM_Restart (the stream started if stopped)
// provenance: wine-informed dlls/winmm/waveform.c waveOutRestart
#[win32_derive::dllexport(nolock)]
pub fn waveOutRestart(_ctx: &mut Context, hwo: u32) -> u32 {
    set_paused(hwo, false)
}

/// An open device, as waveOutOpen leaves it but without the mixer thread (for tests); its pause
/// flag.
#[cfg(test)]
pub(crate) fn open_for_test() -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
    let paused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    state().wave = Some(State {
        sender,
        notify: Notify::None,
        device: 0,
        volume: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX)),
        reset: std::sync::Arc::default(),
        closed: std::sync::Arc::default(),
        paused: paused.clone(),
        position: std::sync::Arc::default(),
    });
    paused
}

fn set_paused(hwo: u32, paused: bool) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    wave_trace::event(format_args!(
        "{}",
        if paused {
            "waveOutPause"
        } else {
            "waveOutRestart"
        }
    ));
    let Some(w) = state().wave.as_ref().map(|w| w.paused.clone()) else {
        return MMSYSERR_INVALHANDLE;
    };
    if paused {
        crate::faked::faked!(
            "winmm",
            "waveOutPause: the samples already queued to the host stream (up to 8 KB) play out"
        );
    }
    w.store(paused, std::sync::atomic::Ordering::Release);
    MMSYSERR_NOERROR
}

/// waveOutSetVolume: the device's left (low word) and right (high word) volume, applied to
/// what is written from now on; MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutSetVolume (the stream's channel volumes, each word / 0xffff)
// provenance: wine-informed dlls/winmm/waveform.c waveOutSetVolume
#[win32_derive::dllexport(nolock)]
pub fn waveOutSetVolume(_ctx: &mut Context, hwo: u32, dwVolume: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    if let Some(w) = state().wave.as_ref() {
        w.volume
            .store(dwVolume, std::sync::atomic::Ordering::Relaxed);
    }
    MMSYSERR_NOERROR
}

/// waveOutClose: the device closed (its mixer thread ends) and WOM_CLOSE sent;
/// MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutClose (WINMM_ValidateAndLock, WODM_CLOSE, then
// WINMM_NotifyClient(WOM_CLOSE); blocks still queued don't stop it)
// provenance: wine-informed dlls/winmm/waveform.c waveOutClose
#[win32_derive::dllexport(nolock)]
pub fn waveOutClose(ctx: &mut Context, hwo: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    drain_reset_blocks(ctx);
    let Some(wave) = state().wave.take() else {
        return MMSYSERR_INVALHANDLE;
    };
    wave_trace::event(format_args!("waveOutClose"));
    // The mixer thread stops reporting blocks now; dropping the sender ends it at its next wait.
    wave.closed
        .store(true, std::sync::atomic::Ordering::Release);
    let notify = wave.notify;
    drop(wave);
    notify.send(ctx, HWO, MM_WOM::CLOSE as u32, 0);
    MMSYSERR_NOERROR
}

/// waveOutGetID: the device the handle was opened on (0, or WAVE_MAPPER) into `puDeviceID`.
// Wine: dlls/winmm/waveform.c waveOutGetID (NULL: MMSYSERR_INVALPARAM, before the handle is
// checked; not an open device: MMSYSERR_INVALHANDLE; the mapper's index is WAVE_MAPPER)
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetID
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetID(ctx: &mut Context, hwo: u32, puDeviceID: u32) -> u32 {
    if puDeviceID == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let Some(device) = state().wave.as_ref().map(|w| w.device) else {
        return MMSYSERR_INVALHANDLE;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, puDeviceID, &device.to_le_bytes()) {
        crate::guest::bad_pointer("waveOutGetID", puDeviceID);
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_NOERROR
}

/// A block done: WHDR_DONE set, WHDR_INQUEUE cleared, the program told (WOM_DONE); nothing
/// once the device is closed.
// Wine: dlls/winmm/waveform.c WOD_PushData/WOD_Close (WINMM_CloseDevice stops the device: no
// WOM_DONE follows waveOutClose's WOM_CLOSE)
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WINMM_NotifyClient
fn block_done(
    ctx: &mut Context,
    notify: &Notify,
    closed: &std::sync::atomic::AtomicBool,
    addr: u32,
) {
    if closed.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    mark_done(ctx, addr);
    notify.send(ctx, HWO, MM_WOM::DONE as u32, addr);
}

/// One pass's finished blocks reported (wave_handover::report): each marked done just before
/// its own WOM_DONE. Before an auto-reset CALLBACK_EVENT's event is set again, the turn is handed
/// over until the program took the last set, until PASS_CAP_MS elapsed from the pass's start;
/// under THESEUS_VCLOCK (virtual time) no wait, a yield.
// Wine: dlls/winmm/waveform.c WOD_PushData (WHDR_DONE per finished header, then
// WINMM_NotifyClient WOM_DONE)
// provenance: wine-informed dlls/winmm/waveform.c WOD_PushData, WINMM_NotifyClient
fn report_done(
    ctx: &mut Context,
    notify: &Notify,
    closed: &std::sync::atomic::AtomicBool,
    finished: &[u32],
    hand_over: &mut wave_handover::HandOver,
) {
    use std::sync::atomic::Ordering::Acquire;
    let event = match *notify {
        Notify::Event(h) => Some(crate::HANDLE::from_raw(h)),
        _ => None,
    };
    let started = host::host().time();
    let ctx = std::cell::RefCell::new(ctx);
    wave_handover::report(
        finished,
        || closed.load(Acquire),
        |addr| mark_done(&mut ctx.borrow_mut(), addr),
        |addr| notify.send(&mut ctx.borrow_mut(), HWO, MM_WOM::DONE as u32, addr),
        || {
            let Some(h) = event else { return };
            if host::vclock::on() {
                crate::gil::yield_now();
                if !closed.load(Acquire) && crate::kernel32::auto_event_is_set(h) == Some(true) {
                    wave_handover::merged("virtual clock: one yield, the event still set");
                }
                return;
            }
            hand_over.wait(
                started,
                || host::host().time(),
                || !closed.load(Acquire) && crate::kernel32::auto_event_is_set(h) == Some(true),
                || crate::gil::sleep(1),
            );
        },
    );
}

/// WHDR_DONE set and WHDR_INQUEUE cleared in a block's header.
fn mark_done(ctx: &mut Context, addr: u32) {
    let ptr = crate::Ptr::<WAVEHDR>::new(addr);
    if let Some(mut header) = ptr.read(&ctx.memory) {
        header.dwFlags.insert(WHDR::DONE);
        header.dwFlags.remove(WHDR::INQUEUE);
        let _ = ptr.write(&mut ctx.memory, header);
    }
}

/// What waveOutOpen shares with its mixer thread.
struct Shared {
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    volume: std::sync::Arc<std::sync::atomic::AtomicU32>,
    reset: Reset,
    channels: u16,
    position: std::sync::Arc<Position>,
}

/// 16-bit little-endian samples scaled by a waveOutSetVolume volume: the left channel (every
/// sample of mono) by the low word, the right by the high, each of 0xffff.
fn scale(samples: &mut [u8], volume: u32, channels: u16) {
    let (left, right) = (volume & 0xffff, volume >> 16);
    for (i, s) in samples.chunks_exact_mut(2).enumerate() {
        let v = if channels == 2 && i % 2 == 1 {
            right
        } else {
            left
        };
        let Ok(b) = <[u8; 2]>::try_from(&*s) else {
            continue;
        };
        let x = i32::from(i16::from_le_bytes(b));
        let y = x.saturating_mul(v as i32).checked_div(0xffff).unwrap_or(0) as i16;
        for (d, b) in s.iter_mut().zip(y.to_le_bytes()) {
            *d = b;
        }
    }
}

#[repr(C)]
#[derive(
    Debug, zerocopy::FromBytes, zerocopy::Immutable, zerocopy::KnownLayout, zerocopy::IntoBytes,
)]
pub struct WAVEHDR {
    lpData: u32,
    dwBufferLength: u32,
    dwBytesRecorded: u32,
    dwUser: u32,
    dwFlags: WHDR,
    dwLoops: u32,
    lpNext: u32,
    reserved: u32,
}

win32flags! {
    pub struct WHDR {
        const DONE      = 0x00000001;
        const PREPARED  = 0x00000002;
        const BEGINLOOP = 0x00000004;
        const ENDLOOP   = 0x00000008;
        const INQUEUE   = 0x00000010;
    }
}

/// The header's flags; a bad pointer is guest::bad_pointer (Wine faults reading it) and None.
fn header_flags(ctx: &Context, call: &str, pwh: u32) -> Option<u32> {
    // The whole header must be there (a WAVEHDR running off the memory is refused whole).
    let flags = crate::Ptr::<WAVEHDR>::new(pwh)
        .read(&ctx.memory)
        .map(|h| h.dwFlags.bits());
    if flags.is_none() {
        crate::guest::bad_pointer(call, pwh);
    }
    flags
}

fn set_header_flags(ctx: &mut Context, pwh: u32, flags: u32) {
    let _ = crate::Ptr::<u32>::new(pwh.wrapping_add(16)).write(&mut ctx.memory, flags);
}

/// waveOutPrepareHeader: WHDR_PREPARED set, WHDR_DONE and WHDR_INQUEUE cleared; a prepared
/// header is left as it is (before the handle is checked); MMSYSERR_INVALHANDLE unless `hwo` is
/// the open device.
// Wine: dlls/winmm/waveform.c waveOutPrepareHeader ("if(!header || uSize < sizeof(WAVEHDR))",
// WHDR_PREPARED already: MMSYSERR_NOERROR) -> WINMM_PrepareHeader ("flags cleared since w2k")
// provenance: wine-informed dlls/winmm/waveform.c waveOutPrepareHeader, WINMM_PrepareHeader
#[win32_derive::dllexport(nolock)]
pub fn waveOutPrepareHeader(ctx: &mut Context, hwo: u32, pwh: u32, cbwh: u32) -> u32 {
    if pwh == 0 || cbwh < std::mem::size_of::<WAVEHDR>() as u32 {
        return MMSYSERR_INVALPARAM;
    }
    // A WAVEHDR needn't be aligned: its flags are copied, not referenced.
    let Some(flags) = header_flags(ctx, "waveOutPrepareHeader", pwh) else {
        return MMSYSERR_INVALPARAM;
    };
    if flags & WHDR::PREPARED.bits() != 0 {
        return MMSYSERR_NOERROR;
    }
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let flags = (flags | WHDR::PREPARED.bits()) & !(WHDR::DONE.bits() | WHDR::INQUEUE.bits());
    set_header_flags(ctx, pwh, flags);
    MMSYSERR_NOERROR
}

/// waveOutUnprepareHeader: WHDR_PREPARED cleared; a queued header is WAVERR_STILLPLAYING, an
/// unprepared one left as it is (both before the handle is checked).
// Wine: dlls/winmm/waveform.c waveOutUnprepareHeader -> WINMM_UnprepareHeader
// provenance: wine-informed dlls/winmm/waveform.c waveOutUnprepareHeader, WINMM_UnprepareHeader
#[win32_derive::dllexport(nolock)]
pub fn waveOutUnprepareHeader(ctx: &mut Context, hwo: u32, pwh: u32, cbwh: u32) -> u32 {
    const WAVERR_STILLPLAYING: u32 = 33;
    if pwh == 0 || cbwh < std::mem::size_of::<WAVEHDR>() as u32 {
        return MMSYSERR_INVALPARAM;
    }
    let Some(flags) = header_flags(ctx, "waveOutUnprepareHeader", pwh) else {
        return MMSYSERR_INVALPARAM;
    };
    if flags & WHDR::INQUEUE.bits() != 0 {
        return WAVERR_STILLPLAYING;
    }
    if flags & WHDR::PREPARED.bits() == 0 {
        return MMSYSERR_NOERROR;
    }
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    set_header_flags(ctx, pwh, flags & !WHDR::PREPARED.bits());
    MMSYSERR_NOERROR
}

/// waveOutWrite: the block queued (WHDR_INQUEUE set, WHDR_DONE cleared) for the mixer thread;
/// an unprepared header (or no data) is WAVERR_UNPREPARED, a queued one WAVERR_STILLPLAYING.
// Wine: dlls/winmm/waveform.c waveOutWrite (WINMM_ValidateAndLock: MMSYSERR_INVALHANDLE; then
// "!header->lpData || !(header->dwFlags & WHDR_PREPARED)": WAVERR_UNPREPARED; WHDR_INQUEUE:
// WAVERR_STILLPLAYING; then lpNext = NULL, ~WHDR_DONE, |WHDR_INQUEUE)
// provenance: wine-informed dlls/winmm/waveform.c waveOutWrite
#[win32_derive::dllexport(nolock)]
pub fn waveOutWrite(ctx: &mut Context, hwo: u32, pwh: u32, cbwh: u32) -> u32 {
    const WAVERR_STILLPLAYING: u32 = 33;
    const WAVERR_UNPREPARED: u32 = 34;
    // The handle first; the size isn't checked, as Wine's (issue 0943: a short size was
    // refused and the header read before the handle was checked).
    wave_trace::tick("waveOutWrite");
    if !open_device(hwo) {
        wave_trace::count(&wave_trace::INVALID);
        return MMSYSERR_INVALHANDLE;
    }
    if cbwh < std::mem::size_of::<WAVEHDR>() as u32 {
        crate::faked::faked!(
            kind: "flag",
            "winmm",
            "waveOutWrite: a uSize short of a WAVEHDR is ignored (as Wine)"
        );
    }
    // The mixer thread reads the header later: a bad pointer fails here (Wine faults reading
    // it: guest::bad_pointer, MMSYSERR_INVALPARAM).
    let Some(header) = crate::Ptr::<WAVEHDR>::new(pwh).read(&ctx.memory) else {
        crate::guest::bad_pointer("waveOutWrite", pwh);
        return MMSYSERR_INVALPARAM;
    };
    drain_reset_blocks(ctx);
    let flags = header.dwFlags.bits();
    if header.lpData == 0 || flags & WHDR::PREPARED.bits() == 0 {
        wave_trace::count(&wave_trace::UNPREPARED);
        return WAVERR_UNPREPARED;
    }
    if flags & WHDR::INQUEUE.bits() != 0 {
        wave_trace::count(&wave_trace::STILL_PLAYING);
        return WAVERR_STILLPLAYING;
    }
    let old_next = crate::Ptr::<u32>::new(pwh.wrapping_add(24))
        .read(&ctx.memory)
        .unwrap_or(0);
    let mut state = state();
    let Some(wave) = state.wave.as_mut() else {
        return MMSYSERR_INVALHANDLE;
    };
    let _ = crate::Ptr::<u32>::new(pwh.wrapping_add(24)).write(&mut ctx.memory, 0); // lpNext
    set_header_flags(
        ctx,
        pwh,
        (flags & !WHDR::DONE.bits()) | WHDR::INQUEUE.bits(),
    );
    if wave.sender.send(pwh).is_err() {
        let _ = crate::Ptr::<u32>::new(pwh.wrapping_add(24)).write(&mut ctx.memory, old_next);
        set_header_flags(ctx, pwh, flags);
        return MMSYSERR_INVALHANDLE;
    }
    wave_trace::count(&wave_trace::WRITTEN);
    MMSYSERR_NOERROR
}

/// waveOutGetPosition: the bytes played since the open (or the last reset) as TIME_SAMPLES
/// (frames) or TIME_BYTES; any other format is answered as TIME_BYTES. A size short of an
/// MMTIME is MMSYSERR_ERROR, none (or no MMTIME) MMSYSERR_INVALPARAM.
// Wine: dlls/winmm/waveform.c waveOutGetPosition -> WINMM_GetPosition, WINMM_FramesToMMTime
// (played_frames; TIME_BYTES: MulDiv(frames, nAvgBytesPerSec, nSamplesPerSec))
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetPosition, WINMM_FramesToMMTime
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetPosition(ctx: &mut Context, hwo: u32, pmmt: u32, cbmmt: u32) -> u32 {
    const MMSYSERR_ERROR: u32 = 1;
    const MMTIME_SIZE: u32 = 12;
    const TIME_BYTES: u32 = 4;
    const TIME_SAMPLES: u32 = 2;
    if cbmmt == 0 || pmmt == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if cbmmt < MMTIME_SIZE {
        return MMSYSERR_ERROR;
    }
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let Some(pos) = state().wave.as_ref().map(|w| w.position.clone()) else {
        return MMSYSERR_INVALHANDLE;
    };
    let Some(kind) = crate::Ptr::<u32>::new(pmmt).read(&ctx.memory) else {
        crate::guest::bad_pointer("waveOutGetPosition", pmmt);
        return MMSYSERR_INVALPARAM;
    };
    let bytes = pos.played.load(std::sync::atomic::Ordering::Acquire);
    let frames = bytes.checked_div(pos.block_align).unwrap_or(0);
    let (kind, value) = if kind == TIME_SAMPLES {
        (TIME_SAMPLES, frames)
    } else {
        // MulDiv: rounded to the nearest (issue 0945: it was truncated).
        let rate = u64::from(pos.sample_rate);
        let cb = u64::from(frames)
            .saturating_mul(u64::from(pos.bytes_per_sec))
            .saturating_add(rate >> 1);
        let cb = cb.checked_div(rate).unwrap_or(0) as u32;
        (TIME_BYTES, cb)
    };
    let _ = crate::Ptr::<u32>::new(pmmt).write(&mut ctx.memory, kind);
    let _ = crate::Ptr::<u32>::new(pmmt.wrapping_add(4)).write(&mut ctx.memory, value);
    MMSYSERR_NOERROR
}

/// waveOutGetVolume: waveOutSetVolume's volume (left in the low word, right in the high);
/// MMSYSERR_INVALPARAM for no pointer (before the handle is checked).
// Wine: dlls/winmm/waveform.c waveOutGetVolume (the stream's channel volumes, each * 0xffff)
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetVolume
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetVolume(ctx: &mut Context, hwo: u32, pdwVolume: u32) -> u32 {
    if pdwVolume == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let Some(volume) = state()
        .wave
        .as_ref()
        .map(|w| w.volume.load(std::sync::atomic::Ordering::Relaxed))
    else {
        return MMSYSERR_INVALHANDLE;
    };
    if crate::Ptr::<u32>::new(pdwVolume)
        .write(&mut ctx.memory, volume)
        .is_none()
    {
        crate::guest::bad_pointer("waveOutGetVolume", pdwVolume);
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_NOERROR
}

/// waveOutMessage: DRV_QUERYMAPPABLE succeeds; DRVM_MAPPER_PREFERRED_GET and
/// DRVM_MAPPER_CONSOLEVOICECOM_GET give device 0 and status 0 (both pointers needed, else
/// MMSYSERR_INVALPARAM); anything else (the device-interface and instance-id queries among
/// them) MMSYSERR_NOTSUPPORTED.
// Wine: dlls/winmm/waveform.c waveOutMessage (g_out_voicecom_id: the default device, 0 here)
// provenance: wine-informed dlls/winmm/waveform.c waveOutMessage
#[win32_derive::dllexport(nolock)]
pub fn waveOutMessage(ctx: &mut Context, _hwo: u32, uMsg: u32, dw1: u32, dw2: u32) -> u32 {
    const MMSYSERR_NOTSUPPORTED: u32 = 8;
    const DRV_QUERYMAPPABLE: u32 = 0x0800 + 5;
    const DRVM_MAPPER_PREFERRED_GET: u32 = 0x2000 + 21;
    const DRVM_MAPPER_CONSOLEVOICECOM_GET: u32 = 0x2000 + 23;
    match uMsg {
        DRV_QUERYMAPPABLE => MMSYSERR_NOERROR,
        DRVM_MAPPER_PREFERRED_GET | DRVM_MAPPER_CONSOLEVOICECOM_GET => {
            if dw1 == 0 || dw2 == 0 {
                return MMSYSERR_INVALPARAM;
            }
            let ok = crate::Ptr::<u32>::new(dw1)
                .write(&mut ctx.memory, 0)
                .is_some()
                && crate::Ptr::<u32>::new(dw2)
                    .write(&mut ctx.memory, 0)
                    .is_some();
            if !ok {
                crate::guest::bad_pointer("waveOutMessage", dw1);
                return MMSYSERR_INVALPARAM;
            }
            MMSYSERR_NOERROR
        }
        0x0800..=0x0fff => {
            crate::faked::faked!(
                "winmm",
                "waveOutMessage: the DRV_QUERY* device-interface/instance-id queries: MMSYSERR_NOTSUPPORTED"
            );
            MMSYSERR_NOTSUPPORTED
        }
        _ => MMSYSERR_NOTSUPPORTED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    /// waveOutOpen's refusals as Wine's (dlls/winmm/tests/wave.c wave_out_test_device and
    /// test_fragmentsize's error checks): no format or handle pointer, a device other than 0
    /// or WAVE_MAPPER, a non-PCM or unplayable format, a zero rate; WAVE_FORMAT_QUERY of a
    /// playable format succeeds without opening; writing without an open device is
    /// MMSYSERR_INVALHANDLE. None of these panics.
    #[test]
    fn wave_out_open_errors() {
        in_own_process(concat!(module_path!(), "::wave_out_open_errors"), || {
            let mut ctx = context();
            let (phwo, fmt) = (0x2000, 0x2100);
            let put = |ctx: &mut Context, tag: u16, ch: u16, rate: u32, bits: u16| {
                ctx.memory.write::<u16>(fmt, tag);
                ctx.memory.write::<u16>(fmt + 2, ch);
                ctx.memory.write::<u32>(fmt + 4, rate);
                ctx.memory
                    .write::<u32>(fmt + 8, rate * ch as u32 * bits as u32 / 8);
                ctx.memory.write::<u16>(fmt + 12, ch * bits / 8);
                ctx.memory.write::<u16>(fmt + 14, bits);
                ctx.memory.write::<u16>(fmt + 16, 0);
            };
            put(&mut ctx, 1, 2, 22050, 16);
            assert_eq!(
                waveOutOpen(&mut ctx, 0, 0, fmt, 0, 0, 0),
                MMSYSERR_INVALPARAM
            );
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, 0, 0, 0, 0),
                MMSYSERR_INVALPARAM
            );
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 7, fmt, 0, 0, 0),
                MMSYSERR_BADDEVICEID
            );
            // A window callback that is no window.
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0xdead, 0, 0x0001_0000),
                MMSYSERR_INVALPARAM
            );
            assert_eq!(waveOutOpen(&mut ctx, 0, 0, fmt, 0, 0, WAVE_FORMAT_QUERY), 0);
            assert_eq!(
                waveOutOpen(&mut ctx, 0, WAVE_MAPPER, fmt, 0, 0, WAVE_FORMAT_QUERY),
                0
            );
            put(&mut ctx, 1, 1, 11025, 8);
            assert_eq!(waveOutOpen(&mut ctx, 0, 0, fmt, 0, 0, WAVE_FORMAT_QUERY), 0);
            // Plain WAVEFORMATEX of more than two channels (wave.c validate_fmt: BADFORMAT).
            put(&mut ctx, 1, 3, 44100, 16);
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0, 0, 0),
                WAVERR_BADFORMAT
            );
            assert_eq!(ctx.memory.read::<u32>(phwo), 0);
            put(&mut ctx, 2, 2, 44100, 4); // WAVE_FORMAT_ADPCM
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0, 0, 0),
                WAVERR_BADFORMAT
            );
            put(&mut ctx, 1, 2, 0, 16);
            assert_eq!(
                waveOutOpen(&mut ctx, phwo, 0, fmt, 0, 0, 0),
                MMSYSERR_INVALPARAM
            );
            assert_eq!(waveOutWrite(&mut ctx, 1, 0x3000, 32), MMSYSERR_INVALHANDLE);
            // No device: the handle is checked first, whatever the size (issue 0943).
            assert_eq!(waveOutWrite(&mut ctx, 1, 0x3000, 4), MMSYSERR_INVALHANDLE);
            assert_eq!(
                waveOutPrepareHeader(&mut ctx, 1, 0, 32),
                MMSYSERR_INVALPARAM
            );
        });
    }
}

#[cfg(test)]
// provenance: clean tools/wineprobe/jksw_misc.c (Wine 12 run outputs)
mod handle_tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    fn probe(name: &str) -> u32 {
        include_str!("../../../winapi/src/jksw_wine_probe.txt")
            .lines()
            .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(" ret=")))
            .and_then(|r| r.split(' ').next())
            .unwrap_or_else(|| panic!("no {name}"))
            .parse()
            .unwrap()
    }

    /// Without an open device every handle is MMSYSERR_INVALHANDLE, a NULL id pointer
    /// MMSYSERR_INVALPARAM first (Wine 12, deusex-web tools/wineprobe/jksw_misc.c); with one,
    /// its handle answers: the device it was opened on (WAVE_MAPPER as such), the volume kept,
    /// WOM_CLOSE's close (dlls/winmm/waveform.c waveOutGetID, waveOutSetVolume, waveOutClose).
    #[test]
    fn wave_out_handles() {
        in_own_process(concat!(module_path!(), "::wave_out_handles"), || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let id = 0x2000;
            ctx.memory.write::<u32>(id, 0xdead);
            assert_eq!(waveOutGetID(ctx, 0xdead, 0), probe("waveoutgetid_nullptr"));
            assert_eq!(waveOutGetID(ctx, 0xdead, id), probe("waveoutgetid_bad"));
            assert_eq!(
                ctx.memory.read::<u32>(id),
                0xdead,
                "waveoutgetid_bad id=dead"
            );
            assert_eq!(waveOutGetID(ctx, 0, id), probe("waveoutgetid_zero"));
            assert_eq!(waveOutClose(ctx, 0xdead), probe("waveoutclose_bad"));
            assert_eq!(waveOutClose(ctx, 0), probe("waveoutclose_zero"));
            assert_eq!(waveOutReset(ctx, 0xdead), probe("waveoutreset_bad"));
            assert_eq!(
                waveOutSetVolume(ctx, 0xdead, 0x8000_8000),
                probe("waveoutsetvolume_bad")
            );
            assert_eq!(
                waveOutSetVolume(ctx, 0, 0x8000_8000),
                probe("waveoutsetvolume_zero")
            );

            // An open device (as waveOutOpen leaves it, without the mixer thread).
            let (sender, receiver) = std::sync::mpsc::channel::<u32>();
            let volume = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(u32::MAX));
            state().wave = Some(State {
                sender,
                notify: Notify::None,
                device: WAVE_MAPPER,
                volume: volume.clone(),
                reset: std::sync::Arc::default(),
                closed: std::sync::Arc::default(),
                paused: std::sync::Arc::default(),
                position: std::sync::Arc::default(),
            });
            assert_eq!(waveOutGetID(ctx, HWO, id), MMSYSERR_NOERROR);
            assert_eq!(ctx.memory.read::<u32>(id), WAVE_MAPPER);
            assert_eq!(waveOutGetID(ctx, 2, id), MMSYSERR_INVALHANDLE);
            assert_eq!(waveOutSetVolume(ctx, HWO, 0x8000_4000), MMSYSERR_NOERROR);
            assert_eq!(
                volume.load(std::sync::atomic::Ordering::Relaxed),
                0x8000_4000
            );
            assert_eq!(waveOutClose(ctx, HWO), MMSYSERR_NOERROR);
            assert!(state().wave.is_none());
            assert!(
                receiver.recv().is_err(),
                "the mixer thread's channel is closed"
            );
            assert_eq!(waveOutClose(ctx, HWO), MMSYSERR_INVALHANDLE);
        });
    }

    /// A block finishing after waveOutClose is not reported: its header stays as it was. The
    /// flag the mixer thread checks is the one waveOutClose sets.
    #[test]
    fn no_block_done_after_close() {
        in_own_process(
            concat!(module_path!(), "::no_block_done_after_close"),
            || {
                let mut ctx = context();
                let ctx = &mut ctx;
                let hdr = 0x2000u32;
                let flags_at = hdr + 16; // WAVEHDR's dwFlags
                ctx.memory.write::<u32>(flags_at, 0x12); // WHDR_PREPARED | WHDR_INQUEUE
                let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
                let closed: std::sync::Arc<std::sync::atomic::AtomicBool> = Default::default();
                state().wave = Some(State {
                    sender,
                    notify: Notify::None,
                    device: 0,
                    volume: std::sync::Arc::default(),
                    reset: std::sync::Arc::default(),
                    closed: closed.clone(),
                    paused: Default::default(),
                    position: std::sync::Arc::default(),
                });
                assert_eq!(waveOutClose(ctx, HWO), MMSYSERR_NOERROR);
                assert!(closed.load(std::sync::atomic::Ordering::Acquire));
                block_done(ctx, &Notify::None, &closed, hdr);
                assert_eq!(
                    ctx.memory.read::<u32>(flags_at),
                    0x12,
                    "not reported after close"
                );
                let open = std::sync::atomic::AtomicBool::new(false);
                block_done(ctx, &Notify::None, &open, hdr);
                assert_eq!(
                    ctx.memory.read::<u32>(flags_at),
                    0x03,
                    "WHDR_DONE, not INQUEUE"
                );
            },
        );
    }

    /// waveOutReset reports the blocks the mixer thread took off the queue on the caller's
    /// thread, in order (Wine's WINMM_Reset notifies in the caller): marked done by the time it
    /// returns.
    #[test]
    fn reset_reports_in_caller() {
        in_own_process(concat!(module_path!(), "::reset_reports_in_caller"), || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (a, b) = (0x2000u32, 0x2100u32);
            for h in [a, b] {
                ctx.memory.write::<u32>(h + 16, 0x12); // WHDR_PREPARED | WHDR_INQUEUE
            }
            let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
            let reset: Reset = std::sync::Arc::default();
            // The mixer thread's side, done ahead: reset 1 answered, two blocks taken.
            reset.1.store(1, std::sync::atomic::Ordering::Release);
            reset.2.lock().unwrap().extend([a, b]);
            state().wave = Some(State {
                sender,
                notify: Notify::None,
                device: 0,
                volume: std::sync::Arc::default(),
                reset: reset.clone(),
                closed: std::sync::Arc::default(),
                paused: Default::default(),
                position: std::sync::Arc::default(),
            });
            assert_eq!(waveOutReset(ctx, HWO), MMSYSERR_NOERROR);
            for h in [a, b] {
                assert_eq!(
                    ctx.memory.read::<u32>(h + 16),
                    0x03,
                    "WHDR_DONE, not INQUEUE"
                );
            }
            assert!(reset.2.lock().unwrap().is_empty());
            state().wave = None;
        });
    }

    /// Blocks a waveOutReset parked but didn't report (it gave up waiting) are reported by
    /// waveOutClose before the device closes (issue 0782).
    #[test]
    fn close_reports_parked_reset_blocks() {
        in_own_process(
            concat!(module_path!(), "::close_reports_parked_reset_blocks"),
            || {
                let mut ctx = context();
                let ctx = &mut ctx;
                let hdr = 0x2000u32;
                ctx.memory.write::<u32>(hdr + 16, 0x12); // WHDR_PREPARED | WHDR_INQUEUE
                let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
                let reset: Reset = std::sync::Arc::default();
                reset.2.lock().unwrap().push(hdr);
                state().wave = Some(State {
                    sender,
                    notify: Notify::None,
                    device: 0,
                    volume: std::sync::Arc::default(),
                    reset: reset.clone(),
                    closed: std::sync::Arc::default(),
                    paused: Default::default(),
                    position: std::sync::Arc::default(),
                });
                assert_eq!(waveOutClose(ctx, HWO), MMSYSERR_NOERROR);
                assert_eq!(
                    ctx.memory.read::<u32>(hdr + 16),
                    0x03,
                    "WHDR_DONE, not INQUEUE"
                );
            },
        );
    }

    /// H58: waveOutWrite must not leave WHDR_INQUEUE set or clobber lpNext when the device has
    /// closed or the mixer channel has disconnected.
    #[test]
    fn h58_wave_out_write_restores_header_on_send_failure() {
        in_own_process(
            concat!(
                module_path!(),
                "::h58_wave_out_write_restores_header_on_send_failure"
            ),
            || {
                let mut ctx = context();
                let ctx = &mut ctx;
                let hdr = 0x2000u32;
                let orig_flags = WHDR::PREPARED.bits() | WHDR::DONE.bits();
                let orig_next = 0x1234_5678u32;
                ctx.memory.write::<u32>(hdr, 0x4000); // lpData
                ctx.memory.write::<u32>(hdr + 4, 64); // dwBufferLength
                ctx.memory.write::<u32>(hdr + 16, orig_flags);
                ctx.memory.write::<u32>(hdr + 24, orig_next);

                // Disconnected receiver causes wave.sender.send(pwh) to return Err.
                let (sender, receiver) = std::sync::mpsc::channel::<u32>();
                drop(receiver);
                state().wave = Some(State {
                    sender,
                    notify: Notify::None,
                    device: 0,
                    volume: std::sync::Arc::default(),
                    reset: std::sync::Arc::default(),
                    closed: std::sync::Arc::default(),
                    paused: Default::default(),
                    position: std::sync::Arc::default(),
                });
                assert_eq!(waveOutWrite(ctx, HWO, hdr, 32), MMSYSERR_INVALHANDLE);
                assert_eq!(
                    ctx.memory.read::<u32>(hdr + 16),
                    orig_flags,
                    "failed waveOutWrite must restore dwFlags (no stale WHDR_INQUEUE)"
                );
                assert_eq!(
                    ctx.memory.read::<u32>(hdr + 24),
                    orig_next,
                    "failed waveOutWrite must restore lpNext"
                );
                state().wave = None;
            },
        );
    }

    /// H64: waveOutReset waits until mixer reset generation >= want (not == want), so a second
    /// concurrent reset advancing the generation past `want` never causes a 1 s timeout.
    #[test]
    fn h64_wave_out_reset_accepts_generation_past_want() {
        in_own_process(
            concat!(
                module_path!(),
                "::h64_wave_out_reset_accepts_generation_past_want"
            ),
            || {
                let mut ctx = context();
                let ctx = &mut ctx;
                let (sender, _receiver) = std::sync::mpsc::channel::<u32>();
                let reset: Reset = std::sync::Arc::default();
                // Pre-advance the completed generation past want (want will be 1, mixer reports 2).
                reset.1.store(2, std::sync::atomic::Ordering::Release);
                state().wave = Some(State {
                    sender,
                    notify: Notify::None,
                    device: 0,
                    volume: std::sync::Arc::default(),
                    reset,
                    closed: std::sync::Arc::default(),
                    paused: Default::default(),
                    position: std::sync::Arc::default(),
                });
                let start = std::time::Instant::now();
                assert_eq!(waveOutReset(ctx, HWO), MMSYSERR_NOERROR);
                assert!(
                    start.elapsed() < std::time::Duration::from_millis(200),
                    "waveOutReset should return immediately when mixer generation >= want"
                );
                state().wave = None;
            },
        );
    }

    /// waveOutSetVolume's scaling: left by the low word, right by the high (stereo); mono by
    /// the low word; full volume leaves samples alone.
    #[test]
    fn volume_scaling() {
        let mut s: Vec<u8> = [32767i16, -32768, 1000, -1000]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        scale(&mut s, 0x0000_ffff, 2);
        let got: Vec<i16> = s
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(got, [32767, 0, 1000, 0]);
        let mut m: Vec<u8> = [20000i16, -20000]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        scale(&mut m, 0xffff_8000, 1);
        let got: Vec<i16> = m
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(got, [10000, -10000]);
    }
}

#[cfg(test)]
#[path = "wave_flags_tests.rs"]
mod wave_flags_tests;

#[cfg(test)]
#[path = "blocks_tests.rs"]
mod blocks_tests;

#[cfg(test)]
#[path = "tests_recv_within.rs"]
mod tests_recv_within;

#[path = "wave_format.rs"]
mod wave_format;

#[path = "wave_handover.rs"]
mod wave_handover;

#[path = "wave_loop.rs"]
mod wave_loop;

#[cfg(test)]
#[path = "tests_wave_loop.rs"]
mod tests_wave_loop;

#[cfg(test)]
#[path = "tests_wave_handover.rs"]
mod tests_wave_handover;

#[cfg(test)]
#[path = "wave_format_tests.rs"]
mod wave_format_tests;

#[cfg(test)]
#[path = "wave_review_tests.rs"]
mod wave_review_tests;

#[cfg(test)]
#[path = "tests_wave_pcm1.rs"]
mod tests_wave_pcm1;
