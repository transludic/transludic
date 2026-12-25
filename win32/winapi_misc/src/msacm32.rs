//! Audio Compression Manager. Games probe it to decide whether sound is available; acmMetrics
//! reports no installable codecs (PCM playback needs none). Streams (below) decode MS ADPCM
//! as Wine's msadp32.acm does and pass PCM through.

#![allow(non_snake_case)]

use runtime::Context;

mod driver;
pub use driver::*;
mod suggest;
pub use suggest::*;

const MMSYSERR_NOERROR: u32 = 0;
const MMSYSERR_NOTSUPPORTED: u32 = 8;

#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum ACM_METRIC {
    COUNT_DRIVERS = 1,
    COUNT_CODECS = 2,
    COUNT_CONVERTERS = 3,
    COUNT_FILTERS = 4,
    COUNT_DISABLED = 5,
    MAX_SIZE_FORMAT = 50,
    MAX_SIZE_FILTER = 51,
}

#[win32_derive::dllexport]
pub fn acmMetrics(
    ctx: &mut Context,
    _hao: u32,
    uMetric: Result<ACM_METRIC, u32>,
    pMetric: u32,
) -> u32 {
    let value = match uMetric {
        // The largest WAVEFORMATEX any driver might describe. Callers size a
        // format buffer with this, so it has to cover WAVEFORMATEX plus the
        // extra bytes a compressed format would carry.
        Ok(ACM_METRIC::MAX_SIZE_FORMAT) | Ok(ACM_METRIC::MAX_SIZE_FILTER) => 64,
        // No codecs: PCM needs no conversion.
        Ok(ACM_METRIC::COUNT_DRIVERS)
        | Ok(ACM_METRIC::COUNT_CODECS)
        | Ok(ACM_METRIC::COUNT_CONVERTERS)
        | Ok(ACM_METRIC::COUNT_FILTERS)
        | Ok(ACM_METRIC::COUNT_DISABLED) => 0,
        Err(metric) => {
            log::warn!("acmMetrics: unhandled metric {metric}");
            return MMSYSERR_NOTSUPPORTED;
        }
    };
    if pMetric != 0 {
        ctx.memory.write::<u32>(pMetric, value);
    }
    MMSYSERR_NOERROR
}

// --- Streams (acmStream*): MS ADPCM decoding, and PCM passed through unchanged ---------------
//
// Wine's msacm32 hands a stream to the first installed driver that takes both formats: its PCM
// converter (pcmconverter.c: channels, sample size and rate changes), msadp32.acm (MS ADPCM
// decoding), imaadp32.acm, the GSM, G.711 and MP3 codecs. Here: MS ADPCM decoding as
// msadp32's (msacm32_adpcm_wine.rs) and PCM to the same PCM format; every other pair is refused
// (ACMERR_NOTPOSSIBLE), registered as faked. Expected values: deusex-web
// tools/wineprobe/msacm32_stream.c under Wine 12.

use crate::msacm32_adpcm_wine as adpcm;
use std::collections::HashMap;
use std::sync::Mutex;

const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_INVALFLAG: u32 = 10;
const MMSYSERR_INVALPARAM: u32 = 11;
const ACMERR_NOTPOSSIBLE: u32 = 512;
const ACMERR_UNPREPARED: u32 = 514;
const ACM_STREAMOPENF_QUERY: u32 = 1;
const ACM_STREAMSIZEF_QUERYMASK: u32 = 0xf;
const STATUSF_DONE: u32 = 0x0001_0000;
const STATUSF_PREPARED: u32 = 0x0002_0000;
const STATUSF_INQUEUE: u32 = 0x0010_0000;
/// sizeof(ACMSTREAMHEADER) (32-bit).
const HEADER_SIZE: u32 = 84;

