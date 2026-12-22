// Sound for the web host: plays the ring of 16-bit samples the program writes in wasm memory
// (host/src/wasm.rs AudioStream). An AudioWorklet reads the ring straight from the shared
// memory, so the worker, which never yields, doesn't have to hand anything over.
//
// Browsers start audio only from a user gesture (iOS Safari strictly), so the AudioContext is
// resumed on every tap, click or key until it runs. Until then the program's audio drains
// unheard at the real-time rate (see host::Drain).

import { Resampler } from "./resample.js";

// Counters at the ring's start, as i32 slots: bytes written, bytes read, page playing, player
// gone.
import { publishAudioState, READ, RELEASED, RUNNING, WRITE } from "./audiostate.js";

/** The ring's player, run in the AudioWorklet (exported for web/audio_test.mjs). */
export const processor = `
const Resampler = ${Resampler.toString()};

class RingPlayer extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const { memory, counters, data, size, rate, channels, fade } = options.processorOptions;
    this.counters = new Int32Array(memory, counters, 4);
    this.samples = new Int16Array(memory, data, size >> 1);
    this.size = size;
    this.frameBytes = 2 * channels;
    this.rate = rate;
    this.resampler = new Resampler(rate, sampleRate, channels);
    // The read counter as this player last left it: if it moved since, the page skipped the ring
    // ahead (resuming), and what the resampler holds from before doesn't lead into it.
    this.read = undefined;
    // Fading (fade: the default; ?audiofade=0 plays as before, for comparison). The program keeps
    // the ring about THESEUS_AUDIO_MS (100 ms) ahead, topping it up as it is read; when it stops
    // writing (a level loading synchronously), what is left runs out. Instead of cutting off
    // mid-wave (a click), the player fades out over the last of it (below LOW, over ~5 ms: enough
    // to remove the step), then holds what remains until the program has written RESUME again,
    // and fades back in. Holding keeps the sound continuous: what plays next follows what played
    // last. LOW is small (8 ms) so slow but steady frames (a program writing every 95 ms) still
    // play at full level. LOW and RESUME are at most 8 and 50 ms, and at most a quarter and 60%
    // of the program's lead (the ring's fill while playing, a slowly decaying maximum), so a
    // smaller queue target still plays and resumes.
    this.fade = fade;
    this.gain = 0; // fades in at the start too
    this.muted = true;
    this.lowMax = rate * 0.008;
    this.resumeMax = rate * 0.05;
    this.lead = 0;
    this.fadeIn = 1 / (sampleRate * 0.01);
    // Holding: since when, the write counter then, and since when the fill stayed put. A fill that
    // stays put for 150 ms plays with no lead known yet (the start), or 1 s into holding if the
    // program has written since it began (a lead that overstates its queue target): whatever is
    // left while the program doesn't write at all stays held.
    this.heldSince = undefined;
    this.heldWrite = 0;
    this.waitAvail = 0;
    this.waitSince = 0;
    // The last output samples, which a cut-off decays from (a starve with nothing left to fade).
    this.tail = [0, 0];
    // frames played, frames with sound, underruns (quanta without enough to play), dropouts
    // (episodes of silence for want of data), abrupt (dropouts that cut off sound mid-wave),
    // starvedMs (their total time), longestMs (the longest).
    this.stats = { frames: 0, audible: 0, underruns: 0, dropouts: 0, abrupt: 0, starvedMs: 0, longestMs: 0 };
    this.starving = false;
    this.starveStart = 0;
    // Dropouts since the last report: [start (context seconds), length (ms)].
    this.drops = [];
    this.lastReport = 0;
    // The program closed the stream (closeAudio): play no more, and let the node go.
    this.stopped = false;
    this.port.onmessage = () => {
      this.stopped = true;
      // Done with the ring (process() reads nothing once stopped): the program may reuse it.
      Atomics.store(this.counters, ${RELEASED}, 1);
    };
    // ?audiotap: the frames this player outputs, posted to the page in blocks (lossless).
    this.tap = options.processorOptions.tap ? { l: new Float32Array(8192), r: new Float32Array(8192), n: 0 } : undefined;
  }
  tapOut(out, n) {
    const t = this.tap;
    for (let i = 0; i < n; i++) {
      t.l[t.n] = out[0][i];
      t.r[t.n] = (out[1] ?? out[0])[i];
      if (++t.n === t.l.length) {
        this.port.postMessage({ tap: [t.l, t.r] }, [t.l.buffer, t.r.buffer]);
        t.l = new Float32Array(8192); t.r = new Float32Array(8192); t.n = 0;
      }
    }
  }
  starve(out, n) {
    // Silence for want of data: a decay from the last sample out (not a step), and the episode
    // counted. Not before the stream has played at all: that wait (a stream opened before the
    // program feeds it, as the Miles driver's 1-sample Sound Blaster probe opens IHNM's seconds
    // early) is no sound cut off, and counting it hid real dropouts behind start-up ones. Nor
    // while all the stream has played is silence (issue 1880: COMI opens waveOut at its start and
    // feeds it zeros between the blocking reads of its first seconds; on a 3.3 MB/s, 80 ms link
    // that starve was 774 of a run's 947 underruns, with nothing audible to cut off): what
    // counts is sound that stops, from the stream's first audible sample on.
    const st = this.stats;
    if (st.audible > 0) st.underruns++;
    if (!this.starving && st.audible > 0) {
      this.starving = true;
      this.starveStart = currentTime;
      st.dropouts++;
      if (Math.max(Math.abs(this.tail[0]), Math.abs(this.tail[1])) > 1 / 256) st.abrupt++;
    }
    const decay = this.fade ? Math.exp(-1 / (sampleRate * 0.002)) : 0;
    for (let c = 0; c < out.length; c++) {
      let v = this.tail[c] ?? 0;
      const ch = out[c];
      for (let i = 0; i < n; i++) ch[i] = v *= decay;
      this.tail[c] = v;
    }
    this.gain = 0;
    this.muted = true;
  }
  fed() {
    if (!this.starving) return;
    this.starving = false;
    const ms = (currentTime - this.starveStart) * 1000;
    if (this.drops.length < 64) this.drops.push([this.starveStart, ms]);
    this.stats.starvedMs += ms;
    this.stats.longestMs = Math.max(this.stats.longestMs, Math.round(ms));
  }
  process(_inputs, outputs) {
    if (this.stopped) return false;
    // Not playing for the program (a context just resumed whose page hasn't published "running"
    // yet, which skips what the ring held): silence, the ring left alone (issue 969).
    if (Atomics.load(this.counters, ${RUNNING}) === 0) {
      this.gain = 0;
      this.muted = true;
      if (this.tap) this.tapOut(outputs[0], outputs[0][0].length);
      this.report();
      return true;
    }
    const out = outputs[0];
    const n = out[0].length;
    const rs = this.resampler;
    const read = Atomics.load(this.counters, ${READ}) >>> 0;
    if (read !== this.read) {
      rs.reset();
      this.gain = 0;
      this.muted = true;
    }
    const write = Atomics.load(this.counters, ${WRITE});
    const avail = Math.floor(((write - read) >>> 0) / this.frameBytes);
    // The frames these n need, including the filter's lookahead past the last of them.
    const need = rs.need(n);
    this.read = read;
    if (avail < need) {
      // Underrun: silence, and wait for more, rather than repeat stale samples.
      this.starve(out, n);
    }
    const low = this.lead ? Math.min(this.lowMax, this.lead * 0.25) : this.lowMax;
    const resumeAt = this.lead ? Math.min(this.resumeMax, this.lead * 0.6) : this.resumeMax;
    if (avail < need) {
      // (Starved above.)
    } else if (this.fade && this.muted && avail < need + resumeAt) {
      // Holding after a fade (or at the start), until the program has written RESUME ahead.
      if (this.heldSince === undefined) [this.heldSince, this.heldWrite] = [currentTime, write];
      if (avail !== this.waitAvail) [this.waitAvail, this.waitSince] = [avail, currentTime];
      const settled = currentTime - this.waitSince >= 0.15 &&
        (!this.lead || (write !== this.heldWrite && currentTime - this.heldSince >= 1));
      if (settled) this.muted = false;
      else this.starve(out, n);
    } else {
      this.muted = false;
    }
    if (!this.muted) this.heldSince = undefined;
    if (avail >= need && !this.muted) {
      this.fed();
      rs.push(this.samples, (read % this.size) >> 1, need, this.size >> 1, 1 / 32768);
      let peak = rs.render(out, n);
      // Only if the page didn't skip the ring meanwhile (publishAudioState: READ = WRITE on a
      // resume), which a plain store would undo (issue 969). Its skip is seen next time.
      this.read = (read + need * this.frameBytes) >>> 0;
      Atomics.compareExchange(this.counters, ${READ}, read | 0, this.read | 0);
      if (this.fade) {
        // Fade out while the ring runs low (the program stopped writing), in otherwise.
        const left = avail - need;
        this.lead = Math.max(left, this.lead * 0.998);
        const target = left < low ? 0 : 1;
        let g = this.gain;
        if (g !== target || target !== 1) {
          // Out within 60% of LOW, so it ends before the ring does.
          const step = target ? this.fadeIn : -1 / Math.max(64, Math.min(sampleRate * 0.015, (0.6 * low * sampleRate) / this.rate));
          peak = 0;
          for (let i = 0; i < n; i++) {
            g = Math.min(1, Math.max(0, g + step));
            for (const ch of out) {
              ch[i] *= g;
              peak = Math.max(peak, Math.abs(ch[i]));
            }
          }
          this.gain = g;
          if (g === 0) this.muted = true; // faded out: hold the rest
        }
      }
      for (let c = 0; c < out.length; c++) this.tail[c] = out[c][n - 1];
      this.stats.frames += n;
      if (peak > 1 / 256) this.stats.audible += n;
    }
    if (this.tap) this.tapOut(out, n);
    this.report();
    return true;
  }
  report() {
    if (currentTime - this.lastReport >= 1) {
      this.lastReport = currentTime;
      this.port.postMessage({ ...this.stats, drops: this.drops });
      this.drops = [];
    }
  }
}
registerProcessor("ring-player", RingPlayer);
`;

