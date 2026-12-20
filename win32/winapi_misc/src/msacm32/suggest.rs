//! acmFormatSuggest (FMOD Ex, Crysis's fmodex.dll, imports it): the destination format a driver
//! would convert `pwfxSrc` to. As acmStreamOpen (msacm32.rs), only the drivers winapi has answer:
//! Wine's PCM converter and msadp32 (MS ADPCM decoding). A source only Wine's other drivers take
//! (IMA ADPCM, GSM, G.711, MP3) is ACMERR_NOTPOSSIBLE, registered as faked.
// provenance-default: wine-informed (the checks and the order of Wine's msacm32 format.c
// acmFormatSuggest, pcmconverter.c PCM_FormatSuggest and msadp32.c ADPCM_FormatSuggest)

use super::{ACMERR_NOTPOSSIBLE, MMSYSERR_INVALFLAG, MMSYSERR_INVALHANDLE, MMSYSERR_INVALPARAM};
use crate::msacm32_adpcm_wine::{self as adpcm, WAVE_FORMAT_ADPCM, WAVE_FORMAT_PCM, Wfx};
use runtime::Context;

const ACM_FORMATSUGGESTF_WFORMATTAG: u32 = 0x0001_0000;
const ACM_FORMATSUGGESTF_NCHANNELS: u32 = 0x0002_0000;
const ACM_FORMATSUGGESTF_NSAMPLESPERSEC: u32 = 0x0004_0000;
const ACM_FORMATSUGGESTF_WBITSPERSAMPLE: u32 = 0x0008_0000;
/// sizeof(PCMWAVEFORMAT): the PCM converter's format size.
const SIZEOF_PCMWAVEFORMAT: u32 = 16;
/// sizeof(ADPCMWAVEFORMAT) with its 7 standard coefficient pairs: msadp32's format size (Wine's
/// msadp32.c ADPCM_FormatTagDetails cbFormatSize).
const SIZEOF_ADPCM_FORMAT: u32 = 50;
/// The largest format of any driver: acmMetrics' ACM_METRIC_MAX_SIZE_FORMAT answer (msacm32.rs).
/// Wine's test_acmFormatSuggest: one byte less is MMSYSERR_INVALPARAM.
const MAX_SIZE_FORMAT: u32 = 64;

/// MMSYSERR_NODRIVER.
const MMSYSERR_NODRIVER: u32 = 6;
const WAVE_FORMAT_ALAW: u16 = 6;
const WAVE_FORMAT_MULAW: u16 = 7;
const WAVE_FORMAT_IMA_ADPCM: u16 = 0x11;
const WAVE_FORMAT_GSM610: u16 = 0x31;
const WAVE_FORMAT_MPEGLAYER3: u16 = 0x55;

/// Whether the PCM converter takes `w`: mono or stereo of 8, 16 or 24 bits. Windows' converter
/// takes any rate (Wine's test_acmFormatSuggest: a rate of 0xdeadbeef is suggested back, a
/// todo_wine; Wine's PCM_GetFormatIndex has a table of six rates).
fn pcm_ok(w: &Wfx) -> bool {
    w.tag == WAVE_FORMAT_PCM && matches!(w.channels, 1 | 2) && matches!(w.bits, 8 | 16 | 24)
}

/// The format size of a format tag's driver, for ACM_FORMATSUGGESTF_WFORMATTAG: those winapi has
/// (PCM, MS ADPCM) and those Windows and Wine have that it doesn't (sizeof IMAADPCMWAVEFORMAT,
/// WAVEFORMATEX, GSM610WAVEFORMAT, MPEGLAYER3WAVEFORMAT). None for a tag no driver knows.
fn format_size(tag: u16) -> Option<u32> {
    match tag {
        WAVE_FORMAT_PCM => Some(SIZEOF_PCMWAVEFORMAT),
        WAVE_FORMAT_ADPCM => Some(SIZEOF_ADPCM_FORMAT),
        WAVE_FORMAT_ALAW | WAVE_FORMAT_MULAW => Some(18),
        WAVE_FORMAT_IMA_ADPCM | WAVE_FORMAT_GSM610 => Some(20),
        WAVE_FORMAT_MPEGLAYER3 => Some(30),
        _ => None,
    }
}

/// A format Windows' and Wine's other drivers convert and winapi doesn't.
fn other_driver(tag: u16) -> bool {
    matches!(
        tag,
        WAVE_FORMAT_ALAW
            | WAVE_FORMAT_MULAW
            | WAVE_FORMAT_IMA_ADPCM
            | WAVE_FORMAT_GSM610
            | WAVE_FORMAT_MPEGLAYER3
    )
}

/// The PCMWAVEFORMAT fields of a suggestion, in the guest's layout.
fn pcm_bytes(w: &Wfx) -> Vec<u8> {
    let mut b = Vec::with_capacity(16);
    b.extend(w.tag.to_le_bytes());
    b.extend(w.channels.to_le_bytes());
    b.extend(w.rate.to_le_bytes());
    b.extend(w.avg.to_le_bytes());
    b.extend(w.align.to_le_bytes());
    b.extend(w.bits.to_le_bytes());
    b
}

/// The destination's fields a flag fixes, the source's otherwise, and the PCM block align and
/// rate recomputed (both drivers' FormatSuggest).
fn suggest_pcm(src: &Wfx, given: &Wfx, flags: u32, bits_default: u16) -> Wfx {
    let mut d = *given;
    if flags & ACM_FORMATSUGGESTF_NCHANNELS == 0 {
        d.channels = src.channels;
    }
    if flags & ACM_FORMATSUGGESTF_NSAMPLESPERSEC == 0 {
        d.rate = src.rate;
    }
    if flags & ACM_FORMATSUGGESTF_WBITSPERSAMPLE == 0 {
        d.bits = bits_default;
    }
    if flags & ACM_FORMATSUGGESTF_WFORMATTAG == 0 {
        d.tag = WAVE_FORMAT_PCM;
    }
    let align = u32::from(d.channels)
        .saturating_mul(u32::from(d.bits))
        .checked_div(8)
        .unwrap_or(0);
    d.align = u16::try_from(align).unwrap_or(0);
    d.avg = d.rate.saturating_mul(align);
    d.cb_size = 0;
    d
}