// ACMSTREAMHEADER, and the ACMDRVSTREAMHEADER fields its dwReservedDriver holds.
const H_CBSTRUCT: u32 = 0;
const H_STATUS: u32 = 4;
const H_PBSRC: u32 = 12;
const H_CBSRC: u32 = 16;
const H_CBSRCUSED: u32 = 20;
const H_PBDST: u32 = 28;
const H_CBDST: u32 = 32;
const H_CBDSTUSED: u32 = 36;
const H_FDWCONVERT: u32 = 44;
const H_NEXT: u32 = 48;
const H_FDWDRIVER: u32 = 52;
const H_DWDRIVER: u32 = 56;
const H_FDWPREPARED: u32 = 60;
const H_DWPREPARED: u32 = 64;
const H_PREPSRC: u32 = 68;
const H_PREPSRCLEN: u32 = 72;
const H_PREPDST: u32 = 76;
const H_PREPDSTLEN: u32 = 80;

#[derive(Clone, Copy)]
enum Codec {
    /// MS ADPCM to PCM (msadp32's decoder).
    Adpcm,
    /// PCM to the same PCM format.
    Copy,
}

#[derive(Clone, Copy)]
struct Stream {
    src: adpcm::Wfx,
    dst: adpcm::Wfx,
    codec: Codec,
}

struct Streams {
    next: u32,
    open: HashMap<u32, Stream>,
}

static STREAMS: Mutex<Option<Streams>> = Mutex::new(None);

fn streams<R>(f: impl FnOnce(&mut Streams) -> R) -> R {
    let mut g = STREAMS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(|| Streams {
        next: 0x00ac_0000,
        open: HashMap::new(),
    }))
}

fn stream(has: u32) -> Option<Stream> {
    streams(|s| s.open.get(&has).copied())
}

/// The WAVEFORMATEX at `p` (cbSize and wSamplesPerBlock only for a non-PCM format, which may
/// be a PCMWAVEFORMAT without them).
fn read_wfx(ctx: &Context, p: u32) -> Option<adpcm::Wfx> {
    let b: [u8; 20] = match crate::guest::bytes(&ctx.memory, p, 20) {
        Some(b) => b.try_into().ok()?,
        // A PCMWAVEFORMAT at the end of memory: 16 bytes, no cbSize.
        None => {
            let mut a = [0u8; 20];
            a[..16].copy_from_slice(crate::guest::bytes(&ctx.memory, p, 16)?);
            a
        }
    };
    let u16_at = |i: usize| match b.get(i..) {
        Some([x, y, ..]) => u16::from_le_bytes([*x, *y]),
        _ => 0,
    };
    let u32_at = |i: usize| match b.get(i..) {
        Some([w, x, y, z, ..]) => u32::from_le_bytes([*w, *x, *y, *z]),
        _ => 0,
    };
    let mut w = adpcm::Wfx {
        tag: u16_at(0),
        channels: u16_at(2),
        rate: u32_at(4),
        avg: u32_at(8),
        align: u16_at(12),
        bits: u16_at(14),
        cb_size: 0,
        samples_per_block: 0,
    };
    if w.tag != adpcm::WAVE_FORMAT_PCM {
        w.cb_size = u16_at(16);
        w.samples_per_block = u16_at(18);
    }
    Some(w)
}

