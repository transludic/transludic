// Offline check of the page's audio resampler (resample.ts), against the linear interpolation it
// replaced: gain at each tone and the level of its first image (upsampling) or alias
// (downsampling), the share of a sine sweep's energy that lands above the source's Nyquist
// frequency, exact passthrough at equal rates, the ring's wrap and the worklet's block-by-block
// use, and the cost of a render quantum.
// Run: node web/resample_test.mjs [cost] (node 22)

// A plain `node web/<name>_test.mjs` (merge-fixes runs every web test so): the TypeScript module
// it tests needs node's type stripping (node 22: --experimental-strip-types), so without it the
// test starts itself again with it. (Hence the dynamic import below: a static import of a .ts
// file fails before any code here runs.)
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-strip-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}
const { Resampler } = await import("./resample.ts");

const OUT = 44100;
const QUANTUM = 128;
const [mode, ...args] = process.argv.slice(2);

/** The worklet's old linear interpolation (audio.ts before this change), for one channel. */
function linear(src, from, to, frames) {
  const step = from / to, out = new Float32Array(frames);
  for (let i = 0; i < frames; i++) {
    const p = i * step, k = Math.floor(p), f = p - k;
    out[i] = (src[k] ?? 0) * (1 - f) + (src[k + 1] ?? 0) * f;
  }
  return out;
}

/** The resampler as the worklet drives it: quanta of 128 frames, each after pushing what it
 * needs from a ring of `ring` samples that the source (interleaved, `channels`) streams through. */
function filtered(src, from, to, frames, channels = 1, ring = 1 << 12, opts = []) {
  const rs = new Resampler(from, to, channels, ...opts);
  const buf = new Float32Array(ring);
  const out = [new Float32Array(frames), new Float32Array(frames)];
  const q = [new Float32Array(QUANTUM), new Float32Array(QUANTUM)];
  let read = 0; // source frames taken
  for (let done = 0; done < frames; done += QUANTUM) {
    const need = rs.need(QUANTUM);
    // The ring holds this quantum's frames where a writer would have put them.
    const start = (read * channels) % ring;
    for (let i = 0; i < need * channels; i++) buf[(start + i) % ring] = src[read * channels + i] ?? 0;
    rs.push(buf, start, need, ring, 1);
    read += need;
    rs.render(q, QUANTUM);
    const n = Math.min(QUANTUM, frames - done);
    out[0].set(q[0].subarray(0, n), done);
    out[1].set(q[1].subarray(0, n), done);
  }
  return out;
}

/** The amplitude of frequency f in y (Hann-windowed correlation), skipping the first `skip`. */
function level(y, f, rate, skip = 4096) {
  let re = 0, im = 0, wsum = 0;
  const n = y.length - skip;
  for (let i = 0; i < n; i++) {
    const w = 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / n);
    const t = (2 * Math.PI * f * (i + skip)) / rate;
    re += w * y[i + skip] * Math.cos(t);
    im += w * y[i + skip] * Math.sin(t);
    wsum += w;
  }
  return (2 * Math.hypot(re, im)) / wsum;
}

const db = (x) => (x > 0 ? 20 * Math.log10(x) : -Infinity);
const fmt = (x) => (x < -150 ? "  <-150" : x.toFixed(1).padStart(7));
const tone = (f, rate, n, amp = 0.5) => Float32Array.from({ length: n }, (_, i) => amp * Math.sin((2 * Math.PI * f * i) / rate));

/** Gain at f and the level of its image or alias, both relative to the tone, old and new. */
function tones(from, freqs) {
  console.log(`\n${from} Hz -> ${OUT} Hz: tone gain and its ${from < OUT ? "first image" : "alias"} (dB)`);
  console.log("    tone Hz   image Hz | linear gain  image | filter gain  image");
  const frames = 24576;
  const srcFrames = Math.ceil((frames * from) / OUT) + 64;
  for (const f of freqs) {
    const src = tone(f, from, srcFrames);
    // A tone above the output's Nyquist frequency can only come out as its alias at OUT - f; an
    // upsampled tone's first image is at from - f.
    const passes = f < OUT / 2;
    const image = from < OUT ? from - f : OUT - f;
    // (A passing tone's "alias" at OUT - f would be the tone itself, seen through the output's
    // own Nyquist mirror: only tones that can't pass have one.)
    const hasImage = from < OUT || !passes;
    const row = [linear(src, from, OUT, frames), filtered(src, from, OUT, frames)[0]].map((y) => {
      const g = passes ? fmt(db(level(y, f, OUT) / 0.5)) : "      -";
      return `${g} ${hasImage ? fmt(db(level(y, image, OUT) / 0.5)) : "      -"}`;
    });
    console.log(`${String(f).padStart(10)} ${(hasImage ? String(image) : "-").padStart(9)} | ${row[0]}    | ${row[1]}`);
  }
}