/// acmFormatSuggest: the first driver's suggestion for converting `pwfxSrc`, written to
/// `pwfxDst`; a valid PCM source without ACM_FORMATSUGGESTF_WFORMATTAG is its own suggestion.
// Wine: dlls/msacm32/format.c acmFormatSuggest (NULL formats MMSYSERR_INVALPARAM; flags beyond
// the four MMSYSERR_INVALFLAG; the PCM shortcut; a tag no driver has ACMERR_NOTPOSSIBLE;
// cbwfxDst under the largest format size MMSYSERR_INVALPARAM; then each driver's
// ACMDM_FORMAT_SUGGEST: pcmconverter.c PCM_FormatSuggest, msadp32.c ADPCM_FormatSuggest)
#[win32_derive::dllexport]
pub fn acmFormatSuggest(
    ctx: &mut Context,
    had: u32,
    pwfxSrc: u32,
    pwfxDst: u32,
    cbwfxDst: u32,
    fdwSuggest: u32,
) -> u32 {
    if pwfxSrc == 0 || pwfxDst == 0 {
        return MMSYSERR_INVALPARAM;
    }
    if fdwSuggest
        & !(ACM_FORMATSUGGESTF_NCHANNELS
            | ACM_FORMATSUGGESTF_NSAMPLESPERSEC
            | ACM_FORMATSUGGESTF_WBITSPERSAMPLE
            | ACM_FORMATSUGGESTF_WFORMATTAG)
        != 0
    {
        return MMSYSERR_INVALFLAG;
    }
    let Some(src) = super::read_wfx(ctx, pwfxSrc) else {
        crate::guest::bad_pointer("acmFormatSuggest", pwfxSrc);
        return MMSYSERR_INVALPARAM;
    };
    let Some(given) = super::read_wfx(ctx, pwfxDst) else {
        crate::guest::bad_pointer("acmFormatSuggest", pwfxDst);
        return MMSYSERR_INVALPARAM;
    };
    if had != 0 {
        // No driver handle is ever opened here (acmDriverOpen isn't offered).
        return MMSYSERR_INVALHANDLE;
    }
    let tag_given = fdwSuggest & ACM_FORMATSUGGESTF_WFORMATTAG != 0;
    let write = |ctx: &mut Context, w: &Wfx| {
        if crate::guest::write_bytes(&mut ctx.memory, pwfxDst, &pcm_bytes(w)) {
            0 // MMSYSERR_NOERROR
        } else {
            MMSYSERR_INVALPARAM
        }
    };
    if !tag_given && pcm_ok(&src) {
        return write(ctx, &src);
    }
    let largest = if tag_given {
        match format_size(given.tag) {
            Some(n) => n,
            // Wine: acmFormatTagDetailsW finds no driver for the tag: ACMERR_NOTPOSSIBLE.
            None => return ACMERR_NOTPOSSIBLE,
        }
    } else {
        MAX_SIZE_FORMAT
    };
    if cbwfxDst < largest {
        return MMSYSERR_INVALPARAM;
    }
    // The PCM converter: PCM to PCM.
    if pcm_ok(&src) {
        let d = suggest_pcm(&src, &given, fdwSuggest, src.bits);
        if pcm_ok(&d) {
            return write(ctx, &d);
        }
    }
    // msadp32: MS ADPCM to PCM (16 bits unless fixed). Its PCM-to-ADPCM direction needs an
    // encoder, which winapi doesn't have (acmStreamOpen refuses it too).
    // Wine: dlls/msadp32.acm/msadp32.c ADPCM_FormatSuggest checks only that the source and the
    // suggestion are formats the driver takes (ADPCM_GetFormatIndex), not that it could open a
    // stream between them: a pinned rate or channel count that differs from the source is
    // still suggested (acmStreamOpen refuses that pair later, as Wine's does).
    if src.tag == WAVE_FORMAT_ADPCM {
        let d = suggest_pcm(&src, &given, fdwSuggest, 16);
        if d.tag == WAVE_FORMAT_PCM && adpcm::known(&src) && adpcm::known(&d) {
            return write(ctx, &d);
        }
    }
    if src.tag == WAVE_FORMAT_PCM && tag_given && given.tag == WAVE_FORMAT_ADPCM {
        crate::faked::faked!(
            "msacm32",
            "acmFormatSuggest: PCM to MS ADPCM refused (msadp32's encoder isn't here)"
        );
    } else if other_driver(src.tag) || (tag_given && other_driver(given.tag)) {
        crate::faked::hit_dyn(
            "faked",
            "msacm32",
            &format!(
                "acmFormatSuggest: format {} -> {} refused (no driver here; Windows and Wine have G.711, IMA ADPCM, GSM and MP3)",
                src.tag,
                // Without ACM_FORMATSUGGESTF_WFORMATTAG, pwfxDst is output only.
                if tag_given {
                    given.tag.to_string()
                } else {
                    "any".to_string()
                }
            ),
        );
    }
    // Windows: no driver suggests anything, MMSYSERR_NODRIVER (Wine's test_acmFormatSuggest, a
    // todo_wine: Wine answers ACMERR_NOTPOSSIBLE).
    MMSYSERR_NODRIVER
}

#[cfg(test)]
#[path = "tests_suggest.rs"]
mod tests;