let ctx: AudioContext | undefined;
/** The worklet's module, added to the context once (its processor can be registered only once). */
let loaded: Promise<void> | undefined;
/** The rings playing, one per stream the program has open (it may have several: DirectSound and
 * waveOut, or a Sound Blaster's stream remade at a new rate), by the address of their counters. */
const rings = new Map<number, { counters: Int32Array; node: AudioWorkletNode }>();
/** Streams the program closed before their player was ready (openAudio waits for the module). */
const closedEarly = new Set<number>();
/** Where to say what audio is doing: the page's console, visible on a tablet. */
let report: (text: string) => void = console.log;

/** Running totals from the worklet (RingPlayer.stats): frames played, frames with sound,
 * underruns (render quanta), dropouts, abrupt dropouts, starved time: of all the program's
 * streams, open and closed (longestMs: the longest of any). */
export const audioStats = { frames: 0, audible: 0, underruns: 0, dropouts: 0, abrupt: 0, starvedMs: 0, longestMs: 0 };
type AudioStats = typeof audioStats;
/** Each dropout as it ended (all streams): when it began (page ms, performance.now()) and how
 * long it lasted (ms), the first 256: a smoke tells a start-up dropout from one in play. */
export const audioDrops: { t: number; ms: number }[] = [];
/** Each open stream's latest totals, and the closed ones' added up. */
const streamStats = new Map<unknown, AudioStats>();
const closedStats: AudioStats = { ...audioStats };

