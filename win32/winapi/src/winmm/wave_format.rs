// SPDX-License-Identifier: Apache-2.0
//! The formats waveOutOpen takes (WAVEFORMATEX and WAVEFORMATEXTENSIBLE) and the conversion of
//! their samples to the signed 16-bit ones the host stream plays.
// provenance-file: clean (the verdicts are Windows' observed results, as dlls/winmm/tests/wave.c
// validate_fmt states them: test expectations are facts)

/// WAVE_FORMAT_* tags (mmreg.h).
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
/// WAVEFORMATEXTENSIBLE's extra bytes past WAVEFORMATEX (cbSize at least this).
const EXTENSIBLE_EXTRA: u16 = 22;
/// KSDATAFORMAT_SUBTYPE_* GUIDs are {tag-0000-0010-8000-00aa00389b71}: these are bytes 4..16.
const SUBTYPE_TAIL: [u8; 12] = [
    0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

const MMSYSERR_INVALPARAM: u32 = 11;
const WAVERR_BADFORMAT: u32 = 32;

/// WAVEFORMATEXTENSIBLE's tail, after WAVEFORMATEX.
#[repr(C, packed)]
#[derive(Debug, zerocopy::FromBytes, zerocopy::Immutable, zerocopy::KnownLayout)]
pub struct Extensible {
    pub valid_bits: u16,
    pub channel_mask: u32,
    pub sub_format: [u8; 16],
}

/// How a format's samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    /// Integer PCM in `bytes` per sample (1 unsigned, else signed little-endian, left-justified).
    Pcm { bytes: u16 },
    /// 32-bit IEEE float.
    Float,
}

/// A format waveOutOpen accepts: what the mixer thread needs to convert its blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sample: Sample,
    /// The program's channels (a frame holds this many samples).
    pub channels: u16,
}

impl Layout {
    /// The channels the host stream gets: mono or stereo.
    pub fn out_channels(&self) -> u16 {
        self.channels.min(2)
    }

    /// Bytes of one of the program's frames.
    fn frame_bytes(&self) -> usize {
        self.sample_bytes()
            .saturating_mul(usize::from(self.channels))
    }

    /// The bytes of one sample.
    fn sample_bytes(&self) -> usize {
        match self.sample {
            Sample::Pcm { bytes } => usize::from(bytes),
            Sample::Float => 4,
        }
    }

    /// The bytes of signed 16-bit samples (mono or stereo) a block of `len` bytes becomes.
    pub fn out_len(&self, len: u32) -> u32 {
        let frames = (len as usize).checked_div(self.frame_bytes()).unwrap_or(0);
        frames
            .saturating_mul(usize::from(self.out_channels()) * 2)
            .try_into()
            .unwrap_or(u32::MAX)
    }

    /// A block's samples as signed 16-bit little-endian ones, mono or stereo. Past two channels
    /// only the first two (front left and right, when the mask has them) are kept: faked, the
    /// rest aren't mixed in. A partial frame at the end is dropped.
    pub fn to_s16(&self, buf: &[u8]) -> Vec<u8> {
        let frame = self.frame_bytes();
        if frame == 0 {
            return Vec::new();
        }
        let whole = buf
            .len()
            .checked_div(frame)
            .unwrap_or(0)
            .saturating_mul(frame);
        let buf = buf.get(..whole).unwrap_or(&[]);
        if self.sample == (Sample::Pcm { bytes: 2 }) && self.channels <= 2 {
            return buf.to_vec();
        }
        if self.channels > 2 {
            crate::faked::faked!(
                "winmm",
                "waveOutOpen: channels past the first two aren't played (no downmix)"
            );
        }
        let keep = usize::from(self.out_channels());
        let mut out = Vec::with_capacity(self.out_len(buf.len() as u32) as usize);
        let size = self.sample_bytes();
        // (frame and size are nonzero: a layout has channels and whole-byte samples.)
        let mut rest = buf;
        while let Some((f, more)) = rest.split_at_checked(frame) {
            for c in 0..keep {
                let at = c.saturating_mul(size);
                if let Some(s) = f.get(at..at.saturating_add(size)) {
                    out.extend_from_slice(&sample_s16(self.sample, s).to_le_bytes());
                }
            }
            rest = more;
        }
        out
    }
}

/// One sample as a signed 16-bit one.
fn sample_s16(sample: Sample, s: &[u8]) -> i16 {
    match sample {
        // Unsigned 8-bit, centred on 0x80 (as msacm32's PCM converter widens it).
        Sample::Pcm { bytes: 1 } => {
            let b = s.first().copied().unwrap_or(0x80);
            (i16::from(b ^ 0x80) as i8 as i16).wrapping_shl(8)
        }
        // Signed, left-justified: the top two bytes.
        Sample::Pcm { .. } => match s {
            [.., lo, hi] => i16::from_le_bytes([*lo, *hi]),
            _ => 0,
        },
        Sample::Float => {
            let Ok(b) = <[u8; 4]>::try_from(s) else {
                return 0;
            };
            let f = f32::from_le_bytes(b);
            let f = if f.is_nan() { 0.0 } else { f.clamp(-1.0, 1.0) };
            (f * 32767.0) as i16
        }
    }
}

