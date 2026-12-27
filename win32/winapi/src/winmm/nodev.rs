//! The winmm device classes there is no device of here: wave input, mixers and MIDI (out and
//! in). Each call answers as Wine 12 does on a machine without such a device: no devices, opens
//! refused, handles invalid, and the wave mapper's input caps. The error-text calls are here too.
//!
//! The expected values of the tests (nodev_tests below) come from deusex-web's
//! tools/wineprobe/winmm_nodev.c, run under Wine 12 with an audio driver that enumerates nothing.
//! Divergences, each reported through faked!: no wave input device or MIDI device (a machine
//! may have them), and no mixer although there is a wave output device (Wine gives each wave
//! device a mixer).

use runtime::Context;

use super::errtext_wine;

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_BADDEVICEID: u32 = 2;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_NOTSUPPORTED: u32 = 8;
const MMSYSERR_BADERRNUM: u32 = 9;
const MMSYSERR_INVALFLAG: u32 = 10;
const MMSYSERR_INVALPARAM: u32 = 11;
const WAVERR_STILLPLAYING: u32 = 33;
const WAVERR_UNPREPARED: u32 = 34;

const WAVE_FORMAT_QUERY: u32 = 1;
const WHDR_PREPARED: u32 = 2;
const WHDR_INQUEUE: u32 = 0x10;
const WAVEHDR_SIZE: u32 = 32;
const CALLBACK_TYPEMASK: u32 = 0x0007_0000;
const CALLBACK_WINDOW: u32 = 0x0001_0000;
const CALLBACK_THREAD: u32 = 0x0002_0000;
const CALLBACK_FUNCTION: u32 = 0x0003_0000;
const CALLBACK_EVENT: u32 = 0x0005_0000;

// provenance: wine-informed dlls/winmm/winmm.c WINMM_CheckCallback
/// The callback check of the open calls: a window callback must be a window; a mixer takes no
/// function (MMSYSERR_INVALFLAG), thread or event (MMSYSERR_NOTSUPPORTED) callback.
// Wine: dlls/winmm/winmm.c WINMM_CheckCallback
fn check_callback(ctx: &mut Context, callback: u32, flags: u32, mixer: bool) -> u32 {
    match flags & CALLBACK_TYPEMASK {
        CALLBACK_WINDOW
            if callback != 0
                && !crate::user32::IsWindow(ctx, crate::user32::HWND::from_raw(callback)) =>
        {
            MMSYSERR_INVALPARAM
        }
        CALLBACK_FUNCTION if mixer => MMSYSERR_INVALFLAG,
        CALLBACK_THREAD | CALLBACK_EVENT if mixer => MMSYSERR_NOTSUPPORTED,
        _ => MMSYSERR_NOERROR,
    }
}

/// WAVE_MAPPER, as a UINT or its 16-bit form.
fn is_mapper(id: u32) -> bool {
    id == u32::MAX || id == 0xffff
}

/// `bytes`' first `size` bytes to `addr`; false if the guest memory isn't there.
fn write_upto(ctx: &mut Context, call: &str, addr: u32, bytes: &[u8], size: u32) -> bool {
    let n = bytes.len().min(usize::try_from(size).unwrap_or(usize::MAX));
    let ok = bytes
        .get(..n)
        .is_some_and(|b| crate::guest::write_bytes(&mut ctx.memory, addr, b));
    if !ok {
        crate::guest::bad_pointer(call, addr);
    }
    ok
}

/// A header's dwFlags (WAVEHDR and MIDIHDR both have it at 16).
fn header_flags(ctx: &Context, hdr: u32) -> Option<u32> {
    crate::Ptr::<u32>::new(hdr.checked_add(16)?).read(&ctx.memory)
}

// ---- wave input ----

// provenance: wine-informed dlls/winmm/waveform.c waveInGetNumDevs
/// waveInGetNumDevs: no wave input device.
// Wine: dlls/winmm/waveform.c waveInGetNumDevs (the capture endpoints mmdevapi lists)
#[win32_derive::dllexport(nolock)]
pub fn waveInGetNumDevs(_ctx: &mut Context) -> u32 {
    crate::faked::faked!("winmm", "no wave input (capture) device");
    0
}

/// The wave mapper's input caps (WAVEINCAPS): wMid/wPid 0xff, driver 1.1, every format, two
/// channels, Wine's mapper name; `wide` for the W layout.
// provenance: wine-informed dlls/winmm/waveform.c waveInGetDevCapsW
// Wine: dlls/winmm/waveform.c waveInGetDevCapsW (mapper_caps; the name is IDS_MAPPER_NAME in
// winmm.rc: errtext_wine::MAPPER_NAME)
fn mapper_in_caps(wide: bool) -> Vec<u8> {
    let name = errtext_wine::MAPPER_NAME;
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
    v.extend_from_slice(&u32::MAX.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&0u16.to_le_bytes());
    v
}