/** A stream's player reported its totals: audioStats is all streams' (issue 970: each report
 * overwrote the others'). */
export function noteStreamStats(stream: unknown, stats: AudioStats) {
  streamStats.set(stream, { ...stats });
  sumStats();
}

/** The stream closed: its totals stay counted. */
export function endStreamStats(stream: unknown) {
  const s = streamStats.get(stream);
  if (!s) return;
  streamStats.delete(stream);
  for (const k of Object.keys(closedStats) as (keyof AudioStats)[]) {
    closedStats[k] = k === "longestMs" ? Math.max(closedStats[k], s[k]) : closedStats[k] + s[k];
  }
  sumStats();
}

function sumStats() {
  Object.assign(audioStats, closedStats);
  for (const s of streamStats.values()) {
    for (const k of Object.keys(audioStats) as (keyof AudioStats)[]) {
      audioStats[k] = k === "longestMs" ? Math.max(audioStats[k], s[k] ?? 0) : audioStats[k] + (s[k] ?? 0);
    }
  }
}
/** ?audiofade=0: play as before fading (a dropout cuts off), for comparison. */
const FADE = new URLSearchParams(location.search).get("audiofade") !== "0";

function context(): AudioContext {
  if (!ctx) {
    // Play like media: on iOS, ignore the ring/silent switch as a video would.
    const session = (navigator as any).audioSession;
    if (session) session.type = "playback";
    ctx = new AudioContext({ sampleRate: 44100, latencyHint: "interactive" });
    ctx.onstatechange = () => {
      reportState(ctx!.state);
      // Every state but "running" (suspended, iOS's "interrupted", closed) stops the ring; the
      // program's queue then drains by the clock (audiostate.ts).
      for (const { counters } of rings.values()) publishAudioState(ctx!.state, counters);
      // Stopped while the page plays (not our suspend: the browser's, an interruption): start it
      // again, after the retry delay (a context that stops again at once doesn't spin: issue 2786).
      if (ctx!.state === "running") ranAgain(ctx!);
      else {
        clearTimeout(stableTimer); // it didn't stay running: the backoff goes on
        stableTimer = undefined;
        if (ran) armRetry();
      }
    };
  }
  return ctx;
}

