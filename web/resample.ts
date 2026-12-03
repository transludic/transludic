/** Band-limited resampling for the page's AudioWorklet (audio.ts): the program's rate (Red Alert
 * plays 22050 Hz) to the AudioContext's. Linear interpolation, which this replaces, rolls off the
 * top octave (-6 dB at 10 kHz from 22050 Hz) and leaves images of everything mirrored above the
 * source's Nyquist frequency (a 5 kHz tone also plays at 17 kHz, -23 dB).
 *
 * A windowed sinc (Kaiser window) in polyphase form. The output position moves in exact steps of
 * num/den source frames (the rates' ratio in lowest terms), so it never drifts, and for the usual
 * rates (8000..48000 Hz to 44100 or 48000) there are at most 441 distinct fractional positions:
 * each gets its own row of coefficients, computed once. Other ratios interpolate between 1024
 * rows. Equal rates pass samples through exactly.
 *
 * The worklet's scope has no imports, so it gets this class's source text (Resampler.toString()):
 * the class must stay self-contained, and in erasable TypeScript only so node can run it
 * directly for the offline check (resample_test.mjs). */
export class Resampler {
  /** Source channels (1 or 2). */
  channels: number;
  /** Source frames per output frame, as num / den in lowest terms. */
  num: number;
  den: number;
  /** Frames the filter spans, and the coefficients: rows+1 rows of `taps` (the extra row lets
   * the last row interpolate toward the next frame). */
  taps: number;
  rows: number;
  table: Float32Array;
  /** A row interpolated between two of the table's (ratios with more than 1024 positions). */
  mix: Float32Array;
  /** Source frames copied out of the ring, per channel, oldest first: the filter reads frames
   * on both sides of the output position, so it keeps the ones before it here. */
  hist: Float32Array[];
  fill: number;
  /** The next output's position: its first tap is hist[at], and it sits frac/den of a frame past
   * the frame at the filter's center. */
  at: number;
  frac: number;

