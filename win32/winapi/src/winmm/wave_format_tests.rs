// SPDX-License-Identifier: Apache-2.0
//! waveOutOpen's format verdicts, ported from Wine 12's dlls/winmm/tests/wave.c (test_format and
//! validate_fmt, which records Windows' results), and the sample conversion to 16-bit.
// provenance-file: wine-data dlls/winmm/tests/wave.c

use super::wave_format::{Extensible, Layout, Sample, classify};
use super::*;
use crate::test_util::context;

const FMT: u32 = 0x3000;
const PHWO: u32 = 0x3100;
const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXT: u16 = 0xfffe;
const DIRECT: u32 = 0x8;

/// KSDATAFORMAT_SUBTYPE_PCM (tag 1) or _IEEE_FLOAT (tag 3) and friends.
fn subtype(tag: u32) -> [u8; 16] {
    let mut g = [
        0, 0, 0, 0, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
    ];
    g[..4].copy_from_slice(&tag.to_le_bytes());
    g
}

/// A format as the test builds one: block align and byte rate from channels and bits.
fn fmt(tag: u16, channels: u16, rate: u32, bits: u16) -> WAVEFORMATEX {
    let align = channels * bits / 8;
    WAVEFORMATEX {
        wFormatTag: tag,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(align),
        nBlockAlign: align,
        wBitsPerSample: bits,
        cbSize: if tag == EXT { 22 } else { 0 },
    }
}

fn ext(sub: u32, valid: u16, mask: u32) -> Extensible {
    Extensible {
        valid_bits: valid,
        channel_mask: mask,
        sub_format: subtype(sub),
    }
}

/// Plain formats: 8/16/24/32-bit PCM and 32-bit float play; 64-bit float, A-law and more than
/// two channels don't.
#[test]
fn plain_formats() {
    let ok = |f: WAVEFORMATEX| classify(&f, None, false);
    assert_eq!(
        ok(fmt(PCM, 2, 44100, 16)).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 2 })
    );
    assert_eq!(
        ok(fmt(PCM, 1, 22050, 8)).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 1 })
    );
    assert_eq!(
        ok(fmt(PCM, 2, 48000, 24)).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 3 })
    );
    assert_eq!(
        ok(fmt(PCM, 2, 48000, 32)).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 4 })
    );
    assert_eq!(
        ok(fmt(FLOAT, 2, 48000, 32)).map(|l| l.sample),
        Ok(Sample::Float)
    );
    assert_eq!(ok(fmt(FLOAT, 2, 48000, 64)), Err(WAVERR_BADFORMAT));
    assert_eq!(ok(fmt(6, 1, 8000, 8)), Err(WAVERR_BADFORMAT)); // A-law: no decoder (faked)
    assert_eq!(ok(fmt(PCM, 6, 48000, 16)), Err(WAVERR_BADFORMAT));
    // PCM of a container size no device takes: INVALPARAM when WAVE_FORMAT_DIRECT.
    assert_eq!(
        classify(&fmt(PCM, 2, 48000, 40), None, true),
        Err(MMSYSERR_INVALPARAM)
    );
    assert_eq!(
        classify(&fmt(PCM, 2, 48000, 40), None, false),
        Err(WAVERR_BADFORMAT)
    );
}