/** Start audio, in a user gesture's handler (iOS lets it start only there): the start screen's
 * tap (start.ts), before the program has opened its stream. */
export function unlockAudio() {
  resume();
}

function resume() {
  // Not while the page is paused (lifecycle.ts): it resumes the audio itself.
  if (paused) return;
  const c = context();
  if (c.state !== "running") {
    resetRetry(); // a gesture: the next retry, if this one fails too, comes soon
    tryResume(c);
  }
}

/** The audio has run (a gesture started it): from then on resume() needs no gesture, so a context
 * found stopped while the page plays is resumed by itself (keepRunning). */
let ran = false;
/** Retries of resume() while the context isn't running and the page isn't paused (issue 2729: in
 * Safari the context stayed "suspended" after a tab switch for the rest of a run, though the page
 * called resume() on the show and on a click and a key). A resume() may be refused, or never
 * settle (WebKit keeps it waiting while it won't start the audio), and the browser may stop the
 * context itself (iOS's "interrupted", a lost audio device). Each retry asks again, the delay
 * doubling from first to max; any running state, or a pause, ends them. (Tests set the delays.) */
export const audioRetry = { firstMs: 500, maxMs: 8000, stableMs: 10000 };
let retryMs = 0;
let retryTimer: ReturnType<typeof setTimeout> | undefined;
/** Running stableMs again ends a stop: the next stop's retries start from firstMs again (a context
 * that keeps stopping right after it runs is asked ever more slowly, up to maxMs: issue 2786). */
let stableTimer: ReturnType<typeof setTimeout> | undefined;

/** The context's state lines: at most STATE_LINES in STATE_WINDOW_MS, the rest counted (a context
 * that keeps stopping and starting doesn't flood the log: issue 2786). */
const STATE_LINES = 6;
const STATE_WINDOW_MS = 10000;
let stateWindow = -Infinity;
let stateLines = 0;
let stateQuiet = 0;
function reportState(state: string) {
  const now = performance.now();
  if (now - stateWindow > STATE_WINDOW_MS) {
    if (stateQuiet) report(`audio: ${stateQuiet} more state changes not shown`);
    stateWindow = now;
    stateLines = stateQuiet = 0;
  }
  if (stateLines++ < STATE_LINES) report(`audio: ${state}`);
  else stateQuiet++;
}

let refusalReported = false;

// The resume() calls a stuck context collects (a retry's, each gesture's) all settle at once when it
// starts or closes (the Web Audio spec's pending resume promises), so they don't pile up for good.
function tryResume(c: AudioContext) {
  c.resume().then(
    () => {
      if (c.state === "running") ranAgain(c);
    },
    (e) => {
      // Paused or closed: nothing tries again, so nothing to say.
      if (paused || c.state === "closed" || refusalReported) return;
      refusalReported = true; // once per stop: a long interruption refuses every retry
      report(`audio: resume refused (${e?.name ?? e}); trying again until it runs`);
    },
  );
  armRetry();
}

/** The context runs (a resume, ours or the browser's). Paused, it's a resume() still pending from
 * before the pause that WebKit carried out late: silence it again. Else no retry is due; once it
 * has stayed running stableMs, the next stop's first retry comes soon again. */
