// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/msadp32.acm/msadp32.c ADPCM_GetFormatIndex ADPCM_StreamOpen ADPCM_StreamSize cvtMMms16K cvtSSms16K process_nibble (LGPL-2.1-or-later)
//! The MS ADPCM decoder of Wine's msadp32.acm (dlls/msadp32.acm/msadp32.c, Copyright the Wine
//! project authors, LGPL-2.1-or-later): which formats it takes, its stream sizes and its
//! block decoding into 8- or 16-bit PCM, including its handling of a block whose predictor is
//! out of range (it stops there and reports an output length Wine computes after the
//! decrement of the samples-per-block count). Contained here so it can be replaced as a unit;
//! msacm32.rs's stream API only calls it. Encoding isn't offered (Wine's isn't either).

/// The fields of a WAVEFORMATEX (and ADPCMWAVEFORMAT's wSamplesPerBlock) the driver reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wfx {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub avg: u32,
    pub align: u16,
    pub bits: u16,
    pub cb_size: u16,
    pub samples_per_block: u16,
}

pub const WAVE_FORMAT_PCM: u16 = 1;
pub const WAVE_FORMAT_ADPCM: u16 = 2;
const ACMERR_NOTPOSSIBLE: u32 = 512;
const MMSYSERR_NOTSUPPORTED: u32 = 8;

const PCM_FORMATS: [(u16, u16, u32); 16] = [
    (1, 8, 8000),
    (2, 8, 8000),
    (1, 16, 8000),
    (2, 16, 8000),
    (1, 8, 11025),
    (2, 8, 11025),
    (1, 16, 11025),
    (2, 16, 11025),
    (1, 8, 22050),
    (2, 8, 22050),
    (1, 16, 22050),
    (2, 16, 22050),
    (1, 8, 44100),
    (2, 8, 44100),
    (1, 16, 44100),
    (2, 16, 44100),
];
const ADPCM_FORMATS: [(u16, u16, u32); 8] = [
    (1, 4, 8000),
    (2, 4, 8000),
    (1, 4, 11025),
    (2, 4, 11025),
    (1, 4, 22050),
    (2, 4, 22050),
    (1, 4, 44100),
    (2, 4, 44100),
];
const MS_DELTA: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];
const COEF: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

/// ADPCM_GetFormatIndex != 0xFFFFFFFF: a format the driver takes.
pub fn known(w: &Wfx) -> bool {
    let table: &[(u16, u16, u32)] = match w.tag {
        WAVE_FORMAT_PCM => &PCM_FORMATS,
        WAVE_FORMAT_ADPCM => &ADPCM_FORMATS,
        _ => return false,
    };
    if table
        .iter()
        .any(|&(c, b, r)| w.channels == c && w.rate == r && w.bits == b)
    {
        return true;
    }
    let ch_ok = w.channels > 0 && w.channels < 3;
    match w.tag {
        WAVE_FORMAT_PCM => {
            ch_ok
                && w.avg as u64
                    == (w.rate as u64)
                        .wrapping_mul(2)
                        .wrapping_mul(w.channels as u64)
                && w.align == w.channels.wrapping_mul(2)
                && w.bits == 16
        }
        _ => ch_ok && w.bits == 4 && w.cb_size == 32,
    }
}

/// ADPCM_StreamOpen: whether the driver decodes `src` into `dst` (ADPCM to PCM of the same
/// rate and channels; MMSYSERR_NOTSUPPORTED otherwise, encoding included).
pub fn open(src: &Wfx, dst: &Wfx) -> Result<(), u32> {
    if !known(src) || !known(dst) {
        return Err(ACMERR_NOTPOSSIBLE);
    }
    if src.tag == WAVE_FORMAT_ADPCM
        && dst.tag == WAVE_FORMAT_PCM
        && src.rate == dst.rate
        && src.channels == dst.channels
        && (dst.channels == 1 || dst.channels == 2)
    {
        return Ok(());
    }
    Err(MMSYSERR_NOTSUPPORTED)
}

/// ADPCM_StreamSize for a decoding stream: `destination` false maps a source length to the
/// output length (rounding a partial block up), true an output length to the source length.
pub fn stream_size(src: &Wfx, dst: &Wfx, destination: bool, len: u32) -> Result<u32, u32> {
    let ch = src.channels.max(1) as u32;
    let spb = ((src.align as u32)
        .wrapping_mul(2)
        .checked_div(ch)
        .unwrap_or(0)
        .wrapping_sub(12))
        & 0xffff;
    let src_align = src.align as u32;
    let dst_align = dst.align as u32;
    if destination {
        let per = dst_align.wrapping_mul(spb);
        let nblocks = len.checked_div(per).unwrap_or(0);
        if nblocks == 0 {
            return Err(ACMERR_NOTPOSSIBLE);
        }
        Ok(nblocks.wrapping_mul(src_align))
    } else {
        let mut nblocks = len.checked_div(src_align).unwrap_or(0);
        if nblocks == 0 {
            return Err(ACMERR_NOTPOSSIBLE);
        }
        if len.checked_rem(src_align).unwrap_or(0) != 0 {
            nblocks = nblocks.saturating_add(1);
        }
        Ok(nblocks.wrapping_mul(dst_align).wrapping_mul(spb))
    }
}

struct Channel {
    coef: (i32, i32),
    idelta: i32,
    sample1: i32,
    sample2: i32,
}

