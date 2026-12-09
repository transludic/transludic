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

use crate::{dllexport::win32flags, kernel32, stub, winmm::state};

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
    // CLOSE = 0x3BC,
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
fn thread_proc(
    ctx: &mut Context,
    stream: host::AudioStream,
    receiver: std::sync::mpsc::Receiver<u32>,
    notify: Notify,
    bits: u16,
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

    loop {
        while stream.queued_bytes() < 8 << 10 {
            // The device was reopened (a new sender): this stream is done. The wait hands the
            // turn over (crate::gil): holding it, the program could never write the block this
            // waits for.
            let Ok(addr) = crate::gil::blocking(|| receiver.recv()) else {
                return;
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
            if bits == 8 {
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
            let consumed = total_pending - queued_bytes;
            if consumed >= block.len {
                let QueuedBlock { addr, len } = *block;
                total_pending -= len;
                queued_blocks.pop_front();

                let ptr = crate::Ptr::<WAVEHDR>::new(addr);
                if let Some(mut header) = ptr.read(&ctx.memory) {
                    header.dwFlags.insert(WHDR::DONE);
                    let _ = ptr.write(&mut ctx.memory, header);
                }

                let hwo = 1u32; // (the only handle waveOutOpen gives)
                notify.send(ctx, hwo, MM_WOM::DONE as u32, addr);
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
    state().wave = Some(State { sender });

    let notify = Notify::from_open(fdwOpen, dwCallback, dwInstance);
    kernel32::lock().create_thread(ctx, "winmm thread".to_string(), false, move |ctx| {
        thread_proc(ctx, stream, receiver, notify, bits)
    });

    let hwo = 1;
    ctx.memory.write::<u32>(phwo, hwo);
    notify.send(ctx, hwo, MM_WOM::OPEN as u32, 0);
    MMSYSERR_NOERROR
}

#[win32_derive::dllexport(stub)]
pub fn waveOutReset(_ctx: &mut Context, _hwo: u32) -> u32 {
    stub!(MMSYSERR_NOERROR)
}

#[win32_derive::dllexport(stub)]
pub fn waveOutPause(_ctx: &mut Context, _hwo: u32) -> u32 {
    stub!(MMSYSERR_NOERROR)
}

#[win32_derive::dllexport(stub)]
pub fn waveOutRestart(_ctx: &mut Context, _hwo: u32) -> u32 {
    stub!(MMSYSERR_NOERROR)
}

#[win32_derive::dllexport(stub)]
pub fn waveOutSetVolume(_ctx: &mut Context, _hwo: u32, _dwVolume: u32) -> u32 {
    stub!(MMSYSERR_NOERROR)
}

#[win32_derive::dllexport(stub)]
pub fn waveOutClose(_ctx: &mut Context, _hwo: u32) -> u32 {
    stub!(MMSYSERR_NOERROR)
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
