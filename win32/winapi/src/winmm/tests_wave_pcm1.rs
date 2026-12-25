// SPDX-License-Identifier: Apache-2.0
//! Plain WAVEFORMATEX validation: non-byte-multiple PCM (1-bit, 15-bit, etc.) and mismatched
//! nBlockAlign must return WAVERR_BADFORMAT (both direct and non-direct).
// Wine: dlls/winmm/tests/wave.c validate_fmt, test_format (lines 1956..1980, 2119, 2139, 2425..2447)

use super::wave_format::{Sample, classify};
use super::*;

const PCM: u16 = 1;

fn pcm_fmt(channels: u16, rate: u32, bits: u16) -> WAVEFORMATEX {
    let align = channels * bits / 8;
    WAVEFORMATEX {
        wFormatTag: PCM,
        nChannels: channels,
        nSamplesPerSec: rate,
        nAvgBytesPerSec: rate * u32::from(align),
        nBlockAlign: align,
        wBitsPerSample: bits,
        cbSize: 0,
    }
}

#[test]
fn plain_pcm_rejects_non_byte_multiple_bits_and_bad_block_align() {
    // 1-bit, 4-bit, 12-bit, 15-bit, 0-bit PCM all fail WAVERR_BADFORMAT (both direct and non-direct).
    for bits in [0u16, 1, 4, 12, 15, 17] {
        let f = pcm_fmt(2, 48000, bits);
        assert_eq!(
            classify(&f, None, false),
            Err(WAVERR_BADFORMAT),
            "bits={bits} non-direct"
        );
        assert_eq!(
            classify(&f, None, true),
            Err(WAVERR_BADFORMAT),
            "bits={bits} direct"
        );
    }

    // Wrong nBlockAlign on plain 16-bit stereo PCM (expected 4) fails WAVERR_BADFORMAT.
    for bad_align in [0u16, 3, 5] {
        let mut f = pcm_fmt(2, 48000, 16);
        f.nBlockAlign = bad_align;
        assert_eq!(
            classify(&f, None, false),
            Err(WAVERR_BADFORMAT),
            "align={bad_align} non-direct"
        );
        assert_eq!(
            classify(&f, None, true),
            Err(WAVERR_BADFORMAT),
            "align={bad_align} direct"
        );
    }

    // Plain WAVEFORMATEX ignores mismatched nAvgBytesPerSec (validate_fmt only checks it for extensible).
    let mut avg = pcm_fmt(2, 48000, 16);
    avg.nAvgBytesPerSec = 0;
    assert_eq!(
        classify(&avg, None, false).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 2 })
    );
    assert_eq!(
        classify(&avg, None, true).map(|l| l.sample),
        Ok(Sample::Pcm { bytes: 2 })
    );

    // Valid byte-multiple PCM widths still succeed.
    for (bits, bytes) in [(8u16, 1u16), (16, 2), (24, 3), (32, 4)] {
        let f = pcm_fmt(2, 48000, bits);
        assert_eq!(
            classify(&f, None, false).map(|l| l.sample),
            Ok(Sample::Pcm { bytes })
        );
    }
}