/// acmStreamOpen: a stream for the first driver taking both formats; ACM_STREAMOPENF_QUERY
/// only asks (no handle, *phas left alone). On failure *phas is NULL.
// provenance: wine-informed dlls/msacm32/stream.c acmStreamOpen
// Wine: dlls/msacm32/stream.c acmStreamOpen
#[win32_derive::dllexport]
pub fn acmStreamOpen(
    ctx: &mut Context,
    phas: u32,
    had: u32,
    pwfxSrc: u32,
    pwfxDst: u32,
    pwfltr: u32,
    _dwCallback: u32,
    _dwInstance: u32,
    fdwOpen: u32,
) -> u32 {
    let phas = if fdwOpen & ACM_STREAMOPENF_QUERY != 0 {
        0
    } else {
        phas
    };
    let fail = |ctx: &mut Context, r: u32| {
        if phas != 0 {
            ctx.memory.write::<u32>(phas, 0);
        }
        r
    };
    let (Some(src), Some(dst)) = (read_wfx(ctx, pwfxSrc), read_wfx(ctx, pwfxDst)) else {
        return fail(ctx, MMSYSERR_INVALPARAM);
    };
    if pwfltr != 0 && src.tag != dst.tag {
        return MMSYSERR_INVALPARAM;
    }
    if had != 0 {
        // No driver handle was ever opened (acmDriverOpen isn't offered).
        return fail(ctx, MMSYSERR_INVALPARAM);
    }
    let codec = if adpcm::open(&src, &dst).is_ok() {
        Codec::Adpcm
    } else if src.tag == adpcm::WAVE_FORMAT_PCM
        && dst.tag == adpcm::WAVE_FORMAT_PCM
        && (src.channels, src.rate, src.bits, src.align)
            == (dst.channels, dst.rate, dst.bits, dst.align)
        && src.align.is_power_of_two()
    {
        Codec::Copy
    } else {
        // Wine's PCM converter, IMA ADPCM, GSM, G.711 and MP3 drivers would take some of these.
        let what = format!(
            "acmStreamOpen: format {} ({} ch, {} Hz, {} bits) -> {} ({} ch, {} Hz, {} bits) refused (no driver here)",
            src.tag, src.channels, src.rate, src.bits, dst.tag, dst.channels, dst.rate, dst.bits
        );
        crate::faked::hit_dyn("faked", "msacm32", &what);
        return fail(ctx, ACMERR_NOTPOSSIBLE);
    };
    if phas == 0 {
        return 0; // a query
    }
    let has = streams(|s| {
        s.next = s.next.wrapping_add(4);
        let h = s.next;
        s.open.insert(h, Stream { src, dst, codec });
        h
    });
    ctx.memory.write::<u32>(phas, has);
    0
}

/// acmStreamClose: the stream is gone.
// provenance: wine-informed dlls/msacm32/stream.c acmStreamClose
// Wine: dlls/msacm32/stream.c acmStreamClose
#[win32_derive::dllexport]
pub fn acmStreamClose(_ctx: &mut Context, has: u32, _fdwClose: u32) -> u32 {
    match streams(|s| s.open.remove(&has)) {
        Some(_) => 0,
        None => MMSYSERR_INVALHANDLE,
    }
}

/// acmStreamSize: the output length for an input length (ACM_STREAMSIZEF_SOURCE, 0) or the
/// input length for an output length (ACM_STREAMSIZEF_DESTINATION, 1). Flags outside the
/// query mask are MMSYSERR_INVALFLAG before *pdwOutputBytes is touched; after it is zeroed, a
/// mode that is neither is MMSYSERR_INVALFLAG too.
// provenance: wine-informed dlls/msacm32/stream.c acmStreamSize, dlls/msacm32/pcmconverter.c PCM_StreamSize
// Wine: dlls/msacm32/stream.c acmStreamSize
#[win32_derive::dllexport]
pub fn acmStreamSize(
    ctx: &mut Context,
    has: u32,
    cbInput: u32,
    pdwOutputBytes: u32,
    fdwSize: u32,
) -> u32 {
    let Some(st) = stream(has) else {
        return MMSYSERR_INVALHANDLE;
    };
    if fdwSize & !ACM_STREAMSIZEF_QUERYMASK != 0 {
        return MMSYSERR_INVALFLAG;
    }
    ctx.memory.write::<u32>(pdwOutputBytes, 0);
    let destination = match fdwSize & ACM_STREAMSIZEF_QUERYMASK {
        0 => false,
        1 => true,
        _ => return MMSYSERR_INVALFLAG,
    };
    let size = match st.codec {
        Codec::Adpcm => adpcm::stream_size(&st.src, &st.dst, destination, cbInput),
        // PCM_StreamSize with equal rates: the length rounded down to the block.
        Codec::Copy => Ok(cbInput & !(st.src.align as u32).wrapping_sub(1)),
    };
    match size {
        Ok(n) => {
            ctx.memory.write::<u32>(pdwOutputBytes, n);
            0
        }
        Err(e) => e,
    }
}