/** In-place radix-2 FFT of re/im (length a power of two). */
function fft(re, im) {
  const n = re.length;
  for (let i = 1, j = 0; i < n; i++) {
    let bit = n >> 1;
    for (; j & bit; bit >>= 1) j ^= bit;
    j ^= bit;
    if (i < j) {
      [re[i], re[j]] = [re[j], re[i]];
      [im[i], im[j]] = [im[j], im[i]];
    }
  }
  for (let len = 2; len <= n; len <<= 1) {
    const a = (-2 * Math.PI) / len;
    for (let i = 0; i < n; i += len) {
      for (let k = 0; k < len / 2; k++) {
        const [c, s] = [Math.cos(a * k), Math.sin(a * k)];
        const [xr, xi] = [re[i + k + len / 2] * c - im[i + k + len / 2] * s, re[i + k + len / 2] * s + im[i + k + len / 2] * c];
        re[i + k + len / 2] = re[i + k] - xr;
        im[i + k + len / 2] = im[i + k] - xi;
        re[i + k] += xr;
        im[i + k] += xi;
      }
    }
  }
}

/** Energy per band of y (sampled at `rate`), Hann-windowed over its length, zero-padded to a
 * power of two: as density per Hz, so signals at different rates compare. */
function bands(y, rate, edges) {
  let n = 1;
  while (n < y.length) n <<= 1;
  const re = new Float64Array(n), im = new Float64Array(n);
  let w2 = 0;
  for (let i = 0; i < y.length; i++) {
    const w = 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / y.length);
    re[i] = y[i] * w;
    w2 += w * w;
  }
  fft(re, im);
  const out = edges.map(() => 0);
  for (let k = 1; k < n / 2; k++) {
    const f = (k * rate) / n, p = (re[k] ** 2 + im[k] ** 2) / (w2 * n);
    edges.forEach(([a, b], i) => { if (f >= a && f < b) out[i] += p; });
  }
  return out;
}

/** A logarithmic sweep from 50 Hz to 95% of the lower Nyquist frequency: the output's level in
 * bands relative to the input's (the same sweep, the same time window), and the part of its
 * energy above the source's Nyquist frequency (images). */
function sweep(from) {
  const n = 1 << 17; // output frames, ~3 s
  const srcN = Math.floor((n * from) / OUT);
  const nyq = Math.min(from, OUT) / 2;
  const [f0, f1] = [50, 0.95 * nyq];
  const T = srcN / from;
  const k = Math.log(f1 / f0);
  const src = Float32Array.from({ length: srcN + 64 }, (_, i) => 0.5 * Math.sin(((2 * Math.PI * f0 * T) / k) * (Math.exp(((i / from) / T) * k) - 1)));
  const edges = [[0.02, 0.2], [0.2, 0.4], [0.4, 0.6], [0.6, 0.8], [0.8, 0.9], [0.9, 0.95], [1, OUT / 2 / nyq]].map(([a, b]) => [a * nyq, b * nyq]);
  const input = bands(src.subarray(0, srcN), from, edges);
  console.log(`\nsweep ${from} Hz -> ${OUT} Hz, ${f0}..${Math.round(f1)} Hz: level relative to the input (dB) in bands (Hz)`);
  console.log(`         ${edges.slice(0, 6).map(([a, b]) => `${Math.round(a)}-${Math.round(b)}`.padStart(12)).join("")}   above ${nyq} (vs all)`);
  for (const [name, y] of [["linear", linear(src, from, OUT, n)], ["filter", filtered(src, from, OUT, n)[0]]]) {
    const out = bands(y, OUT, edges);
    const rel = out.slice(0, 6).map((e, i) => (10 * Math.log10(e / input[i])).toFixed(2).padStart(12)).join("");
    const total = out.slice(0, 6).reduce((a, b) => a + b, 0);
    console.log(`  ${name}  ${rel}   ${(10 * Math.log10(out[6] / total)).toFixed(1).padStart(8)}`);
  }
}

