// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// waveOutGetDevCapsA restates Wine's test data (found by the provenance review, issue 628 follow-
// up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/winmm/waveform.c:
//   Copyright 1993      Martin Ayotte
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::collections::VecDeque;

use runtime::Context;
use zerocopy::FromBytes;

use crate::{dllexport::win32flags, kernel32, winmm::state};

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_BADDEVICEID: u32 = 2;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALPARAM: u32 = 11;
const WAVERR_BADFORMAT: u32 = 32;
const WAVE_MAPPER: u32 = 0xffff_ffff;
const WAVE_FORMAT_QUERY: u32 = 0x1;
const WAVE_FORMAT_PCM: u16 = 1;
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
    reset: std::sync::Arc<(std::sync::atomic::AtomicU32, std::sync::atomic::AtomicU32)>,
    /// waveOutClose: set before WOM_CLOSE, so the mixer thread reports no block after it.
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// waveOutPause/waveOutRestart: while set, the mixer thread plays no more blocks.
    paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

// provenance: wine-informed dlls/winmm/waveform.c waveOutGetID, waveOutClose, waveOutReset/WINMM_Reset, waveOutSetVolume (LGPL-2.1-or-later)
/// The one handle waveOutOpen gives.
const HWO: u32 = 1;

/// Whether `hwo` is the open device's handle (Wine: WINMM_GetDeviceFromHWAVE and
/// WINMM_ValidateAndLock: else MMSYSERR_INVALHANDLE).
// provenance: wine-informed dlls/winmm/waveform.c open_device
fn open_device(hwo: u32) -> bool {
    hwo == HWO && state().wave.is_some()
}

#[win32_derive::dllexport]
pub fn waveOutGetNumDevs(_ctx: &mut Context) -> u32 {
    1
}

#[repr(C)]
#[derive(Debug, zerocopy::Immutable, zerocopy::IntoBytes)]
pub struct WAVEOUTCAPS {
    pub wMid: u16,
    pub wPid: u16,
    pub vDriverVersion: u32,
    // TODO: TCHAR, could this be unicode based on cbwoc param?
    pub szPname: [u8; 32],
    pub dwFormats: u32,
    pub wChannels: u16,
    pub wReserved1: u16,
    pub dwSupport: u32,
}

enum WAVE_FORMAT {
    _4M16 = 0x0000_0400,
}