/// The header checks acmStreamConvert and acmStreamUnprepareHeader share: the stream, the
/// structure, and that it was prepared.
fn prepared_header(ctx: &Context, has: u32, pash: u32) -> Result<Stream, u32> {
    let st = stream(has).ok_or(MMSYSERR_INVALHANDLE)?;
    if pash == 0 || ctx.memory.read::<u32>(pash.wrapping_add(H_CBSTRUCT)) < HEADER_SIZE {
        return Err(MMSYSERR_INVALPARAM);
    }
    if ctx.memory.read::<u32>(pash.wrapping_add(H_STATUS)) & STATUSF_PREPARED == 0 {
        return Err(ACMERR_UNPREPARED);
    }
    Ok(st)
}

/// ACM_ValidatePointers: the buffers are the prepared ones, no longer than prepared.
fn pointers_unchanged(ctx: &Context, pash: u32) -> bool {
    let r = |o: u32| ctx.memory.read::<u32>(pash.wrapping_add(o));
    r(H_PREPSRC) == r(H_PBSRC)
        && r(H_PREPSRCLEN) >= r(H_CBSRC)
        && r(H_PREPDST) == r(H_PBDST)
        && r(H_PREPDSTLEN) >= r(H_CBDST)
}

/// acmStreamPrepareHeader: records the buffers (the header's driver part) and marks it
/// prepared. A source shorter than one block is ACMERR_NOTPOSSIBLE (MMSYSERR_INVALPARAM when
/// empty).
// provenance: wine-informed dlls/msacm32/stream.c acmStreamPrepareHeader
// Wine: dlls/msacm32/stream.c acmStreamPrepareHeader
#[win32_derive::dllexport]
pub fn acmStreamPrepareHeader(ctx: &mut Context, has: u32, pash: u32, fdwPrepare: u32) -> u32 {
    let Some(st) = stream(has) else {
        return MMSYSERR_INVALHANDLE;
    };
    if pash == 0 || ctx.memory.read::<u32>(pash.wrapping_add(H_CBSTRUCT)) < HEADER_SIZE {
        return MMSYSERR_INVALPARAM;
    }
    if fdwPrepare != 0 {
        return MMSYSERR_INVALFLAG;
    }
    let src_len = ctx.memory.read::<u32>(pash.wrapping_add(H_CBSRC));
    if src_len < st.src.align as u32 {
        return if src_len != 0 {
            ACMERR_NOTPOSSIBLE
        } else {
            MMSYSERR_INVALPARAM
        };
    }
    let status =
        (ctx.memory.read::<u32>(pash.wrapping_add(H_STATUS)) & !STATUSF_INQUEUE) | STATUSF_PREPARED;
    let (pb_src, pb_dst, cb_dst) = (
        ctx.memory.read::<u32>(pash.wrapping_add(H_PBSRC)),
        ctx.memory.read::<u32>(pash.wrapping_add(H_PBDST)),
        ctx.memory.read::<u32>(pash.wrapping_add(H_CBDST)),
    );
    for (o, v) in [
        (H_FDWCONVERT, fdwPrepare),
        (H_NEXT, 0),
        (H_FDWDRIVER, 0),
        (H_DWDRIVER, 0),
        (H_STATUS, status),
        (H_FDWPREPARED, status),
        (H_DWPREPARED, 0),
        (H_PREPSRC, pb_src),
        (H_PREPSRCLEN, src_len),
        (H_PREPDST, pb_dst),
        (H_PREPDSTLEN, cb_dst),
    ] {
        ctx.memory.write::<u32>(pash.wrapping_add(o), v);
    }
    0
}