if (mode === "cost") {
  // Just the work, for perf stat.
  cost(Number(args[0]), Number(args[1]), Number(args[2]));
  process.exit(0);
}

const nyquistTones = (from) => [100, 1000, 2000, 4000, 6000, 8000, 9000, 10000, 10500].map((f) => Math.round((f * from) / 22050));
tones(22050, nyquistTones(22050));
tones(11025, nyquistTones(11025));
tones(48000, [1000, 5000, 10000, 15000, 18000, 19000, 20000, 21000, 22500, 23000, 23500]);
for (const r of [22050, 11025, 48000]) sweep(r);

// Equal rates: the samples exactly, from 16-bit samples in a ring that wraps.
{
  const ring = new Int16Array(1000);
  const rs = new Resampler(OUT, OUT, 2);
  const out = [new Float32Array(QUANTUM), new Float32Array(QUANTUM)];
  let read = 0, bad = 0, seed = 1;
  const sample = (i) => ((Math.imul(i + 12345, 2654435761) >> 16) | 0) & 0xffff;
  for (let q = 0; q < 50; q++) {
    const need = rs.need(QUANTUM);
    for (let i = 0; i < need * 2; i++) ring[(read * 2 + i) % ring.length] = sample(read * 2 + i);
    rs.push(ring, (read * 2) % ring.length, need, ring.length, 1 / 32768);
    rs.render(out, QUANTUM);
    for (let i = 0; i < QUANTUM; i++) {
      for (let c = 0; c < 2; c++) {
        const want = ((sample((read + i) * 2 + c) << 16) >> 16) / 32768;
        if (out[c][i] !== want) bad++;
      }
    }
    read += need;
    seed++;
  }
  console.log(`\npassthrough ${OUT} -> ${OUT}: ${bad === 0 ? "bit-exact" : `${bad} samples differ`} over 50 quanta (ring of 1000 samples, wrapping)`);
  if (bad) process.exitCode = 1;
}

// Block by block through a small ring equals one long run (the history and the wrap lose nothing).
{
  const from = 48000, frames = 8192;
  const src = Float32Array.from({ length: 2 * 9000 }, (_, i) => Math.sin(i * 0.37) * 0.3 + Math.sin(i * 0.011) * 0.2);
  const [a] = filtered(src, from, OUT, frames, 2, 1 << 12);
  const [b] = filtered(src, from, OUT, frames, 2, 1 << 20);
  let diff = 0;
  for (let i = 0; i < frames; i++) diff = Math.max(diff, Math.abs(a[i] - b[i]));
  console.log(`ring of 4096 vs 1M samples (48000 Hz stereo): largest difference ${diff}`);
  if (diff !== 0) process.exitCode = 1;
}

// The cost of a render quantum: what the worklet does every 2.9 ms. CPU time, since other work
// shares the machine; for instruction counts that don't depend on load, run
// `perf stat -e instructions:u node --experimental-strip-types web/resample_test.mjs cost <rate> <channels> <quanta>`
// with quanta N and 0 and divide the difference by N.
function cost(from, ch, quanta) {
  const rs = new Resampler(from, OUT, ch);
  const ring = new Int16Array(1 << 17);
  for (let i = 0; i < ring.length; i++) ring[i] = (Math.sin(i * 0.1) * 10000) | 0;
  const out = [new Float32Array(QUANTUM), new Float32Array(QUANTUM)];
  let read = 0;
  for (let q = 0; q < quanta; q++) {
    const need = rs.need(QUANTUM);
    rs.push(ring, (read * ch) % ring.length, need, ring.length, 1 / 32768);
    read += need;
    rs.render(out, QUANTUM);
  }
  return rs;
}
for (const [from, ch] of [[22050, 1], [22050, 2], [11025, 2], [48000, 2], [44100, 2]]) {
  cost(from, ch, 2000); // warm up (JIT)
  const quanta = 20000, t0 = process.cpuUsage();
  const rs = cost(from, ch, quanta);
  const t = process.cpuUsage(t0);
  const us = (t.user + t.system) / quanta;
  console.log(`cost ${from} Hz x${ch} -> ${OUT}: ${us.toFixed(1)} us CPU per quantum of ${QUANTUM} frames (${rs.taps} taps, ${rs.rows === rs.den ? `${rs.rows} exact rows` : "interpolated rows"})`);
}
