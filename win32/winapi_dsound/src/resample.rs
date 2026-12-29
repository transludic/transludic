//! Band-limited resampling for sound played at a rate other than the host's: DirectSound's mixer
//! plays 11 and 22 kHz buffers into its 44.1 kHz stream. Linear interpolation, which this
//! replaces, rolls off the top octave (-4.8 dB at 10 kHz from 22050 Hz) and leaves an image of
//! everything mirrored above the source's Nyquist frequency (a 4 kHz tone also plays at 18 kHz,
//! at -22 dB), which sounds dull and gritty at once.
//!
//! A Kaiser-windowed sinc in polyphase form, as in the page's AudioWorklet (web/resample.ts),
//! which resamples streams that reach the page at other rates. Here a buffer's rate can change
//! while it plays (SetFrequency), so output positions aren't a fixed set: the table has 256
//! rows of coefficients, one per 1/256 of a frame, and positions between rows interpolate.
//!
//! Self-contained (no crate imports) so its tests run on their own:
//! `rustc --edition 2024 --test -O win32/winapi_dsound/src/resample.rs && ./resample`.

/// Rows of coefficients per frame of position.
const ROWS: usize = 256;

pub struct Filter {
    /// Source frames each output reads: `taps / 2 - 1` before its position, the rest after.
    pub taps: usize,
    /// ROWS + 1 rows of `taps` coefficients; row r is for an output r / ROWS of a frame past
    /// the frame at the filter's center (the extra row is the next frame's row 0, for
    /// interpolating past the last).
    table: Vec<f32>,
}

impl Filter {
    /// 32 taps at the lower rate; downsampling stretches the filter to cut below the output's
    /// Nyquist frequency. The window's beta of 8 puts everything past the transition band at
    /// about -80 dB; the -6 dB point at 0.95 of the lower Nyquist frequency starts that band
    /// near 0.87 (9.6 kHz from 22050 Hz) and ends it just past Nyquist, where images begin.
    pub fn new(from: u32, to: u32) -> Self {
        Self::design(from, to, 32, 8.0, 0.95)
    }

    fn design(from: u32, to: u32, taps: usize, beta: f64, cutoff: f64) -> Self {
        let stretch = (from as f64 / to as f64).max(1.0);
        let taps = stretched(taps, stretch);
        let fc = 0.5 * cutoff / stretch; // cycles per source frame
        let half = (taps / 2) as f64;
        let mut table = Vec::with_capacity((ROWS + 1) * taps);
        let mut row = vec![0f64; taps];
        for r in 0..=ROWS {
            let f = r as f64 / ROWS as f64;
            for (j, c) in row.iter_mut().enumerate() {
                // Tap j's distance (in source frames) from the output position.
                let d = half - 1.0 + f - j as f64;
                let x = 2.0 * fc * d;
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                };
                let w = d / half;
                let window = if w.abs() >= 1.0 {
                    0.0
                } else {
                    bessel_i0(beta * (1.0 - w * w).sqrt()) / bessel_i0(beta)
                };
                *c = sinc * window;
            }
            // Each row's gain at 0 Hz exactly 1: rows that differed slightly would modulate a
            // constant signal into a faint tone.
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|c| (c / sum) as f32));
        }
        Filter { taps, table }
    }

    /// Source frames the filter reads before an output's position.
    pub fn before(&self) -> usize {
        self.taps / 2 - 1
    }

    /// The output `frac` (0..1) of a frame past frame `before()` of `src`, which holds at least
    /// `taps` frames from there back to its start.
    pub fn apply(&self, src: &[f32], frac: f64) -> f32 {
        let p = frac * ROWS as f64;
        let r = (p as usize).min(ROWS - 1);
        let w = (p - r as f64) as f32;
        let row = &self.table[r * self.taps..][..self.taps];
        let src = &src[..self.taps];
        if w == 0.0 {
            return dot(row, src);
        }
        let next = &self.table[(r + 1) * self.taps..][..self.taps];
        let (a, b) = (dot(row, src), dot(next, src));
        a + w * (b - a)
    }
}

/// Frames the filter for `from` to `to` reads past an output's position (rounded down): a
/// streaming program mustn't rewrite them yet.
pub fn lookahead(from: u32, to: u32) -> usize {
    stretched(32, (from as f64 / to as f64).max(1.0)) / 2 + 1
}

/// Frames the filter for `from` to `to` reads before an output's frame (Filter::before): they
/// mustn't change before the output after them is mixed.
pub fn history(from: u32, to: u32) -> usize {
    stretched(32, (from as f64 / to as f64).max(1.0)) / 2 - 1
}