/// acmStreamConvert: decodes (or copies) whole blocks of the source that fit the destination;
/// the lengths used go in the header and it is marked done.
// provenance: wine-informed dlls/msacm32/stream.c acmStreamConvert, dlls/msacm32/pcmconverter.c PCM_StreamConvert
// Wine: dlls/msacm32/stream.c acmStreamConvert
#[win32_derive::dllexport]
pub fn acmStreamConvert(ctx: &mut Context, has: u32, pash: u32, fdwConvert: u32) -> u32 {
    let st = match prepared_header(ctx, has, pash) {
        Ok(st) => st,
        Err(e) => return e,
    };
    ctx.memory.write::<u32>(pash.wrapping_add(H_CBSRCUSED), 0);
    ctx.memory.write::<u32>(pash.wrapping_add(H_CBDSTUSED), 0);
    if !pointers_unchanged(ctx, pash) {
        return MMSYSERR_INVALPARAM;
    }
    ctx.memory
        .write::<u32>(pash.wrapping_add(H_FDWCONVERT), fdwConvert);
    let r = |o: u32| ctx.memory.read::<u32>(pash.wrapping_add(o));
    let (pb_src, cb_src, pb_dst, cb_dst) = (r(H_PBSRC), r(H_CBSRC), r(H_PBDST), r(H_CBDST));
    let Some(src) = crate::guest::bytes(&ctx.memory, pb_src, cb_src as usize).map(<[u8]>::to_vec)
    else {
        crate::guest::bad_pointer("acmStreamConvert", pb_src);
        return MMSYSERR_INVALPARAM;
    };
    let (used_src, used_dst, mut out) = match st.codec {
        Codec::Adpcm => adpcm::decode(&st.src, &st.dst, &src, cb_dst),
        Codec::Copy => {
            let align = (st.src.align as u32).max(1);
            let blocks = cb_src
                .checked_div(align)
                .unwrap_or(0)
                .min(cb_dst.checked_div(align).unwrap_or(0));
            let n = blocks.saturating_mul(align);
            let out = src.get(..n as usize).unwrap_or(&[]).to_vec();
            (n, n, out)
        }
    };
    // A block's head samples alone can outgrow the destination (wSamplesPerBlock below 2: the
    // blocks were counted at wSamplesPerBlock samples each); Wine writes past the buffer, this
    // stops at its end.
    if out.len() > cb_dst as usize {
        crate::faked::faked!(kind: "differs", "msacm32", "acmStreamConvert: output past cbDstLength is cut (Wine writes past the buffer)");
        out.truncate(cb_dst as usize);
    }
    let used_dst = used_dst.min(cb_dst);
    if !crate::guest::write_bytes(&mut ctx.memory, pb_dst, &out) {
        crate::guest::bad_pointer("acmStreamConvert", pb_dst);
        return MMSYSERR_INVALPARAM;
    }
    ctx.memory
        .write::<u32>(pash.wrapping_add(H_CBSRCUSED), used_src);
    ctx.memory
        .write::<u32>(pash.wrapping_add(H_CBDSTUSED), used_dst);
    let status = ctx.memory.read::<u32>(pash.wrapping_add(H_STATUS)) | STATUSF_DONE;
    ctx.memory.write::<u32>(pash.wrapping_add(H_STATUS), status);
    0
}

/// acmStreamUnprepareHeader: clears the prepared (and queued) state; the flags argument is
/// stored, not checked, as Wine's.
// provenance: wine-informed dlls/msacm32/stream.c acmStreamUnprepareHeader
// Wine: dlls/msacm32/stream.c acmStreamUnprepareHeader
#[win32_derive::dllexport]
pub fn acmStreamUnprepareHeader(ctx: &mut Context, has: u32, pash: u32, fdwUnprepare: u32) -> u32 {
    if let Err(e) = prepared_header(ctx, has, pash) {
        return e;
    }
    if !pointers_unchanged(ctx, pash) {
        return MMSYSERR_INVALPARAM;
    }
    ctx.memory
        .write::<u32>(pash.wrapping_add(H_FDWCONVERT), fdwUnprepare);
    let status =
        ctx.memory.read::<u32>(pash.wrapping_add(H_STATUS)) & !(STATUSF_INQUEUE | STATUSF_PREPARED);
    ctx.memory.write::<u32>(pash.wrapping_add(H_STATUS), status);
    0
}

#[cfg(test)]
#[path = "msacm32_tests.rs"]
mod stream_tests;

#[cfg(test)]
#[path = "msacm32_retro_tests.rs"]
mod retro_tests;