function ranAgain(c: AudioContext) {
  ran = true;
  if (paused) {
    c.suspend().catch(() => {});
    return;
  }
  clearTimeout(retryTimer);
  retryTimer = undefined;
  if (stableTimer !== undefined) return;
  stableTimer = setTimeout(() => {
    stableTimer = undefined;
    if (c.state !== "running") return;
    retryMs = 0;
    refusalReported = false;
  }, audioRetry.stableMs);
}

/** Retries start over (a gesture, a show) or stop (a pause). */
function resetRetry() {
  clearTimeout(retryTimer);
  retryTimer = undefined;
  retryMs = 0;
}

function armRetry() {
  // (Paused: no retry. keepRunning checks too; the audio tests fail only without both.)
  if (paused || retryTimer !== undefined) return;
  retryMs = retryMs ? Math.min(retryMs * 2, audioRetry.maxMs) : audioRetry.firstMs;
  retryTimer = setTimeout(() => {
    retryTimer = undefined;
    keepRunning();
  }, retryMs);
}

/** The page plays (not paused) and the audio has run: if the context isn't running, resume it. */
function keepRunning() {
  if (paused || !ctx || ctx.state === "closed") return;
  if (ctx.state === "running") return;
  // Before the first gesture's start a resume() can't work (and Chrome warns at each).
  if (!ran) return;
  tryResume(ctx);
}

/** The page is hidden (lifecycle.ts): silence (suspend the context, which also tells the program
 * the ring isn't playing, see onstatechange), or play again. */
let paused = false;
export function setAudioPaused(on: boolean) {
  paused = on;
  if (!ctx) return;
  resetRetry();
  if (on) ctx.suspend().catch(() => {});
  else {
    // (Even if it reads "running": a suspend() still under way ends in "suspended", which
    // onstatechange then resumes. Not keepRunning: a page hidden before the first gesture's start
    // may try here, a refusal then costs nothing, and the retries wait for `ran`.)
    if (ctx.state !== "closed") tryResume(ctx);
  }
}

// Every gesture, not just the first: iOS also suspends audio ("interrupted") for calls and
// for switching apps. touchstart too: the first moment of any touch, before the program's own
// handling (where a browser lets audio start then).
for (const type of ["touchstart", "pointerdown", "pointerup", "touchend", "keydown", "click"]) {
  window.addEventListener(type, resume, { capture: true });
}

/** The program opened its audio stream (host::create_audio_stream): play its ring. Progress
 * and errors go to `log`. */
export async function openAudio(
  memory: WebAssembly.Memory,
  countersAddr: number,
  data: number,
  size: number,
  rate: number,
  channels: number,
  log: (text: string) => void,
) {
  report = log;
  const c = context();
  loaded ??= (async () => {
    const url = URL.createObjectURL(new Blob([processor], { type: "text/javascript" }));
    try {
      await c.audioWorklet.addModule(url);
    } catch (e) {
      loaded = undefined; // the next stream tries again
      throw e;
    } finally {
      URL.revokeObjectURL(url);
    }
  })();
  await loaded;
  if (closedEarly.delete(countersAddr)) {
    // No player ever read it: the program may reuse the ring.
    report(`audio: ring ${hex(countersAddr)} closed before its player was made: released`);
    Atomics.store(new Int32Array(memory.buffer, countersAddr, 4), RELEASED, 1);
    return;
  }
  // The memory as it is now: it only grows, so this view keeps covering the ring.
  const buffer = memory.buffer;
  const node = new AudioWorkletNode(c, "ring-player", {
    numberOfInputs: 0,
    outputChannelCount: [2],
    processorOptions: { memory: buffer, counters: countersAddr, data, size, rate, channels, fade: FADE, tap: TAP },
  });
  node.port.onmessage = (e) => {
    if (e.data.tap) return tapped.push(e.data.tap);
    // (A report on its way when the stream closed: its totals are counted as closed already.)
    if (rings.get(countersAddr)?.node !== node) return;
    for (const [at, ms] of e.data.drops ?? []) {
      if (audioDrops.length < 256) audioDrops.push({ t: Math.round(performance.now() - (c.currentTime - at) * 1000), ms: Math.round(ms) });
    }
    const stats = { ...e.data };
    delete stats.drops;
    noteStreamStats(node, stats);
  };
  node.onprocessorerror = () => report("audio: the player stopped with an error");
  node.connect(c.destination);
  recordAudio(c, node);
  const counters = new Int32Array(buffer, countersAddr, 4);
  rings.set(countersAddr, { counters, node });
  if (paused) await c.suspend();
  // Closed meanwhile: the ring may be another stream's already (RELEASED), not to be touched.
  if (rings.get(countersAddr)?.node !== node) return;
  publishAudioState(c.state, counters);
  if (c.state === "running") ran = true;
  report(`audio: ring ${hex(countersAddr)}: ${rate} Hz, ${channels} ch, context ${c.sampleRate} Hz, ${c.state}` +
    (c.state === "running" ? "" : " (tap to start)"));
  (globalThis as any).audioStats = audioStats;
  (globalThis as any).audioDrops = audioDrops;
  (globalThis as any).audioContext = c; // for tests (tools/dx_web.mjs)
}