fn wave_in_caps(ctx: &mut Context, call: &str, id: u32, caps: u32, size: u32, wide: bool) -> u32 {
    if caps == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if !is_mapper(id) {
        // No device, and no open wave input handle to take caps from.
        return MMSYSERR_BADDEVICEID;
    }
    // The A call converts the W caps and copies min(size, sizeof(WAVEINCAPSA)).
    write_upto(ctx, call, caps, &mapper_in_caps(wide), size);
    MMSYSERR_NOERROR
}

// provenance: wine-informed dlls/winmm/waveform.c waveInGetDevCapsA
/// waveInGetDevCapsA: NULL caps MMSYSERR_INVALPARAM; the mapper's caps (up to `uSize` bytes);
/// any other id MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/waveform.c waveInGetDevCapsA -> waveInGetDevCapsW
#[win32_derive::dllexport(nolock)]
pub fn waveInGetDevCapsA(ctx: &mut Context, uDeviceID: u32, pwic: u32, cbwic: u32) -> u32 {
    wave_in_caps(ctx, "waveInGetDevCapsA", uDeviceID, pwic, cbwic, false)
}

// provenance: wine-informed dlls/winmm/waveform.c waveInGetDevCapsW
/// waveInGetDevCapsW: as waveInGetDevCapsA, the name in UTF-16.
// Wine: dlls/winmm/waveform.c waveInGetDevCapsW
#[win32_derive::dllexport(nolock)]
pub fn waveInGetDevCapsW(ctx: &mut Context, uDeviceID: u32, pwic: u32, cbwic: u32) -> u32 {
    wave_in_caps(ctx, "waveInGetDevCapsW", uDeviceID, pwic, cbwic, true)
}