static REFUSED_FORMAT_LOGGED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn log_refused_once(fmt: &super::WAVEFORMATEX, err: u32) {
    if !REFUSED_FORMAT_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::warn!(
            "waveOutOpen: refused format tag={:#x} ch={} rate={} avg={} align={} bits={} cb={} (err={err})",
            fmt.wFormatTag,
            fmt.nChannels,
            fmt.nSamplesPerSec,
            fmt.nAvgBytesPerSec,
            fmt.nBlockAlign,
            fmt.wBitsPerSample,
            fmt.cbSize,
        );
    }
}

/// waveOutOpen's verdict on a format: the layout it plays, or the error. `ext` is the
/// WAVEFORMATEXTENSIBLE tail when the tag is WAVE_FORMAT_EXTENSIBLE and cbSize covers it (None
/// for a short cbSize). `direct` is WAVE_FORMAT_DIRECT: a container size no device takes is then
/// MMSYSERR_INVALPARAM, as is an extensible format's wrong nAvgBytesPerSec.
///
/// Windows' rules, as Wine's tests record them (dlls/winmm/tests/wave.c validate_fmt): PCM and
/// IEEE float require whole-byte sample widths and `nBlockAlign == nChannels * wBitsPerSample / 8`
/// for both plain WAVEFORMATEX and WAVEFORMATEXTENSIBLE. A-law and mu-law have no decoder here:
/// WAVERR_BADFORMAT (faked).
// Wine: dlls/winmm/tests/wave.c validate_fmt (the expected results)
pub fn classify(
    fmt: &super::WAVEFORMATEX,
    ext: Option<&Extensible>,
    direct: bool,
) -> Result<Layout, u32> {
    let res = classify_inner(fmt, ext, direct);
    if let Err(err) = res {
        log_refused_once(fmt, err);
    }
    res
}

fn classify_inner(
    fmt: &super::WAVEFORMATEX,
    ext: Option<&Extensible>,
    direct: bool,
) -> Result<Layout, u32> {
    let extensible = fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE;
    let (tag, valid_bits, bits) = if extensible {
        let Some(ext) = ext else {
            return Err(WAVERR_BADFORMAT);
        };
        let (head, tail) = ext.sub_format.split_at(4);
        if fmt.cbSize < EXTENSIBLE_EXTRA || tail != SUBTYPE_TAIL {
            return Err(WAVERR_BADFORMAT);
        }
        let tag = u32::from_le_bytes(<[u8; 4]>::try_from(head).unwrap_or_default());
        let Ok(tag) = u16::try_from(tag) else {
            return Err(WAVERR_BADFORMAT);
        };
        (tag, ext.valid_bits, fmt.wBitsPerSample)
    } else {
        if fmt.nChannels > 2 {
            return Err(WAVERR_BADFORMAT);
        }
        (fmt.wFormatTag, fmt.wBitsPerSample, fmt.wBitsPerSample)
    };
    if !matches!(tag, WAVE_FORMAT_PCM | WAVE_FORMAT_IEEE_FLOAT) {
        crate::faked::faked!(
            "winmm",
            "waveOutOpen: a format other than PCM or float (no ACM codecs): WAVERR_BADFORMAT"
        );
        return Err(WAVERR_BADFORMAT);
    }
    if fmt.nChannels == 0 || fmt.nSamplesPerSec == 0 {
        return Err(WAVERR_BADFORMAT);
    }
    let align = u32::from(fmt.nChannels).saturating_mul(u32::from(bits)) >> 3;
    if u32::from(fmt.nBlockAlign) != align {
        return Err(WAVERR_BADFORMAT);
    }
    if extensible
        && u64::from(fmt.nAvgBytesPerSec)
            != u64::from(fmt.nBlockAlign).saturating_mul(u64::from(fmt.nSamplesPerSec))
    {
        return Err(if direct {
            MMSYSERR_INVALPARAM
        } else {
            WAVERR_BADFORMAT
        });
    }
    let unsupported = if direct {
        MMSYSERR_INVALPARAM
    } else {
        WAVERR_BADFORMAT
    };
    let sample = if tag == WAVE_FORMAT_PCM {
        if bits & 7 != 0 || bits == 0 {
            return Err(WAVERR_BADFORMAT);
        }
        if bits == 32 && (valid_bits == 0 || valid_bits > bits) {
            return Err(WAVERR_BADFORMAT);
        }
        if !matches!(bits, 8 | 16 | 24 | 32) {
            return Err(unsupported);
        }
        if !(bits == 32 && valid_bits == 24) && valid_bits != bits {
            return Err(WAVERR_BADFORMAT);
        }
        Sample::Pcm { bytes: bits >> 3 }
    } else {
        if bits & 7 != 0 || bits == 0 || valid_bits == 0 || valid_bits > bits {
            return Err(WAVERR_BADFORMAT);
        }
        if bits != 32 && bits != 64 {
            return Err(unsupported);
        }
        if bits != 32 || valid_bits != bits {
            return Err(WAVERR_BADFORMAT);
        }
        Sample::Float
    };
    Ok(Layout {
        sample,
        channels: fmt.nChannels,
    })
}