// provenance: wine-data dlls/winmm/waveform.c waveOutGetDevCapsW (lines 2456-2498) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
// Wine: dlls/winmm/waveform.c waveOutGetDevCapsA/W: a NULL caps pointer is MMSYSERR_INVALPARAM,
// WAVE_MAPPER (-1) the mapper's caps, a device past the last MMSYSERR_BADDEVICEID; the caps are
// copied up to the caller's size (shorter is allowed: min(uSize, sizeof)).
#[win32_derive::dllexport]
pub fn waveOutGetDevCapsA(ctx: &mut Context, uDeviceID: u32, pwoc: u32, cbwoc: u32) -> u32 {
    if pwoc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let caps = if uDeviceID == u32::MAX {
        // The mapper (WAVE_MAPPER), as Wine's mapper_caps.
        let mut name = [0u8; 32];
        name[..22].copy_from_slice(b"Microsoft Sound Mapper");
        WAVEOUTCAPS {
            wMid: 0xff,
            wPid: 0xff,
            vDriverVersion: 0x0001_0001,
            szPname: name,
            dwFormats: 0xffff_ffff,
            wChannels: 2,
            wReserved1: 0,
            dwSupport: 0x4 | 0x8 | 0x20, // WAVECAPS_VOLUME, LRVOLUME, SAMPLEACCURATE
        }
    } else if uDeviceID >= 1 {
        return MMSYSERR_BADDEVICEID;
    } else {
        WAVEOUTCAPS {
            wMid: 0,
            wPid: 0,
            vDriverVersion: 1,
            szPname: [0; 32],
            dwFormats: WAVE_FORMAT::_4M16 as u32,
            wChannels: 1, // mono
            wReserved1: 0,
            dwSupport: 0, // no features
        }
    };
    let bytes = zerocopy::IntoBytes::as_bytes(&caps);
    let n = (cbwoc as usize).min(bytes.len());
    // (An unwritable buffer: Windows faults, Wine's memcpy too; nothing is written here.)
    crate::guest::write_bytes(&mut ctx.memory, pwoc, bytes.get(..n).unwrap_or_default());
    MMSYSERR_NOERROR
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
                crate::kernel32::SetEvent(ctx, crate::handle::HANDLE::from_raw(h));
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
// provenance: wine-informed dlls/winmm/waveform.c thread_proc
fn thread_proc(
    ctx: &mut Context,
    stream: host::AudioStream,
    receiver: std::sync::mpsc::Receiver<u32>,
    notify: Notify,
    bits: u16,
    shared: Shared,
) {
    // We need to notify when a queued block is done, but SDL doesn't make that easy.
    // We keep track of how much data we have passed to SDL, then compare it against
    // how much data SDL says is yet to be processed, and use the difference to decide
    // whether a given block has been fully processed.
    // total_pending is the total number of bytes that have been submitted to SDL,
    // and is the sum of the lengths of all queued blocks.
    let mut total_pending = 0u32;
    struct QueuedBlock {
        addr: u32,
        len: u32,
    }
    let mut queued_blocks: VecDeque<QueuedBlock> = VecDeque::new();
    let done = |ctx: &mut Context, addr: u32| block_done(ctx, &notify, &shared.closed, addr);

    loop {
        // waveOutClose: the device is stopped; nothing more is played or reported.
        if shared.closed.load(std::sync::atomic::Ordering::Acquire) {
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
            while let Ok(addr) = receiver.try_recv() {
                queued_blocks.push_back(QueuedBlock { addr, len: 0 });
            }
            for block in std::mem::take(&mut queued_blocks) {
                done(ctx, block.addr);
            }
            total_pending = stream.queued_bytes() as u32;
            did.store(want, std::sync::atomic::Ordering::Release);
        }
        // waveOutPause: no block is played (or done) until waveOutRestart.
        if shared.paused.load(std::sync::atomic::Ordering::Acquire) {
            crate::gil::sleep(20);
            continue;
        }
        while stream.queued_bytes() < 8 << 10 {
            // The device was closed or reopened (the sender gone): this stream is done. The
            // wait hands the turn over (crate::gil): holding it, the program could never write
            // the block this waits for. It wakes every 50 ms to see to a waveOutReset.
            let addr = match crate::gil::blocking(|| {
                receiver.recv_timeout(std::time::Duration::from_millis(50))
            }) {
                Ok(addr) => addr,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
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
            let volume = shared.volume.load(std::sync::atomic::Ordering::Relaxed);
            if volume != u32::MAX {
                // waveOutSetVolume's volume, as Wine sets the stream's channel volumes (left
                // the low word, right the high, each of 0xffff).
                let mut samples: Vec<u8> = if bits == 8 {
                    buf.iter()
                        .flat_map(|&b| {
                            ((i16::from(b ^ 0x80) as i8 as i16).wrapping_shl(8)).to_le_bytes()
                        })
                        .collect()
                } else {
                    buf.to_vec()
                };
                scale(&mut samples, volume, shared.channels);
                stream.put_data(&samples);
            } else if bits == 8 {
                // Unsigned 8-bit samples as the signed 16-bit ones the stream takes (Wine's
                // mapper converts too: msacm32's PCM converter, cvtU8S16 in pcmconverter.c).
                let wide: Vec<u8> = buf
                    .iter()
                    .flat_map(|&b| {
                        (i16::from(b ^ 0x80) as i8 as i16)
                            .wrapping_shl(8)
                            .to_le_bytes()
                    })
                    .collect();
                stream.put_data(&wide);
            } else {
                stream.put_data(buf);
            }
            total_pending = total_pending.wrapping_add(block_len);
            queued_blocks.push_back(QueuedBlock {
                addr,
                len: block_len,
            });
        }

        if let Some(block) = queued_blocks.front() {
            let queued_bytes = stream.queued_bytes() as u32;
            let consumed = total_pending.saturating_sub(queued_bytes);
            if consumed >= block.len {
                let QueuedBlock { addr, len } = *block;
                total_pending = total_pending.saturating_sub(len);
                queued_blocks.pop_front();
                done(ctx, addr);
            }
        }

        // (With the turn handed over, as Sleep does.)
        crate::gil::sleep(50);
    }
}

/// waveOutOpen on the one output device (0 or WAVE_MAPPER): 8- and 16-bit PCM (8-bit converted,
/// as Wine's mapper does), with Wine's checks: a handle pointer unless only querying, a format,
/// a window callback that is a window, a nonzero rate; other formats are WAVERR_BADFORMAT.
/// Every callback kind gets WOM_OPEN, then WOM_DONE per buffer.
// Wine: dlls/winmm/waveform.c waveOutOpen, WOD_Open, WINMM_OpenDevice;
// dlls/winmm/winmm.c WINMM_CheckCallback
#[win32_derive::dllexport]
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
    if fmt.wFormatTag != WAVE_FORMAT_PCM {
        // Wine's mapper finds an ACM codec for some (ADPCM...); there are none here.
        crate::faked::faked!("winmm", "waveOutOpen: a non-PCM format: WAVERR_BADFORMAT");
        return fail(ctx, WAVERR_BADFORMAT);
    }
    if fmt.nSamplesPerSec == 0 {
        return fail(ctx, MMSYSERR_INVALPARAM);
    }
    // Wine rounds the sample size up to whole bytes ("Fixing bad wBitsPerSample").
    let bits = fmt.wBitsPerSample.div_ceil(8).saturating_mul(8);
    if !(bits == 8 || bits == 16) || !(1..=2).contains(&fmt.nChannels) {
        crate::faked::faked!(
            "winmm",
            "waveOutOpen: PCM other than 8/16-bit mono/stereo: WAVERR_BADFORMAT"
        );
        return fail(ctx, WAVERR_BADFORMAT);
    }
    if query {
        return MMSYSERR_NOERROR;
    }

    let stream = host::host().create_audio_stream(host::AudioSpec {
        channels: fmt.nChannels as u32,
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
        channels: fmt.nChannels,
    };
    // A device opened again without waveOutClose: the old mixer thread stops (its sender goes
    // too, but a paused thread doesn't wait on it).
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
    });

    kernel32::lock().create_thread(ctx, "winmm thread".to_string(), false, move |ctx| {
        thread_proc(ctx, stream, receiver, notify, bits, shared)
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
#[win32_derive::dllexport]
pub fn waveOutReset(_ctx: &mut Context, hwo: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let Some((reset, paused)) = state().wave.as_ref().map(|w| (w.reset.clone(), w.paused.clone())) else {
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
        if reset.1.load(std::sync::atomic::Ordering::Acquire) == want {
            return MMSYSERR_NOERROR;
        }
        crate::gil::sleep(10);
    }
    log::warn!("waveOutReset: the mixer thread didn't answer within 1 s");
    MMSYSERR_NOERROR
}

/// waveOutPause: playback stops where it is (blocks written meanwhile wait, not done) until
/// waveOutRestart; MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutPause -> WINMM_Pause (the stream stopped, device->stopped)
// provenance: wine-informed dlls/winmm/waveform.c waveOutPause
#[win32_derive::dllexport]
pub fn waveOutPause(_ctx: &mut Context, hwo: u32) -> u32 {
    set_paused(hwo, true)
}

/// waveOutRestart: playback goes on after waveOutPause (nothing happens if it wasn't paused);
/// MMSYSERR_INVALHANDLE unless `hwo` is the open device.
// Wine: dlls/winmm/waveform.c waveOutRestart -> WINMM_Restart (the stream started if stopped)
// provenance: wine-informed dlls/winmm/waveform.c waveOutRestart
#[win32_derive::dllexport]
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
    });
    paused
}