// provenance: wine-informed dlls/winmm/waveform.c waveInOpen
/// waveInOpen: no handle pointer (unless querying) MMSYSERR_INVALPARAM, a bad callback as
/// WINMM_CheckCallback; then no device to open: MMSYSERR_BADDEVICEID, the handle left as it was.
// Wine: dlls/winmm/waveform.c waveInOpen (WIDM_OPEN on the devices thread finds no device)
#[win32_derive::dllexport(nolock)]
pub fn waveInOpen(
    ctx: &mut Context,
    phwi: u32,
    _uDeviceID: u32,
    _pwfx: u32,
    dwCallback: u32,
    _dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    if phwi == 0 && fdwOpen & WAVE_FORMAT_QUERY == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let r = check_callback(ctx, dwCallback, fdwOpen, false);
    if r != MMSYSERR_NOERROR {
        return r;
    }
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/waveform.c waveInClose
/// waveInClose: no wave input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c waveInClose (WINMM_ValidateAndLock fails)
#[win32_derive::dllexport(nolock)]
pub fn waveInClose(_ctx: &mut Context, _hwi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c waveInPrepareHeader
/// waveInPrepareHeader: no header or a short size MMSYSERR_INVALPARAM; already prepared 0; else
/// the handle is checked: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c waveInPrepareHeader -> WINMM_PrepareHeader
#[win32_derive::dllexport(nolock)]
pub fn waveInPrepareHeader(ctx: &mut Context, _hwi: u32, pwh: u32, cbwh: u32) -> u32 {
    if pwh == 0 || cbwh < WAVEHDR_SIZE {
        return MMSYSERR_INVALPARAM;
    }
    match header_flags(ctx, pwh) {
        Some(f) if f & WHDR_PREPARED != 0 => MMSYSERR_NOERROR,
        Some(_) => MMSYSERR_INVALHANDLE,
        None => {
            crate::guest::bad_pointer("waveInPrepareHeader", pwh);
            MMSYSERR_INVALPARAM
        }
    }
}

// provenance: wine-informed dlls/winmm/waveform.c waveInUnprepareHeader
/// waveInUnprepareHeader: no header or a short size MMSYSERR_INVALPARAM; queued
/// WAVERR_STILLPLAYING; not prepared 0; else MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c waveInUnprepareHeader -> WINMM_UnprepareHeader
#[win32_derive::dllexport(nolock)]
pub fn waveInUnprepareHeader(ctx: &mut Context, _hwi: u32, pwh: u32, cbwh: u32) -> u32 {
    if pwh == 0 || cbwh < WAVEHDR_SIZE {
        return MMSYSERR_INVALPARAM;
    }
    match header_flags(ctx, pwh) {
        Some(f) if f & WHDR_INQUEUE != 0 => WAVERR_STILLPLAYING,
        Some(f) if f & WHDR_PREPARED == 0 => MMSYSERR_NOERROR,
        Some(_) => MMSYSERR_INVALHANDLE,
        None => {
            crate::guest::bad_pointer("waveInUnprepareHeader", pwh);
            MMSYSERR_INVALPARAM
        }
    }
}

// provenance: wine-informed dlls/winmm/waveform.c waveInAddBuffer
/// waveInAddBuffer: no header or a short size MMSYSERR_INVALPARAM; not prepared
/// WAVERR_UNPREPARED; else MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c waveInAddBuffer
#[win32_derive::dllexport(nolock)]
pub fn waveInAddBuffer(ctx: &mut Context, _hwi: u32, pwh: u32, cbwh: u32) -> u32 {
    if pwh == 0 || cbwh < WAVEHDR_SIZE {
        return MMSYSERR_INVALPARAM;
    }
    match header_flags(ctx, pwh) {
        Some(f) if f & WHDR_PREPARED == 0 => WAVERR_UNPREPARED,
        Some(_) => MMSYSERR_INVALHANDLE,
        None => {
            crate::guest::bad_pointer("waveInAddBuffer", pwh);
            MMSYSERR_INVALPARAM
        }
    }
}

// provenance: wine-informed dlls/winmm/waveform.c waveInReset, WINMM_Reset
/// waveInReset: MMSYSERR_INVALHANDLE (no wave input handle exists).
// Wine: dlls/winmm/waveform.c waveInReset -> WINMM_Reset (WINMM_ValidateAndLock fails)
#[win32_derive::dllexport(nolock)]
pub fn waveInReset(_ctx: &mut Context, _hwi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c waveInStart
/// waveInStart: MMSYSERR_INVALHANDLE (no wave input handle exists).
// Wine: dlls/winmm/waveform.c waveInStart
#[win32_derive::dllexport(nolock)]
pub fn waveInStart(_ctx: &mut Context, _hwi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c waveInStop
/// waveInStop: MMSYSERR_INVALHANDLE (no wave input handle exists).
// Wine: dlls/winmm/waveform.c waveInStop
#[win32_derive::dllexport(nolock)]
pub fn waveInStop(_ctx: &mut Context, _hwi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c waveInMessage, WINMM_QueryInstanceIDSize, WINMM_QueryInstanceID
/// waveInMessage: DRV_QUERYMAPPABLE 0; the mapper's preferred and voice-communication device
/// (-1: there is none; status 0), NULL pointers MMSYSERR_INVALPARAM; a device's instance id or
/// interface: no device (MMSYSERR_INVALHANDLE, MMSYSERR_BADDEVICEID); any other message
/// MMSYSERR_NOTSUPPORTED.
// Wine: dlls/winmm/waveform.c waveInMessage (DRVM_MAPPER_PREFERRED_GET: -1 with no capture device;
// CONSOLEVOICECOM_GET: g_in_voicecom_id, -1 then; QUERYFUNCTIONINSTANCEID*: WINMM_QueryInstanceID*,
// device >= count MMSYSERR_INVALHANDLE; QUERYDEVICEINTERFACE*: get_device_interface, no device)
#[win32_derive::dllexport(nolock)]
pub fn waveInMessage(ctx: &mut Context, _hwi: u32, uMsg: u32, dw1: u32, dw2: u32) -> u32 {
    const DRV_RESERVED: u32 = 0x800;
    const DRVM_MAPPER: u32 = 0x2000;
    match uMsg {
        m if m == DRV_RESERVED + 5 => MMSYSERR_NOERROR,
        m if m == DRVM_MAPPER + 21 || m == DRVM_MAPPER + 23 => {
            if dw1 == 0 || dw2 == 0 {
                return MMSYSERR_INVALPARAM;
            }
            if !crate::guest::write_bytes(&mut ctx.memory, dw1, &u32::MAX.to_le_bytes())
                || !crate::guest::write_bytes(&mut ctx.memory, dw2, &0u32.to_le_bytes())
            {
                crate::guest::bad_pointer("waveInMessage", dw1);
                return MMSYSERR_INVALPARAM;
            }
            MMSYSERR_NOERROR
        }
        m if m == DRV_RESERVED + 17 || m == DRV_RESERVED + 18 => MMSYSERR_INVALHANDLE,
        m if m == DRV_RESERVED + 12 || m == DRV_RESERVED + 13 => MMSYSERR_BADDEVICEID,
        _ => MMSYSERR_NOTSUPPORTED,
    }
}

// provenance: wine-informed dlls/winmm/waveform.c waveOutGetErrorTextA; dlls/winmm/winmm.c midiOutGetErrorTextA
/// The A error-text calls: NULL text MMSYSERR_INVALPARAM, no room 0, a code without a text
/// MMSYSERR_BADERRNUM; else the text, cut to `size` - 1 characters and terminated.
// Wine: dlls/winmm/waveform.c waveOutGetErrorTextA (-> W: LoadStringW into uSize WCHARs, then
// WideCharToMultiByte); winmm.c midiOutGetErrorTextA likewise
fn error_text(
    ctx: &mut Context,
    call: &str,
    code: u32,
    out: u32,
    size: u32,
    range: (u32, u32),
) -> u32 {
    if out == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if size == 0 {
        return MMSYSERR_NOERROR;
    }
    let Some(t) = errtext_wine::text(code, range.0, range.1) else {
        return MMSYSERR_BADERRNUM;
    };
    let keep = t.len().min(
        usize::try_from(size)
            .unwrap_or(usize::MAX)
            .saturating_sub(1),
    );
    let mut bytes = t.as_bytes().get(..keep).unwrap_or_default().to_vec();
    bytes.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, out, &bytes) {
        crate::guest::bad_pointer(call, out);
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_NOERROR
}

/// The W error-text calls: NULL text MMSYSERR_INVALPARAM, no room 0, a code without a text
/// MMSYSERR_BADERRNUM; else the UTF-16 text, cut to `size` - 1 units and NUL-terminated.
// Wine: dlls/winmm/waveform.c waveOutGetErrorTextW; dlls/winmm/winmm.c midiOutGetErrorTextW
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetErrorTextW
fn error_text_w(
    ctx: &mut Context,
    call: &str,
    code: u32,
    out: u32,
    size: u32,
    range: (u32, u32),
) -> u32 {
    if out == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if size == 0 {
        return MMSYSERR_NOERROR;
    }
    let Some(t) = errtext_wine::text(code, range.0, range.1) else {
        return MMSYSERR_BADERRNUM;
    };
    let max_units = usize::try_from(size)
        .unwrap_or(usize::MAX)
        .saturating_sub(1);
    let mut bytes = Vec::with_capacity(t.len().min(max_units).saturating_add(1).saturating_mul(2));
    for u in t.encode_utf16().take(max_units) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    if !crate::guest::write_bytes(&mut ctx.memory, out, &bytes) {
        crate::guest::bad_pointer(call, out);
        return MMSYSERR_INVALPARAM;
    }
    MMSYSERR_NOERROR
}

// provenance: wine-informed dlls/winmm/waveform.c waveOutGetErrorTextA
/// waveInGetErrorTextA: the text of an MMSYSERR or WAVERR code (waveOutGetErrorTextA's).
// Wine: dlls/winmm/winmm.spec waveInGetErrorTextA = waveOutGetErrorTextA
#[win32_derive::dllexport(nolock)]
pub fn waveInGetErrorTextA(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text(
        ctx,
        "waveInGetErrorTextA",
        mmrError,
        pszText,
        cchText,
        (32, 35),
    )
}

/// waveInGetErrorTextW: UTF-16 text of an MMSYSERR or WAVERR code.
// Wine: dlls/winmm/winmm.spec waveInGetErrorTextW = waveOutGetErrorTextW
// provenance: wine-informed dlls/winmm/winmm.spec waveInGetErrorTextW
#[win32_derive::dllexport]
pub fn waveInGetErrorTextW(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text_w(
        ctx,
        "waveInGetErrorTextW",
        mmrError,
        pszText,
        cchText,
        (32, 35),
    )
}

// provenance: wine-informed dlls/winmm/waveform.c waveOutGetErrorTextA
/// waveOutGetErrorTextA: the text of an MMSYSERR or WAVERR code.
// Wine: dlls/winmm/waveform.c waveOutGetErrorTextA
#[win32_derive::dllexport(nolock)]
pub fn waveOutGetErrorTextA(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text(
        ctx,
        "waveOutGetErrorTextA",
        mmrError,
        pszText,
        cchText,
        (32, 35),
    )
}

/// waveOutGetErrorTextW: UTF-16 text of an MMSYSERR or WAVERR code.
// Wine: dlls/winmm/waveform.c waveOutGetErrorTextW
// provenance: wine-informed dlls/winmm/waveform.c waveOutGetErrorTextW
#[win32_derive::dllexport]
pub fn waveOutGetErrorTextW(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text_w(
        ctx,
        "waveOutGetErrorTextW",
        mmrError,
        pszText,
        cchText,
        (32, 35),
    )
}

// ---- mixers ----

// provenance: wine-informed dlls/winmm/waveform.c mixerGetNumDevs
/// mixerGetNumDevs: none (Wine has one per wave device, so one for the output device here).
// Wine: dlls/winmm/waveform.c mixerGetNumDevs (g_outmmdevices_count + g_inmmdevices_count)
#[win32_derive::dllexport(nolock)]
pub fn mixerGetNumDevs(_ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        "winmm",
        "no mixer device (Wine gives the wave output device one: master volume and mute)"
    );
    0
}

// provenance: wine-informed dlls/winmm/waveform.c mixerGetDevCapsA
/// mixerGetDevCapsA: NULL caps MMSYSERR_INVALPARAM; no mixer: MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/waveform.c mixerGetDevCapsA -> mixerGetDevCapsW (with sizeof(MIXERCAPSW))
#[win32_derive::dllexport(nolock)]
pub fn mixerGetDevCapsA(_ctx: &mut Context, _uMxId: u32, pmxcaps: u32, _cbmxcaps: u32) -> u32 {
    if pmxcaps == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerGetDevCapsA: no mixer device, so no caps: the program finds no volume control of the sound card's"
    );
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/waveform.c mixerGetDevCapsW
/// mixerGetDevCapsW: NULL caps MMSYSERR_INVALPARAM, a zero size 0 (before the id is looked
/// at); no mixer: MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/waveform.c mixerGetDevCapsW
#[win32_derive::dllexport(nolock)]
pub fn mixerGetDevCapsW(_ctx: &mut Context, _uMxId: u32, pmxcaps: u32, cbmxcaps: u32) -> u32 {
    if pmxcaps == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if cbmxcaps == 0 {
        return MMSYSERR_NOERROR;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerGetDevCapsW: no mixer device, so no caps: the program finds no volume control of the sound card's"
    );
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/waveform.c mixerOpen
/// mixerOpen: no handle pointer MMSYSERR_INVALPARAM, a bad callback as WINMM_CheckCallback (a
/// mixer's); no mixer: MMSYSERR_BADDEVICEID, the handle left as it was.
// Wine: dlls/winmm/waveform.c mixerOpen (uDeviceID >= the mixer count: MMSYSERR_BADDEVICEID)
#[win32_derive::dllexport(nolock)]
pub fn mixerOpen(
    ctx: &mut Context,
    phmx: u32,
    _uMxId: u32,
    dwCallback: u32,
    _dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    if phmx == 0 {
        return MMSYSERR_INVALPARAM;
    }
    let r = check_callback(ctx, dwCallback, fdwOpen, true);
    if r != MMSYSERR_NOERROR {
        return r;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerOpen: no mixer device to open: the program's own volume and mute settings of the sound card do nothing"
    );
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/waveform.c mixerClose
/// mixerClose: 0 for any handle.
// Wine: dlls/winmm/waveform.c mixerClose (returns MMSYSERR_NOERROR)
#[win32_derive::dllexport(nolock)]
pub fn mixerClose(_ctx: &mut Context, _hmx: u32) -> u32 {
    MMSYSERR_NOERROR
}

/// A struct's cbStruct (its first DWORD), if readable.
fn cb_struct(ctx: &Context, addr: u32) -> Option<u32> {
    if addr == 0 {
        return None;
    }
    crate::Ptr::<u32>::new(addr).read(&ctx.memory)
}

// provenance: wine-informed dlls/winmm/waveform.c mixerGetLineInfoA, mixerGetLineInfoW
/// mixerGetLineInfoA: no MIXERLINEA (or another cbStruct) MMSYSERR_INVALPARAM, an unknown query
/// or flag MMSYSERR_INVALFLAG; no mixer to name: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c mixerGetLineInfoA (cbStruct == sizeof(MIXERLINEA), 168; query
// COMPONENTTYPE/DESTINATION/LINEID/SOURCE/TARGETTYPE) -> mixerGetLineInfoW (other flag bits
// MMSYSERR_INVALFLAG; WINMM_GetMixerMMDevice finds none: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn mixerGetLineInfoA(ctx: &mut Context, _hmxobj: u32, pmxl: u32, fdwInfo: u32) -> u32 {
    if cb_struct(ctx, pmxl) != Some(168) {
        return MMSYSERR_INVALPARAM;
    }
    if fdwInfo & 0xf > 4 || fdwInfo & !0x8000_0007 != 0 {
        return MMSYSERR_INVALFLAG;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerGetLineInfoA: no mixer device, so no audio line: the program can't find the master, wave or CD volume"
    );
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c mixerGetLineControlsA, mixerGetLineControlsW
/// mixerGetLineControlsA: no MIXERLINECONTROLSA (or another cbStruct or cbmxctrl)
/// MMSYSERR_INVALPARAM, an unknown flag MMSYSERR_INVALFLAG; no mixer: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c mixerGetLineControlsA (cbStruct 24, cbmxctrl sizeof(MIXERCONTROLA)
// 148) -> mixerGetLineControlsW (flags beyond ALL/ONEBYID/ONEBYTYPE/OBJECTF_HMIXER:
// MMSYSERR_INVALFLAG; no mixer: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn mixerGetLineControlsA(ctx: &mut Context, _hmxobj: u32, pmxlc: u32, fdwControls: u32) -> u32 {
    let Some([cb, _, _, _, cbmxctrl]) = (pmxlc != 0)
        .then(|| crate::Ptr::<[u32; 5]>::new(pmxlc).read(&ctx.memory))
        .flatten()
    else {
        return MMSYSERR_INVALPARAM;
    };
    if cb != 24 || cbmxctrl != 148 {
        return MMSYSERR_INVALPARAM;
    }
    if fdwControls & !0x8000_0003 != 0 {
        return MMSYSERR_INVALFLAG;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerGetLineControlsA: no mixer device, so no controls of a line: the program can't find a volume or mute control"
    );
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/waveform.c mixerGetControlDetailsA, mixerGetControlDetailsW
/// mixerGetControlDetailsA: no MIXERCONTROLDETAILS (or another cbStruct) MMSYSERR_INVALPARAM;
/// a query other than VALUE or LISTTEXT MMSYSERR_NOTSUPPORTED; VALUE without details
/// MMSYSERR_INVALPARAM; no mixer: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c mixerGetControlDetailsA (cbStruct 24) -> mixerGetControlDetailsW
// (NULL paDetails MMSYSERR_INVALPARAM) -> WINMM_GetControlDetails (no mixer: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn mixerGetControlDetailsA(
    ctx: &mut Context,
    _hmxobj: u32,
    pmxcd: u32,
    fdwDetails: u32,
) -> u32 {
    let Some([cb, _, _, _, _, details]) = (pmxcd != 0)
        .then(|| crate::Ptr::<[u32; 6]>::new(pmxcd).read(&ctx.memory))
        .flatten()
    else {
        return MMSYSERR_INVALPARAM;
    };
    if cb != 24 {
        return MMSYSERR_INVALPARAM;
    }
    match fdwDetails & 0xf {
        0 if details == 0 => MMSYSERR_INVALPARAM,
        0 | 1 => {
            crate::faked::faked!(
                kind: "ignores-fails",
                "winmm",
                "mixerGetControlDetailsA: no mixer device: the program can't read a volume or mute"
            );
            MMSYSERR_INVALHANDLE
        }
        _ => MMSYSERR_NOTSUPPORTED,
    }
}

// provenance: wine-informed dlls/winmm/waveform.c mixerSetControlDetails
/// mixerSetControlDetails: a CUSTOM query MMSYSERR_NOTSUPPORTED, no details
/// MMSYSERR_INVALPARAM; no mixer: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/waveform.c mixerSetControlDetails -> WINMM_SetControlDetails
#[win32_derive::dllexport(nolock)]
pub fn mixerSetControlDetails(
    _ctx: &mut Context,
    _hmxobj: u32,
    pmxcd: u32,
    fdwDetails: u32,
) -> u32 {
    if fdwDetails & 0xf == 1 {
        return MMSYSERR_NOTSUPPORTED;
    }
    if pmxcd == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "mixerSetControlDetails: no mixer device: the volume or mute the program sets isn't applied"
    );
    MMSYSERR_INVALHANDLE
}

// ---- MIDI ----

// provenance: wine-informed dlls/winmm/winmm.c midiOutGetNumDevs
/// midiOutGetNumDevs: no MIDI output device.
// Wine: dlls/winmm/winmm.c midiOutGetNumDevs (MMDRV_GetNum: the MIDI drivers' devices)
#[win32_derive::dllexport(nolock)]
pub fn midiOutGetNumDevs(_ctx: &mut Context) -> u32 {
    crate::faked::faked!("winmm", "no MIDI output device (no synthesizer)");
    0
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutGetDevCapsA
/// midiOutGetDevCapsA: NULL caps MMSYSERR_INVALPARAM; no device (the mapper either):
/// MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/winmm.c midiOutGetDevCapsA -> midiOutGetDevCapsW (MMDRV_Get finds none)
#[win32_derive::dllexport(nolock)]
pub fn midiOutGetDevCapsA(_ctx: &mut Context, _uDeviceID: u32, pmoc: u32, _cbmoc: u32) -> u32 {
    if pmoc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiOutGetDevCapsA: no MIDI output device, so no caps: the program's MIDI music isn't played"
    );
    MMSYSERR_BADDEVICEID
}

/// midiOutGetDevCapsW: NULL caps MMSYSERR_INVALPARAM; no device: MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/winmm.c midiOutGetDevCapsW
// provenance: wine-informed dlls/winmm/winmm.c midiOutGetDevCapsW
#[win32_derive::dllexport]
pub fn midiOutGetDevCapsW(_ctx: &mut Context, _uDeviceID: u32, pmoc: u32, _cbmoc: u32) -> u32 {
    if pmoc == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiOutGetDevCapsW: no MIDI output device, so no caps: the program's MIDI music isn't played"
    );
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutOpen
/// midiOutOpen: the handle zeroed first; a bad callback as WINMM_CheckCallback; then no device:
/// MMSYSERR_BADDEVICEID, the MIDI mapper included. Wine 12 answers the mapper with
/// MIDIERR_INVALIDSETUP (its midimap without snd-seq), which its own test marks todo_wine
/// against Windows' MMSYSERR_BADDEVICEID: Windows' answer is given here.
// Wine: dlls/winmm/winmm.c midiOutOpen (*lphMidiOut = 0; MMDRV_Open: a device id past the
// count MMSYSERR_BADDEVICEID); dlls/winmm/tests/midi.c test_midi_outfns (no MIDI out device:
// "todo_wine_if (rc == MIDIERR_INVALIDSETUP)", ok(rc == MMSYSERR_BADDEVICEID))
#[win32_derive::dllexport(nolock)]
pub fn midiOutOpen(
    ctx: &mut Context,
    phmo: u32,
    uDeviceID: u32,
    dwCallback: u32,
    _dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    if phmo != 0 && !crate::guest::write_bytes(&mut ctx.memory, phmo, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("midiOutOpen", phmo);
        return MMSYSERR_INVALPARAM;
    }
    let r = check_callback(ctx, dwCallback, fdwOpen, false);
    if r != MMSYSERR_NOERROR {
        return r;
    }
    if is_mapper(uDeviceID) {
        crate::faked::faked!(
            kind: "differs",
            "winmm",
            "midiOutOpen(MIDI_MAPPER) with no MIDI device: MMSYSERR_BADDEVICEID as Windows (Wine 12: MIDIERR_INVALIDSETUP, todo_wine in its test)"
        );
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiOutOpen: no MIDI output device to open: the program's MIDI music isn't played"
    );
    MMSYSERR_BADDEVICEID
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutClose
/// midiOutClose: no MIDI handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiOutClose (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutClose(_ctx: &mut Context, _hmo: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutShortMsg
/// midiOutShortMsg: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiOutShortMsg (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutShortMsg(_ctx: &mut Context, _hmo: u32, _dwMsg: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutLongMsg
/// midiOutLongMsg: MMSYSERR_INVALHANDLE (the handle is checked before the header).
// Wine: dlls/winmm/winmm.c midiOutLongMsg (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutLongMsg(_ctx: &mut Context, _hmo: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutPrepareHeader
/// midiOutPrepareHeader: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiOutPrepareHeader (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutPrepareHeader(_ctx: &mut Context, _hmo: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutUnprepareHeader
/// midiOutUnprepareHeader: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiOutUnprepareHeader (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutUnprepareHeader(_ctx: &mut Context, _hmo: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutReset
/// midiOutReset: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiOutReset (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiOutReset(_ctx: &mut Context, _hmo: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiInClose
/// midiInClose: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInClose (MMDRV_Get finds no such handle: MMSYSERR_INVALHANDLE)
#[win32_derive::dllexport(nolock)]
pub fn midiInClose(_ctx: &mut Context, _hmi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

// provenance: wine-informed dlls/winmm/winmm.c midiOutGetErrorTextA
/// midiOutGetErrorTextA: the text of an MMSYSERR or MIDIERR code.
// Wine: dlls/winmm/winmm.c midiOutGetErrorTextA
#[win32_derive::dllexport(nolock)]
pub fn midiOutGetErrorTextA(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text(
        ctx,
        "midiOutGetErrorTextA",
        mmrError,
        pszText,
        cchText,
        (64, 71),
    )
}

// provenance: wine-informed dlls/winmm/winmm.c midiInGetNumDevs
/// midiInGetNumDevs: no MIDI input device.
// Wine: dlls/winmm/winmm.c midiInGetNumDevs
#[win32_derive::dllexport(nolock)]
pub fn midiInGetNumDevs(_ctx: &mut Context) -> u32 {
    crate::faked::faked!("winmm", "no MIDI input device");
    0
}

// provenance: wine-informed dlls/winmm/winmm.c midiInOpen
/// midiInOpen: the handle zeroed first; a bad callback as WINMM_CheckCallback; no device:
/// MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/winmm.c midiInOpen
#[win32_derive::dllexport(nolock)]
pub fn midiInOpen(
    ctx: &mut Context,
    phmi: u32,
    _uDeviceID: u32,
    dwCallback: u32,
    _dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    if phmi != 0 && !crate::guest::write_bytes(&mut ctx.memory, phmi, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("midiInOpen", phmi);
        return MMSYSERR_INVALPARAM;
    }
    let r = check_callback(ctx, dwCallback, fdwOpen, false);
    if r != MMSYSERR_NOERROR {
        return r;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiInOpen: no MIDI input device to open: the program gets no notes from a keyboard"
    );
    MMSYSERR_BADDEVICEID
}

/// midiInGetDevCapsA: NULL caps MMSYSERR_INVALPARAM; no MIDI input device: MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/winmm.c midiInGetDevCapsA -> midiInGetDevCapsW
// provenance: wine-informed dlls/winmm/winmm.c midiInGetDevCapsA
#[win32_derive::dllexport]
pub fn midiInGetDevCapsA(_ctx: &mut Context, _uDeviceID: u32, pmic: u32, _cbmic: u32) -> u32 {
    if pmic == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiInGetDevCapsA: no MIDI input device, so no caps"
    );
    MMSYSERR_BADDEVICEID
}

/// midiInGetDevCapsW: NULL caps MMSYSERR_INVALPARAM; no MIDI input device: MMSYSERR_BADDEVICEID.
// Wine: dlls/winmm/winmm.c midiInGetDevCapsW
// provenance: wine-informed dlls/winmm/winmm.c midiInGetDevCapsW
#[win32_derive::dllexport]
pub fn midiInGetDevCapsW(_ctx: &mut Context, _uDeviceID: u32, pmic: u32, _cbmic: u32) -> u32 {
    if pmic == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiInGetDevCapsW: no MIDI input device, so no caps"
    );
    MMSYSERR_BADDEVICEID
}

/// midiInStart: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInStart
// provenance: wine-informed dlls/winmm/winmm.c midiInStart
#[win32_derive::dllexport]
pub fn midiInStart(_ctx: &mut Context, _hmi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInStop: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInStop
// provenance: wine-informed dlls/winmm/winmm.c midiInStop
#[win32_derive::dllexport]
pub fn midiInStop(_ctx: &mut Context, _hmi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInReset: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInReset
// provenance: wine-informed dlls/winmm/winmm.c midiInReset
#[win32_derive::dllexport]
pub fn midiInReset(_ctx: &mut Context, _hmi: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInPrepareHeader: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInPrepareHeader
// provenance: wine-informed dlls/winmm/winmm.c midiInPrepareHeader
#[win32_derive::dllexport]
pub fn midiInPrepareHeader(_ctx: &mut Context, _hmi: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInUnprepareHeader: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInUnprepareHeader
// provenance: wine-informed dlls/winmm/winmm.c midiInUnprepareHeader
#[win32_derive::dllexport]
pub fn midiInUnprepareHeader(_ctx: &mut Context, _hmi: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInAddBuffer: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInAddBuffer
// provenance: wine-informed dlls/winmm/winmm.c midiInAddBuffer
#[win32_derive::dllexport]
pub fn midiInAddBuffer(_ctx: &mut Context, _hmi: u32, _pmh: u32, _cbmh: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiInGetID: NULL output pointer MMSYSERR_INVALPARAM; else MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInGetID
// provenance: wine-informed dlls/winmm/winmm.c midiInGetID
#[win32_derive::dllexport]
pub fn midiInGetID(_ctx: &mut Context, _hmi: u32, puDeviceID: u32) -> u32 {
    if puDeviceID == 0 {
        return MMSYSERR_INVALPARAM;
    }
    crate::faked::faked!(
        kind: "ignores-fails",
        "winmm",
        "midiInGetID: no MIDI input device, so no open handle to name one"
    );
    MMSYSERR_INVALHANDLE
}

/// midiInMessage: no MIDI input handle exists: MMSYSERR_INVALHANDLE.
// Wine: dlls/winmm/winmm.c midiInMessage
// provenance: wine-informed dlls/winmm/winmm.c midiInMessage
#[win32_derive::dllexport]
pub fn midiInMessage(_ctx: &mut Context, _hmi: u32, _uMsg: u32, _dw1: u32, _dw2: u32) -> u32 {
    MMSYSERR_INVALHANDLE
}

/// midiOutGetErrorTextW: UTF-16 text of an MMSYSERR or MIDIERR code.
// Wine: dlls/winmm/winmm.c midiOutGetErrorTextW
// provenance: wine-informed dlls/winmm/winmm.c midiOutGetErrorTextW
#[win32_derive::dllexport]
pub fn midiOutGetErrorTextW(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text_w(
        ctx,
        "midiOutGetErrorTextW",
        mmrError,
        pszText,
        cchText,
        (64, 71),
    )
}

/// midiInGetErrorTextA: ANSI text of an MMSYSERR or MIDIERR code.
// Wine: dlls/winmm/winmm.spec midiInGetErrorTextA = midiOutGetErrorTextA
// provenance: wine-informed dlls/winmm/winmm.spec midiInGetErrorTextA
#[win32_derive::dllexport]
pub fn midiInGetErrorTextA(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text(
        ctx,
        "midiInGetErrorTextA",
        mmrError,
        pszText,
        cchText,
        (64, 71),
    )
}

/// midiInGetErrorTextW: UTF-16 text of an MMSYSERR or MIDIERR code.
// Wine: dlls/winmm/winmm.spec midiInGetErrorTextW = midiOutGetErrorTextW
// provenance: wine-informed dlls/winmm/winmm.spec midiInGetErrorTextW
#[win32_derive::dllexport]
pub fn midiInGetErrorTextW(ctx: &mut Context, mmrError: u32, pszText: u32, cchText: u32) -> u32 {
    error_text_w(
        ctx,
        "midiInGetErrorTextW",
        mmrError,
        pszText,
        cchText,
        (64, 71),
    )
}

#[cfg(test)]
#[path = "nodev_tests.rs"]
mod nodev_tests;