impl Channel {
    /// process_nibble: one 4-bit code into the next sample. idelta has no upper bound in
    /// Wine (C int); arithmetic wraps as the i686 build's does, so long runs of large codes on
    /// noise decode as Wine decodes them instead of panicking.
    fn nibble(&mut self, nibble: u8) -> i32 {
        let n = nibble as i32;
        let signed = if n & 8 != 0 { n.wrapping_sub(16) } else { n };
        let predicted = self
            .sample1
            .wrapping_mul(self.coef.0)
            .wrapping_add(self.sample2.wrapping_mul(self.coef.1))
            .wrapping_div(256);
        let sample = predicted
            .wrapping_add(signed.wrapping_mul(self.idelta))
            .clamp(-32768, 32767);
        self.sample2 = self.sample1;
        self.sample1 = sample;
        let delta = MS_DELTA.get((nibble & 15) as usize).copied().unwrap_or(230);
        self.idelta = delta.wrapping_mul(self.idelta).wrapping_div(256).max(16);
        sample
    }
}

fn r16(b: &[u8], at: usize) -> i32 {
    i16::from_le_bytes([
        b.get(at).copied().unwrap_or(0),
        b.get(at.saturating_add(1)).copied().unwrap_or(0),
    ]) as i32
}

fn put(out: &mut Vec<u8>, sample: i32, bits: u16) {
    if bits == 8 {
        // C168: the high byte, offset to unsigned.
        out.push(((sample >> 8) as u8) ^ 0x80);
    } else {
        out.extend_from_slice(&(sample as i16).to_le_bytes());
    }
}

/// cvtMMms16K / cvtSSms16K: decode whole blocks of `src` while they fit `dst_len` bytes.
/// Returns (source bytes used, output length reported, the output bytes written).
pub fn decode(src_fmt: &Wfx, dst_fmt: &Wfx, src: &[u8], dst_len: u32) -> (u32, u32, Vec<u8>) {
    let align = src_fmt.align as u32;
    let spb = src_fmt.samples_per_block as u32;
    let dst_align = dst_fmt.align as u32;
    let per_block = spb.wrapping_mul(dst_align);
    let mut nblock = (src.len() as u32)
        .checked_div(align)
        .unwrap_or(0)
        .min(dst_len.checked_div(per_block).unwrap_or(0));
    let nsrc = nblock.wrapping_mul(align);
    let mut ndst = nblock.wrapping_mul(per_block);
    let body = spb.wrapping_sub(2);
    let stereo = dst_fmt.channels == 2;
    let bits = dst_fmt.bits;
    let mut out = Vec::new();
    let mut at = 0usize;
    while nblock > 0 {
        let b = src.get(at..).unwrap_or(&[]);
        let preds = if stereo { 2 } else { 1 };
        if b.iter().take(preds).any(|&p| p > 6) {
            ndst = ndst.wrapping_sub(nblock.wrapping_mul(body).wrapping_mul(dst_align));
            log::warn!("msacm32: invalid ADPCM data (predictor > 6), stopping conversion");
            break;
        }
        let coef = |i: usize| {
            let p = b.get(i).map_or(0, |&p| p as usize);
            COEF.get(p).copied().unwrap_or((256, 0))
        };
        if stereo {
            let mut l = Channel {
                coef: coef(0),
                idelta: r16(b, 2),
                sample1: r16(b, 6),
                sample2: r16(b, 10),
            };
            let mut r = Channel {
                coef: coef(1),
                idelta: r16(b, 4),
                sample1: r16(b, 8),
                sample2: r16(b, 12),
            };
            for s in [l.sample2, r.sample2, l.sample1, r.sample1] {
                put(&mut out, s, bits);
            }
            let mut p = 14;
            // Wine's nsamp_blk is an int: wSamplesPerBlock below 2 runs no nibbles (issue 1119:
            // the u32 count wrapped to 4 billion).
            for _ in 0..(body as i32).max(0) {
                let byte = b.get(p).copied().unwrap_or(0);
                let s = l.nibble(byte >> 4);
                put(&mut out, s, bits);
                let s = r.nibble(byte & 15);
                put(&mut out, s, bits);
                p = p.saturating_add(1);
            }
        } else {
            let mut c = Channel {
                coef: coef(0),
                idelta: r16(b, 1),
                sample1: r16(b, 3),
                sample2: r16(b, 5),
            };
            put(&mut out, c.sample2, bits);
            put(&mut out, c.sample1, bits);
            let mut p = 7;
            // Two samples per byte while the count stays positive (Wine's nsamp -= 2 loop).
            let mut n = body as i32;
            while n > 0 {
                let byte = b.get(p).copied().unwrap_or(0);
                let s = c.nibble(byte >> 4);
                put(&mut out, s, bits);
                let s = c.nibble(byte & 15);
                put(&mut out, s, bits);
                p = p.saturating_add(1);
                n = n.saturating_sub(2);
            }
        }
        at = at.saturating_add(align as usize);
        nblock = nblock.saturating_sub(1);
        // Only wSamplesPerBlock below 2 gets here early (the head samples outgrow the
        // blocks' count): one block past dst_len is enough for the caller to see, cut and
        // report the overrun, so decoding further is wasted.
        if out.len() > dst_len as usize {
            break;
        }
    }
    (nsrc, ndst, out)
}