/// WAVEFORMATEXTENSIBLE: the subformat decides; any channel count; 24 valid bits in 32; a wrong
/// byte rate is INVALPARAM when direct; a short cbSize or mismatched valid bits are BADFORMAT.
#[test]
fn extensible_formats() {
    let pcm16 = fmt(EXT, 2, 48000, 16);
    let l = classify(&pcm16, Some(&ext(1, 16, 3)), false);
    assert_eq!(
        l,
        Ok(Layout {
            sample: Sample::Pcm { bytes: 2 },
            channels: 2
        })
    );
    assert_eq!(
        classify(&fmt(EXT, 8, 48000, 16), Some(&ext(1, 16, 0x63f)), false)
            .map(|l| l.out_channels()),
        Ok(2)
    );
    assert!(classify(&fmt(EXT, 2, 48000, 32), Some(&ext(1, 24, 3)), false).is_ok());
    assert!(classify(&fmt(EXT, 2, 48000, 32), Some(&ext(1, 32, 3)), false).is_ok());
    assert!(classify(&fmt(EXT, 2, 48000, 24), Some(&ext(1, 24, 3)), false).is_ok());
    assert!(classify(&fmt(EXT, 1, 48000, 8), Some(&ext(1, 8, 4)), false).is_ok());
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 32), Some(&ext(3, 32, 3)), false).map(|l| l.sample),
        Ok(Sample::Float)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 24), Some(&ext(1, 20, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 32), Some(&ext(1, 0, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 32), Some(&ext(3, 24, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 64), Some(&ext(3, 64, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 16), Some(&ext(6, 16, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    assert_eq!(
        classify(&fmt(EXT, 2, 48000, 16), None, false),
        Err(WAVERR_BADFORMAT)
    );
    let mut short = pcm16;
    short.cbSize = 21;
    assert_eq!(
        classify(&short, Some(&ext(1, 16, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    let mut rate = fmt(EXT, 2, 48000, 16);
    rate.nAvgBytesPerSec += 1;
    assert_eq!(
        classify(&rate, Some(&ext(1, 16, 3)), true),
        Err(MMSYSERR_INVALPARAM)
    );
    assert_eq!(
        classify(&rate, Some(&ext(1, 16, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
    let mut align = fmt(EXT, 2, 48000, 16);
    align.nBlockAlign = 2;
    assert_eq!(
        classify(&align, Some(&ext(1, 16, 3)), false),
        Err(WAVERR_BADFORMAT)
    );
}

/// wave.c:2074/2100: waveOutOpen(QUERY) of PX16(16)x48000x2:3 (extensible 16-bit stereo) is
/// MMSYSERR_NOERROR, plain and with WAVE_FORMAT_DIRECT, and leaves the handle alone.
#[test]
fn query_extensible_pcm() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let f = fmt(EXT, 2, 48000, 16);
    ctx.memory.write::<[u8; 18]>(FMT, {
        let mut b = [0u8; 18];
        b[0..2].copy_from_slice(&f.wFormatTag.to_le_bytes());
        b[2..4].copy_from_slice(&f.nChannels.to_le_bytes());
        b[4..8].copy_from_slice(&f.nSamplesPerSec.to_le_bytes());
        b[8..12].copy_from_slice(&f.nAvgBytesPerSec.to_le_bytes());
        b[12..14].copy_from_slice(&f.nBlockAlign.to_le_bytes());
        b[14..16].copy_from_slice(&f.wBitsPerSample.to_le_bytes());
        b[16..18].copy_from_slice(&f.cbSize.to_le_bytes());
        b
    });
    ctx.memory.write::<u16>(FMT + 18, 16);
    ctx.memory.write::<u32>(FMT + 20, 3);
    ctx.memory.write::<[u8; 16]>(FMT + 24, subtype(1));
    ctx.memory.write::<u32>(PHWO, 0xdeadf00d);
    for flags in [WAVE_FORMAT_QUERY, WAVE_FORMAT_QUERY | DIRECT] {
        assert_eq!(
            waveOutOpen(ctx, PHWO, WAVE_MAPPER, FMT, 0, 0, flags),
            MMSYSERR_NOERROR
        );
        assert_eq!(ctx.memory.read::<u32>(PHWO), 0xdeadf00d);
    }
    // The tail's subformat decides: an unknown one is refused.
    ctx.memory.write::<[u8; 16]>(FMT + 24, subtype(0x55));
    assert_eq!(
        waveOutOpen(ctx, PHWO, WAVE_MAPPER, FMT, 0, 0, WAVE_FORMAT_QUERY),
        WAVERR_BADFORMAT
    );
}

/// Every layout becomes signed 16-bit: unsigned 8-bit centred, 24/32-bit by their top bytes,
/// float scaled and clamped, channels past two dropped, a partial frame dropped.
#[test]
fn samples_to_s16() {
    let s16 = |v: Vec<u8>| -> Vec<i16> {
        v.chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect()
    };
    let l = |sample, channels| Layout { sample, channels };
    assert_eq!(
        s16(l(Sample::Pcm { bytes: 1 }, 1).to_s16(&[0x80, 0xff, 0x00])),
        [0, 0x7f00, -0x8000]
    );
    assert_eq!(
        s16(l(Sample::Pcm { bytes: 3 }, 1).to_s16(&[0x11, 0x34, 0x12, 0x00, 0x00, 0x80])),
        [0x1234, -0x8000]
    );
    assert_eq!(
        s16(l(Sample::Pcm { bytes: 4 }, 1).to_s16(&[0, 0x11, 0x34, 0x12])),
        [0x1234]
    );
    let floats: Vec<u8> = [1.0f32, -2.0, 0.5, f32::NAN]
        .iter()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    assert_eq!(
        s16(l(Sample::Float, 1).to_s16(&floats)),
        [32767, -32767, 16383, 0]
    );
    // Four channels: the first two of each frame.
    let quad: Vec<u8> = [1i16, 2, 3, 4, 5, 6, 7, 8]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let quad_l = l(Sample::Pcm { bytes: 2 }, 4);
    assert_eq!(s16(quad_l.to_s16(&quad)), [1, 2, 5, 6]);
    assert_eq!(quad_l.out_len(16), 8);
    // 16-bit stereo passes through, less a partial frame.
    assert_eq!(
        l(Sample::Pcm { bytes: 2 }, 2).to_s16(&[1, 2, 3, 4, 5]),
        [1, 2, 3, 4]
    );
}
