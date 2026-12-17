//! acmFormatSuggest, ported from Wine's dlls/msacm32/tests/msacm.c test_acmFormatSuggest (the
//! todo_wine checks as Windows answers them), plus MS ADPCM decoding's suggestion (msadp32.c
//! ADPCM_FormatSuggest: same channels and rate, 16-bit PCM).

use super::*;

const SRC: u32 = 0x2000;
const DST: u32 = 0x2100;
const ALL: u32 = 0x000f_0000;

/// A WAVEFORMATEX (18 bytes) at `at`.
fn put(ctx: &mut Context, at: u32, tag: u16, ch: u16, rate: u32, avg: u32, align: u16, bits: u16) {
    let mut b = Vec::new();
    b.extend(tag.to_le_bytes());
    b.extend(ch.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend(avg.to_le_bytes());
    b.extend(align.to_le_bytes());
    b.extend(bits.to_le_bytes());
    b.extend(0u16.to_le_bytes());
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &b));
}

fn get(ctx: &Context, at: u32) -> [u8; 16] {
    ctx.memory.read(at)
}

#[test]
fn acm_format_suggest_wine_cases() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // A valid PCM format: suggested back unchanged.
    put(ctx, SRC, 1, 1, 8000, 16000, 2, 16);
    put(ctx, DST, 0, 0, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 16, 0), 0);
    assert_eq!(get(ctx, DST), get(ctx, SRC));
    // Every field fixed by the destination, which is the source: unchanged.
    put(ctx, DST, 1, 1, 8000, 16000, 2, 16);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 16, ALL), 0);
    assert_eq!(get(ctx, DST), get(ctx, SRC));
    // An invalid PCM rate (Windows; todo_wine): suggested back as PCM with that rate.
    put(ctx, SRC, 1, 1, 0xdead_beef, 16000, 2, 16);
    put(ctx, DST, 0, 0, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, 0), 0);
    assert_eq!(ctx.memory.read::<u16>(DST), 1);
    assert_eq!(ctx.memory.read::<u32>(DST + 4), 0xdead_beef);
    // A format no driver knows: under the largest format size MMSYSERR_INVALPARAM; else
    // MMSYSERR_NODRIVER (Windows; todo_wine).
    put(ctx, SRC, 0xbeef, 1, 8000, 16000, 2, 16);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 63, 0), 11);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, 0), 6);
    // A-law to IMA ADPCM: sizeof(IMAADPCMWAVEFORMAT) - 1 is MMSYSERR_INVALPARAM, then
    // MMSYSERR_NODRIVER (Windows; todo_wine).
    put(ctx, SRC, 6, 1, 8000, 8000, 1, 8);
    put(ctx, DST, 0x11, 0, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 19, 0x1_0000), 11);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 20, 0x1_0000), 6);
    // Invalid flags; NULL formats.
    put(ctx, SRC, 1, 1, 8000, 16000, 2, 16);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 18, 0xffff_ffff), 10);
    assert_eq!(acmFormatSuggest(ctx, 0, 0, DST, 18, 0), 11);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, 0, 18, 0), 11);
    assert_eq!(acmFormatSuggest(ctx, 0, 0, 0, 18, 0), 11);
}