  /** `taps`: filter length at the lower of the two rates (downsampling stretches it). `beta`:
   * the Kaiser window's shape (8: about -80 dB beyond the transition band). `cutoff`: the -6 dB
   * point as a fraction of the lower rate's Nyquist frequency. The 32-tap transition band is
   * about 0.16 of the source rate wide, so 0.95 puts its start near 0.87 (9.6 kHz from 22050 Hz)
   * and its end just past Nyquist, where images and aliases begin. */
  constructor(from: number, to: number, channels: number, taps = 32, beta = 8, cutoff = 0.95) {
    const gcd = (a: number, b: number): number => (b ? gcd(b, a % b) : a);
    const g = gcd(from, to);
    this.num = from / g;
    this.den = to / g;
    this.channels = channels;
    if (this.num === this.den) {
      // The same rate: one tap of 1, which copies samples exactly.
      this.taps = 1;
      this.rows = 1;
      this.table = new Float32Array([1, 1]);
    } else {
      // Downsampling filters below the output's Nyquist frequency, and so spans more source
      // frames for the same sharpness.
      const stretch = Math.max(1, from / to);
      this.taps = 2 * Math.ceil((taps * stretch) / 2);
      this.rows = Math.min(this.den, 1024);
      const fc = (0.5 * cutoff) / stretch; // cycles per source frame
      const half = this.taps / 2;
      const bessel = (x: number) => {
        // I0, the modified Bessel function of the first kind (its power series).
        let sum = 1, term = 1;
        for (let k = 1; k < 50 && term > 1e-12 * sum; k++) {
          term *= (x / (2 * k)) ** 2;
          sum += term;
        }
        return sum;
      };
      this.table = new Float32Array((this.rows + 1) * this.taps);
      const row = new Float64Array(this.taps);
      for (let r = 0; r <= this.rows; r++) {
        const f = r / this.rows;
        let sum = 0;
        for (let j = 0; j < this.taps; j++) {
          // Tap j's distance (in source frames) from the output position.
          const d = half - 1 + f - j;
          const x = 2 * fc * d;
          const sinc = x === 0 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x);
          const w = d / half;
          const window = Math.abs(w) >= 1 ? 0 : bessel(beta * Math.sqrt(1 - w * w)) / bessel(beta);
          row[j] = sinc * window;
          sum += row[j]!;
        }
        // Each row's gain at 0 Hz exactly 1: otherwise rows that differ slightly would modulate
        // a constant signal into a faint tone.
        for (let j = 0; j < this.taps; j++) this.table[r * this.taps + j] = row[j]! / sum;
      }
    }
    this.mix = new Float32Array(this.taps);
    // Room for a render quantum of 128 frames (grown in push if ever short): the audio thread
    // shouldn't allocate.
    this.hist = [];
    const room = this.taps + 2 * Math.ceil((128 * this.num) / this.den) + 8;
    for (let c = 0; c < channels; c++) this.hist.push(new Float32Array(room));
    this.fill = 0;
    this.at = 0;
    this.frac = 0;
    this.reset();
  }

  /** Start over from silence (the ring was skipped ahead, see audio.ts). */
  reset() {
    // Silence before the first frame, so the first output centers on it.
    this.fill = this.taps > 1 ? this.taps / 2 - 1 : 0;
    for (const h of this.hist) h.fill(0, 0, this.fill);
    this.at = 0;
    this.frac = 0;
  }

  /** Source frames to push before rendering n frames: the filter's span past the last one. */
  need(n: number): number {
    const last = this.at + Math.floor((this.frac + (n - 1) * this.num) / this.den) + this.taps;
    return Math.max(0, last - this.fill);
  }

  /** Append `frames` frames of interleaved samples from `src`, a ring of `size` samples, from
   * sample `start`, each times `scale`. */
  push(src: ArrayLike<number>, start: number, frames: number, size: number, scale: number) {
    const ch = this.channels;
    if (this.hist[0]!.length < this.fill + frames) {
      for (let c = 0; c < ch; c++) {
        const grown = new Float32Array(2 * (this.fill + frames));
        grown.set(this.hist[c]!.subarray(0, this.fill));
        this.hist[c] = grown;
      }
    }
    for (let c = 0; c < ch; c++) {
      const h = this.hist[c]!;
      let s = start + c, o = this.fill;
      for (let i = 0; i < frames; i++, s += ch) {
        if (s >= size) s -= size;
        h[o++] = src[s]! * scale;
      }
    }
    this.fill += frames;
  }

  /** Render n frames into out's two channels (a mono source into both), from frames pushed
   * (see need). Returns the largest magnitude rendered. */
  render(out: Float32Array[], n: number): number {
    const { taps, table, rows, num, den, mix } = this;
    // Exact rows (one per fractional position), or interpolated between 1024 of them into `mix`.
    const exact = rows === den;
    const stereo = this.channels > 1;
    const left = this.hist[0]!, right = this.hist[this.channels - 1]!;
    const outL = out[0]!, outR = out[out.length - 1]!;
    let at = this.at, frac = this.frac, peak = 0;
    for (let i = 0; i < n; i++) {
      let coef = table, k = frac * taps;
      if (!exact) {
        const p = (frac * rows) / den, row = Math.floor(p), w = p - row;
        k = row * taps;
        for (let j = 0; j < taps; j++) mix[j] = table[k + j]! + w * (table[k + taps + j]! - table[k + j]!);
        coef = mix;
        k = 0;
      }
      let l = 0, r = 0;
      if (stereo) {
        for (let j = 0; j < taps; j++) {
          const c = coef[k + j]!;
          l += c * left[at + j]!;
          r += c * right[at + j]!;
        }
      } else {
        for (let j = 0; j < taps; j++) l += coef[k + j]! * left[at + j]!;
        r = l;
      }
      outL[i] = l;
      outR[i] = r;
      peak = Math.max(peak, Math.abs(l), Math.abs(r));
      frac += num;
      while (frac >= den) {
        frac -= den;
        at++;
      }
    }
    // Drop the frames no later output reads.
    for (let c = 0; c < this.channels; c++) this.hist[c]!.copyWithin(0, at, this.fill);
    this.fill -= at;
    this.at = 0;
    this.frac = frac;
    return peak;
  }
}