/** ?audiotap (tools): every frame the players output, as they output it (after resampling and
 * fading; silence where they starved), lossless. `globalThis.__audioTap(from)` returns the
 * blocks of 8192 frames from block `from` on, as base64 of 16-bit stereo PCM at the context's
 * rate (all players' blocks in arrival order: a program normally has one stream). */
const TAP = new URLSearchParams(location.search).has("audiotap");
const tapped: [Float32Array, Float32Array][] = [];
(globalThis as any).__audioTap = (from = 0, count?: number) => {
  const blocks = tapped.slice(from, count === undefined ? undefined : from + count);
  const pcm = new Int16Array(blocks.length * 8192 * 2);
  let k = 0;
  for (const [l, r] of blocks) {
    for (let i = 0; i < l.length; i++) {
      pcm[k++] = Math.max(-32768, Math.min(32767, Math.round(l[i]! * 32768)));
      pcm[k++] = Math.max(-32768, Math.min(32767, Math.round(r[i]! * 32768)));
    }
  }
  const bytes = new Uint8Array(pcm.buffer);
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { blocks: blocks.length, rate: ctx?.sampleRate ?? 44100, b64: btoa(bin) };
};
/** ?audiorec (tools): the program's sound as it plays, recorded from its first stream (a
 * MediaRecorder on the context; muted output still records); `globalThis.__audioRec()` stops it
 * and returns a data URL (audio/webm). */
let recorder: { dest: MediaStreamAudioDestinationNode; rec: MediaRecorder; parts: Blob[] } | undefined;
function recordAudio(c: AudioContext, node: AudioNode) {
  if (!new URLSearchParams(location.search).has("audiorec")) return;
  if (!recorder) {
    const dest = c.createMediaStreamDestination();
    const rec = new MediaRecorder(dest.stream);
    const parts: Blob[] = [];
    rec.ondataavailable = (e) => parts.push(e.data);
    rec.start(1000);
    recorder = { dest, rec, parts };
    (globalThis as any).__audioRec = () => new Promise<string>((done) => {
      rec.onstop = () => {
        const r = new FileReader();
        r.onload = () => done(r.result as string);
        r.readAsDataURL(new Blob(parts, { type: rec.mimeType }));
      };
      rec.stop();
    });
  }
  node.connect(recorder.dest);
}

/** A ring's address as the program's logs give it (host/src/wasm.rs AudioStream::id). */
const hex = (addr: number) => `0x${(addr >>> 0).toString(16)}`;

/** The program closed the stream whose ring has its counters at `countersAddr` (host's
 * AudioStream dropped): its player stops and leaves the context. */
export function closeAudio(countersAddr: number) {
  const ring = rings.get(countersAddr);
  if (!ring) {
    report(`audio: ring ${hex(countersAddr)} closed before its player was made`);
    closedEarly.add(countersAddr);
    return;
  }
  report(`audio: ring ${hex(countersAddr)} closed (${rings.size - 1} still open)`);
  rings.delete(countersAddr);
  // (Before the stop: once the player has it, it says the ring is free, RELEASED.)
  Atomics.store(ring.counters, RUNNING, 0);
  ring.node.port.postMessage("stop");
  ring.node.disconnect();
  endStreamStats(ring.node);
}