/// MS ADPCM (the format msadp32 decodes, 22050 Hz stereo, 512-byte blocks) suggests 16-bit PCM
/// of its channels and rate; PCM to MS ADPCM, which needs the encoder, is refused as faked; an
/// MP3 source (Wine's winemp3 would decode it) likewise.
#[test]
fn acm_format_suggest_adpcm_and_refusals() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let mut adpcm = Vec::new();
    adpcm.extend(2u16.to_le_bytes()); // WAVE_FORMAT_ADPCM
    adpcm.extend(2u16.to_le_bytes());
    adpcm.extend(22050u32.to_le_bytes());
    adpcm.extend(22311u32.to_le_bytes());
    adpcm.extend(512u16.to_le_bytes());
    adpcm.extend(4u16.to_le_bytes());
    adpcm.extend(32u16.to_le_bytes()); // cbSize
    adpcm.extend(500u16.to_le_bytes()); // wSamplesPerBlock
    adpcm.extend(7u16.to_le_bytes()); // wNumCoef
    for (a, b) in [
        (256i16, 0i16),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ] {
        adpcm.extend(a.to_le_bytes());
        adpcm.extend(b.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, &adpcm));
    put(ctx, DST, 0, 0, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, 0), 0);
    let mut want = Vec::new();
    want.extend(1u16.to_le_bytes());
    want.extend(2u16.to_le_bytes());
    want.extend(22050u32.to_le_bytes());
    want.extend(88200u32.to_le_bytes());
    want.extend(4u16.to_le_bytes());
    want.extend(16u16.to_le_bytes());
    assert_eq!(get(ctx, DST).to_vec(), want);
    // PCM to MS ADPCM: no encoder.
    put(ctx, SRC, 1, 1, 22050, 44100, 2, 16);
    put(ctx, DST, 2, 0, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 50, 0x1_0000), 6);
    // MP3 to PCM.
    put(ctx, SRC, 0x55, 2, 44100, 16000, 1, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, 0), 6);
    // A driver handle: none is ever opened.
    assert_eq!(acmFormatSuggest(ctx, 0x1234, SRC, DST, 64, 0), 5);
    let snap = crate::faked::snapshot();
    assert!(
        snap.iter()
            .any(|(_, a, w, _)| *a == "msacm32" && w.contains("PCM to MS ADPCM"))
    );
    assert!(
        snap.iter()
            .any(|(_, a, w, _)| *a == "msacm32" && w.contains("format 85 -> "))
    );
}

/// MS ADPCM with the destination's rate or channel count pinned to another value. Wine:
/// dlls/msadp32.acm/msadp32.c ADPCM_FormatSuggest checks only that the source and the
/// suggestion are formats the driver takes (ADPCM_GetFormatIndex: PCM_Formats, or 16-bit PCM of
/// 1 or 2 channels), then returns MMSYSERR_NOERROR; it doesn't need a stream between them.
#[test]
fn acm_format_suggest_adpcm_pinned_fields() {
    const NCHANNELS: u32 = 0x2_0000;
    const NSAMPLESPERSEC: u32 = 0x4_0000;
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // ADPCM 22050 Hz stereo, 512-byte blocks (as above).
    let mut adpcm = Vec::new();
    for v in [2u16, 2] {
        adpcm.extend(v.to_le_bytes());
    }
    adpcm.extend(22050u32.to_le_bytes());
    adpcm.extend(22311u32.to_le_bytes());
    for v in [512u16, 4, 32, 500, 7] {
        adpcm.extend(v.to_le_bytes());
    }
    for (a, b) in [
        (256i16, 0i16),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ] {
        adpcm.extend(a.to_le_bytes());
        adpcm.extend(b.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, SRC, &adpcm));
    let pcm = |tag: u16, ch: u16, rate: u32, avg: u32, align: u16, bits: u16| {
        let mut w = Vec::new();
        for v in [tag, ch] {
            w.extend(v.to_le_bytes());
        }
        w.extend(rate.to_le_bytes());
        w.extend(avg.to_le_bytes());
        w.extend(align.to_le_bytes());
        w.extend(bits.to_le_bytes());
        w
    };
    // The rate pinned to 44100: 16-bit PCM, stereo, 44100 Hz.
    put(ctx, DST, 0, 0, 44100, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, NSAMPLESPERSEC), 0);
    assert_eq!(get(ctx, DST).to_vec(), pcm(1, 2, 44100, 176_400, 4, 16));
    // The channels pinned to 1: 16-bit PCM, mono, 22050 Hz.
    put(ctx, DST, 0, 1, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, NCHANNELS), 0);
    assert_eq!(get(ctx, DST).to_vec(), pcm(1, 1, 22050, 44100, 2, 16));
    // 3 channels: no format the driver takes (ADPCM_GetFormatIndex), so no driver suggests one.
    put(ctx, DST, 0, 3, 0, 0, 0, 0);
    assert_eq!(acmFormatSuggest(ctx, 0, SRC, DST, 64, NCHANNELS), 6);
}