fn set_paused(hwo: u32, paused: bool) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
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
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn waveOutClose(ctx: &mut Context, hwo: u32) -> u32 {
    if !open_device(hwo) {
        return MMSYSERR_INVALHANDLE;
    }
    let Some(wave) = state().wave.take() else {
        return MMSYSERR_INVALHANDLE;
    };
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
#[win32_derive::dllexport]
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
// provenance: wine-informed dlls/winmm/waveform.c block_done
fn block_done(
    ctx: &mut Context,
    notify: &Notify,
    closed: &std::sync::atomic::AtomicBool,
    addr: u32,
) {
    if closed.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let ptr = crate::Ptr::<WAVEHDR>::new(addr);
    if let Some(mut header) = ptr.read(&ctx.memory) {
        header.dwFlags.insert(WHDR::DONE);
        header.dwFlags.remove(WHDR::INQUEUE);
        let _ = ptr.write(&mut ctx.memory, header);
    }
    notify.send(ctx, HWO, MM_WOM::DONE as u32, addr);
}

/// What waveOutOpen shares with its mixer thread.
struct Shared {
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    volume: std::sync::Arc<std::sync::atomic::AtomicU32>,
    reset: std::sync::Arc<(std::sync::atomic::AtomicU32, std::sync::atomic::AtomicU32)>,
    channels: u16,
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

#[win32_derive::dllexport]
pub fn waveOutPrepareHeader(ctx: &mut Context, _hwo: u32, pwh: u32, cbwh: u32) -> u32 {
    // Wine: dlls/winmm/waveform.c waveOutPrepareHeader ("if(!header || uSize < sizeof(WAVEHDR))")
    if pwh == 0 || cbwh < std::mem::size_of::<WAVEHDR>() as u32 {
        return MMSYSERR_INVALPARAM;
    }
    // Wine updates header->dwFlags (a bad pointer faults: guest::bad_pointer,
    // MMSYSERR_INVALPARAM). A WAVEHDR needn't be aligned: copied, not referenced.
    let ptr = crate::Ptr::<WAVEHDR>::new(pwh);
    let Some(mut header) = ptr.read(&ctx.memory) else {
        crate::guest::bad_pointer("waveOutPrepareHeader", pwh);
        return MMSYSERR_INVALPARAM;
    };
    header.dwFlags.remove(WHDR::DONE);
    let _ = ptr.write(&mut ctx.memory, header);
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport]
pub fn waveOutUnprepareHeader(_ctx: &mut Context, _hwo: u32, _pwh: u32, _cbwh: u32) -> u32 {
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport]
pub fn waveOutWrite(_ctx: &mut Context, _hwo: u32, pwh: u32, cbwh: u32) -> u32 {
    // Wine: dlls/winmm/waveform.c waveOutWrite/WOD_PushData (MMSYSERR_INVALHANDLE without an
    // open device); the header size as waveOutPrepareHeader checks it.
    if pwh == 0 || cbwh < std::mem::size_of::<WAVEHDR>() as u32 {
        return MMSYSERR_INVALPARAM;
    }
    // The mixer thread reads the header later: a bad pointer fails here (Wine faults reading
    // it: guest::bad_pointer, MMSYSERR_INVALPARAM).
    if !crate::Ptr::<WAVEHDR>::new(pwh).valid(&_ctx.memory) {
        crate::guest::bad_pointer("waveOutWrite", pwh);
        return MMSYSERR_INVALPARAM;
    }
    let mut state = state();
    let Some(wave) = state.wave.as_mut() else {
        return MMSYSERR_INVALHANDLE;
    };
    if wave.sender.send(pwh).is_err() {
        return MMSYSERR_INVALHANDLE;
    }
    MMSYSERR_NOERROR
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
            put(&mut ctx, 1, 2, 44100, 24);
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
            assert_eq!(waveOutWrite(&mut ctx, 1, 0x3000, 4), MMSYSERR_INVALPARAM);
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
        include_str!("../jksw_wine_probe.txt")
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

    /// A block finishing after waveOutClose is not reported: its header stays as it was.
    #[test]
    fn no_block_done_after_close() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        let hdr = 0x2000u32;
        let flags_at = hdr + 16; // WAVEHDR's dwFlags
        ctx.memory.write::<u32>(flags_at, 0x12); // WHDR_PREPARED | WHDR_INQUEUE
        let closed = std::sync::atomic::AtomicBool::new(true);
        block_done(ctx, &Notify::None, &closed, hdr);
        assert_eq!(ctx.memory.read::<u32>(flags_at), 0x12);
        closed.store(false, std::sync::atomic::Ordering::Release);
        block_done(ctx, &Notify::None, &closed, hdr);
        assert_eq!(
            ctx.memory.read::<u32>(flags_at),
            0x03,
            "WHDR_DONE, not INQUEUE"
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