/// An even number of taps, `taps` times `stretch`.
fn stretched(taps: usize, stretch: f64) -> usize {
    2 * ((taps as f64 * stretch) / 2.0).ceil() as usize
}

/// Eight independent sums, so the compiler can use SIMD (a single running sum must keep the
/// order of its additions).
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let tail: f32 = ca
        .remainder()
        .iter()
        .zip(cb.remainder())
        .map(|(x, y)| x * y)
        .sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    acc.iter().sum::<f32>() + tail
}

/// I0, the modified Bessel function of the first kind (its power series).
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..50 {
        term *= (x / (2.0 * k as f64)).powi(2);
        sum += term;
        if term < 1e-12 * sum {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: u32 = 44100;

    /// A tone resampled to OUT frames, through `filter` or (None) the linear interpolation the
    /// mixer used before, as the mixer steps: a cursor advancing by from/OUT.
    fn resample(filter: Option<&Filter>, from: u32, f: f64, frames: usize) -> Vec<f32> {
        let step = from as f64 / OUT as f64;
        let n = (frames as f64 * step) as usize + 64;
        let src: Vec<f32> = (0..n)
            .map(|i| (0.5 * (2.0 * std::f64::consts::PI * f * i as f64 / from as f64).sin()) as f32)
            .collect();
        let mut out = Vec::with_capacity(frames);
        let mut pos: f64 = 32.0; // past the start, so every tap reads the tone
        for _ in 0..frames {
            let k = pos.floor() as usize;
            let frac = pos - k as f64;
            out.push(match filter {
                Some(filter) => filter.apply(&src[k - filter.before()..], frac),
                None => src[k] + (src[k + 1] - src[k]) * frac as f32,
            });
            pos += step;
        }
        out
    }

    /// The level (dB, relative to the tone's 0.5) of frequency f in y: Hann-windowed correlation.
    fn level(y: &[f32], f: f64) -> f64 {
        let n = y.len();
        let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
        for (i, &v) in y.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
            let t = 2.0 * std::f64::consts::PI * f * i as f64 / OUT as f64;
            re += w * v as f64 * t.cos();
            im += w * v as f64 * t.sin();
            wsum += w;
        }
        20.0 * (2.0 * (re * re + im * im).sqrt() / wsum / 0.5).log10()
    }

    /// Gain at each tone and its first image, linear interpolation and the filter: printed
    /// (cargo test -- --nocapture), and the filter's checked.
    #[test]
    fn response() {
        for from in [22050u32, 11025] {
            let filter = Filter::new(from, OUT);
            println!("{from} Hz -> {OUT} Hz   tone gain, image (dB): linear | filter");
            for f in [1000.0, 4000.0, 8000.0, 9000.0, 10000.0] {
                let f = f * from as f64 / 22050.0;
                let image = from as f64 - f;
                let lin = resample(None, from, f, 16384);
                let fil = resample(Some(&filter), from, f, 16384);
                let (lg, li) = (level(&lin, f), level(&lin, image));
                let (fg, fi) = (level(&fil, f), level(&fil, image));
                println!("  {f:7.0} ({image:7.0}): {lg:6.1} {li:7.1} | {fg:6.1} {fi:7.1}");
                if f <= 0.82 * from as f64 / 2.0 {
                    // The passband: flat, and its images gone.
                    assert!(fg.abs() < 0.05, "gain {fg} dB at {f} Hz");
                    assert!(fi < -80.0, "image {fi} dB at {image} Hz");
                }
            }
        }
    }

    /// Positions between rows interpolate: a rate whose steps fall between rows (SetFrequency
    /// can set any) is as clean as one on them.
    #[test]
    fn any_rate() {
        let from = 22222;
        let filter = Filter::new(from, OUT);
        let y = resample(Some(&filter), from, 5000.0, 16384);
        let (g, i) = (level(&y, 5000.0), level(&y, from as f64 - 5000.0));
        assert!(g.abs() < 0.05 && i < -80.0, "gain {g} dB, image {i} dB");
    }

    /// Downsampling (a 48 kHz buffer) cuts below the output's Nyquist frequency: a tone too high
    /// to play comes out as a faint alias, not at full strength.
    #[test]
    fn downsampling() {
        let from = 48000;
        let filter = Filter::new(from, OUT);
        let pass = resample(Some(&filter), from, 15000.0, 16384);
        assert!(level(&pass, 15000.0).abs() < 0.05);
        let high = resample(Some(&filter), from, 23500.0, 16384);
        let alias = level(&high, OUT as f64 - 23500.0);
        assert!(alias < -35.0, "alias {alias} dB");
    }
}
