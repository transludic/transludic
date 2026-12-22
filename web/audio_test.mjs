// Offline checks of the page's audio (audio.ts): the ring player (its AudioWorklet processor,
// run here against a ring in shared memory) and the totals of the program's streams.
// - A stopped player says it's done with the ring (RELEASED), so the program reuses it (issue 963).
// - While the program isn't told it plays (RUNNING 0: a context just resumed, before the page
//   skips what the ring held), the player leaves the ring alone; a skip the page makes while the
//   player renders isn't undone by the player's own read (issue 969).
// - A stream's wait for its first samples (opened before the program feeds it: IHNM's Miles
//   driver probes the Sound Blaster with a 1-sample transfer, then starts its stream seconds later)
//   is no dropout; starving once it has played sound is (issue 1735); nor is a starve while
//   all a stream has played is silence (issue 1880).
// - Totals of two streams add up, rather than one stream's report overwriting the other's, and a
//   closed stream's stay counted (issue 970).
// - A context that isn't running while the page plays is resumed until it runs, gesture or not
//   (issue 2729: Safari left it "suspended" after a tab switch): one the browser stopped
//   ("interrupted"), a resume() that never settles, one refused; never while the page is paused.
// Run: third_party/node22/bin/node web/audio_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

globalThis.location = { search: "" };
globalThis.window = globalThis;
globalThis.addEventListener = () => {};

const dir = mkdtempSync(join(tmpdir(), "audio-test-"));
const ts = async (name) => (await transformWithOxc(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"), `${name}.ts`, { lang: "ts" })).code;
for (const name of ["audio", "audiostate", "resample"]) writeFileSync(join(dir, `${name}.mjs`), (await ts(name)).replace(/"\.\/(\w+)\.js"/g, '"./$1.mjs"'));
// A page's audio for openAudio/closeAudio: a context whose suspend can be held, and nodes.
let suspendGate;
const nodes = [];
let startState = "running";
globalThis.AudioContext = class {
  state = startState; sampleRate = 44100; destination = {};
  audioWorklet = { addModule: async () => {} };
  /** A state change; with `fire` (issue 2729's checks), its statechange event, as a browser sends. */
  set(s) {
    if (this.state === s) return;
    this.state = s;
    // A task, as a browser's event (not a microtask: a resume loop then starves the watchdog).
    if (this.fire) setTimeout(() => this.onstatechange?.(), 0);
  }
  suspend() { this.set("suspended"); return suspendGate ?? Promise.resolve(); }
  resume() { this.set("running"); return Promise.resolve(); }
};
globalThis.AudioWorkletNode = class {
  constructor() { this.port = { postMessage: (m) => (this.posted ??= []).push(m) }; nodes.push(this); }
  connect() {}
  disconnect() {}
};
const { processor, audioStats, noteStreamStats, endStreamStats, openAudio, closeAudio, setAudioPaused, audioRetry } = await import(join(dir, "audio.mjs"));
if (!audioRetry) throw new Error("audio.ts exports no audioRetry");
const { WRITE, READ, RUNNING, RELEASED } = await import(join(dir, "audiostate.mjs"));

// ---- the worklet's processor, with an AudioWorkletGlobalScope's names
let RingPlayer;
globalThis.sampleRate = 44100;
globalThis.currentTime = 0;
new Function("AudioWorkletProcessor", "registerProcessor", processor)(
  class { constructor() { this.port = { postMessage() {} }; } },
  (_, cls) => (RingPlayer = cls),
);

const SIZE = 1 << 16;
function player(fade = false) {
  const memory = new SharedArrayBuffer(16 + SIZE);
  const counters = new Int32Array(memory, 0, 4);
  const p = new RingPlayer({ processorOptions: { memory, counters: 0, data: 16, size: SIZE, rate: 44100, channels: 2, fade } });
  const out = () => [[new Float32Array(128), new Float32Array(128)]];
  return { p, counters, out };
}

/** A tone in the ring's frames [from, from + n) (16-bit stereo). */
function tone(p, from, n) {
  for (let i = from; i < from + n; i++) p.samples[(2 * i) % p.samples.length] = p.samples[(2 * i + 1) % p.samples.length] = Math.round(8000 * Math.sin(i / 7));
}

let failed = 0;
// A check that loops or never settles fails rather than hangs.
setTimeout(() => {
  console.log("FAIL the checks didn't finish in 30 s");
  process.exit(1);
}, 30000).unref();
function test(name, fn) {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}
function assert(c, what) { if (!c) throw new Error(what); }

test("a stopped player releases the ring and reads it no more", () => {
  const { p, counters, out } = player();
  counters[RUNNING] = 1;
  counters[WRITE] = 32768;
  assert(p.process([], out()) === true, "plays");
  assert(counters[RELEASED] === 0, "not released while playing");
  p.port.onmessage({ data: "stop" });
  assert(counters[RELEASED] === 1, "released once stopped");
  const read = counters[READ];
  assert(p.process([], out()) === false && counters[READ] === read, "nothing read after");
});

test("while the program isn't told it plays (RUNNING 0), the ring isn't read", () => {
  const { p, counters, out } = player();
  counters[WRITE] = 32768;
  counters[RUNNING] = 0;
  assert(p.process([], out()) === true, "the player stays");
  assert(counters[READ] === 0, `read ${counters[READ]} bytes of what the page will skip`);
  counters[RUNNING] = 1;
  p.process([], out());
  assert(counters[READ] > 0, "plays once running");
});

test("the page's skip (READ = WRITE) during a render isn't undone by the player's read", () => {
  const { p, counters, out } = player();
  counters[RUNNING] = 1;
  counters[WRITE] = 32768;
  // The page's publishAudioState lands between the player's load of READ and its store.
  const push = p.resampler.push.bind(p.resampler);
  p.resampler.push = (...a) => { Atomics.store(counters, READ, Atomics.load(counters, WRITE)); return push(...a); };
  p.process([], out());
  assert(counters[READ] === 32768, `READ ${counters[READ]}, the skip lost`);
});

for (const fade of [false, true]) test(`the wait for a stream's first samples is no dropout; a starve after is (fade ${fade})`, () => {
  const { p, counters, out } = player(fade);
  counters[RUNNING] = 1;
  globalThis.currentTime = 0;
  for (let i = 0; i < 100; i++, globalThis.currentTime += 128 / 44100) p.process([], out());
  assert(p.stats.underruns === 0 && p.stats.dropouts === 0 && p.stats.frames === 0, `before any samples: ${JSON.stringify(p.stats)}`);
  tone(p, 0, 4096);
  counters[WRITE] = 16384; // 4096 frames, 16-bit stereo
  for (let i = 0; i < 200; i++, globalThis.currentTime += 128 / 44100) p.process([], out());
  assert(p.stats.frames > 0, `played: ${JSON.stringify(p.stats)}`);
  assert(p.stats.dropouts === 1, `the starve after playing counts: ${JSON.stringify(p.stats)}`);
  globalThis.currentTime = 0;
});

// Issue 1880: a stream that has played only silence (COMI's waveOut, fed zeros between the
// blocking network reads of its start) starving is no sound cut off; once it has played sound,
// a starve counts.
for (const fade of [false, true]) test(`a starve while a stream has played only silence is no dropout; after sound it is (fade ${fade})`, () => {
  const { p, counters, out } = player(fade);
  counters[RUNNING] = 1;
  globalThis.currentTime = 0;
  const run = (n) => { for (let i = 0; i < n; i++, globalThis.currentTime += 128 / 44100) p.process([], out()); };
  for (let k = 1; k <= 3; k++) { counters[WRITE] = 16384 * k; run(200); } // zeros, starving between
  assert(p.stats.frames > 0 && p.stats.audible === 0, `played silence: ${JSON.stringify(p.stats)}`);
  assert(p.stats.underruns === 0 && p.stats.dropouts === 0, `silence starving: ${JSON.stringify(p.stats)}`);
  tone(p, 3 * 4096, 4096);
  counters[WRITE] = 16384 * 4;
  run(200);
  assert(p.stats.audible > 0, `played sound: ${JSON.stringify(p.stats)}`);
  assert(p.stats.underruns > 0 && p.stats.dropouts === 1, `the starve after sound counts: ${JSON.stringify(p.stats)}`);
  globalThis.currentTime = 0;
});

test("two streams' totals add up; a closed stream's stay", () => {
  const stats = (dropouts, longestMs) => ({ frames: 100, audible: 50, underruns: dropouts, dropouts, abrupt: 0, starvedMs: 10, longestMs });
  const [music, effects] = [{}, {}];
  noteStreamStats(music, stats(3, 5));
  noteStreamStats(effects, stats(1, 9));
  noteStreamStats(music, stats(4, 5));
  assert(audioStats.dropouts === 5 && audioStats.frames === 200, `dropouts ${audioStats.dropouts}, frames ${audioStats.frames}`);
  assert(audioStats.longestMs === 9, `longest ${audioStats.longestMs}`);
  endStreamStats(effects);
  noteStreamStats(music, stats(6, 5));
  assert(audioStats.dropouts === 7 && audioStats.longestMs === 9, `after a close: dropouts ${audioStats.dropouts}, longest ${audioStats.longestMs}`);
});

const settle = () => new Promise((ok) => setTimeout(ok, 0));
const wasmMemory = { buffer: new SharedArrayBuffer(1 << 16) };
const counters = (addr) => new Int32Array(wasmMemory.buffer, addr, 4);

await (async () => {
  // Issue 963: a stream closed before its player was made: the ring is released at once.
  const addr = 1024;
  const opening = openAudio(wasmMemory, addr, addr + 16, 4096, 44100, 2, () => {});
  closeAudio(addr);
  await opening;
  test("a stream closed before its player was made releases its ring", () => assert(counters(addr)[RELEASED] === 1, "RELEASED"));
})();

await (async () => {
  // Issue 970: a stats report on its way as the stream closed doesn't count it twice.
  const addr = 2048;
  await openAudio(wasmMemory, addr, addr + 16, 4096, 44100, 2, () => {});
  const node = nodes.at(-1);
  const before = audioStats.dropouts;
  node.port.onmessage({ data: { frames: 0, audible: 0, underruns: 0, dropouts: 5, abrupt: 0, starvedMs: 0, longestMs: 0 } });
  closeAudio(addr);
  node.port.onmessage({ data: { frames: 0, audible: 0, underruns: 0, dropouts: 6, abrupt: 0, starvedMs: 0, longestMs: 0 } });
  test("a closed stream's late report is ignored", () => assert(audioStats.dropouts === before + 5, `dropouts +${audioStats.dropouts - before}`));
})();

await (async () => {
  // Issue 963: closed while openAudio waited on the suspend (a paused page): the ring, maybe
  // another stream's by then, isn't touched.
  const addr = 3072;
  setAudioPaused(true);
  let open;
  suspendGate = new Promise((ok) => (open = ok));
  const opening = openAudio(wasmMemory, addr, addr + 16, 4096, 44100, 2, () => {});
  await settle();
  closeAudio(addr);
  const c = counters(addr);
  c[WRITE] = 4096; c[READ] = 0; c[RUNNING] = 7; // (the next stream's, say)
  open();
  await opening;
  suspendGate = undefined;
  setAudioPaused(false);
  test("a stream closed during openAudio's suspend: its ring left alone", () =>
    assert(c[READ] === 0 && c[RUNNING] === 7, `READ ${c[READ]}, RUNNING ${c[RUNNING]}`));
})();

await (async () => {
  // Issue 1668: each open and close names its ring as the program's waveOut/dsound traces do
  // (AudioStream::id), so a hosted log shows which stream a starving player is.
  const addr = 0x4100;
  const lines = [];
  await openAudio(wasmMemory, addr, addr + 16, 4096, 22050, 2, (t) => lines.push(t));
  closeAudio(addr);
  const early = 0x5100;
  const opening = openAudio(wasmMemory, early, early + 16, 4096, 22050, 2, (t) => lines.push(t));
  closeAudio(early);
  await opening;
  test("open and close lines name the ring", () => {
    assert(lines.some((l) => l.startsWith("audio: ring 0x4100: 22050 Hz")), lines.join(" | "));
    assert(lines.some((l) => l.startsWith("audio: ring 0x4100 closed (")), lines.join(" | "));
    assert(lines.some((l) => l === "audio: ring 0x5100 closed before its player was made"), lines.join(" | "));
    assert(lines.some((l) => l.startsWith("audio: ring 0x5100 closed before its player was made: released")), lines.join(" | "));
  });
})();

await (async () => {
  // Issue 2729: the context stopped or stuck while the page plays, and no gesture follows.
  Object.assign(audioRetry, { firstMs: 5, maxMs: 20, stableMs: 30 });
  const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const addr = 0x6100;
  const lines = [];
  await openAudio(wasmMemory, addr, addr + 16, 4096, 22050, 2, (t) => lines.push(t));
  const c = globalThis.audioContext;
  c.fire = true;
  setAudioPaused(false);
  await sleep(30);

  // The browser stops it itself (iOS's "interrupted", a lost output device): no gesture follows.
  c.set("interrupted");
  await sleep(60);
  test("a context the browser stopped while the page plays runs again by itself", () => assert(c.state === "running", c.state));

  // The return from a hidden tab: the first resume() never settles (WebKit keeps it waiting).
  setAudioPaused(true);
  let calls = 0;
  c.resume = function () {
    calls++;
    if (calls === 1) return new Promise(() => {});
    this.set("running");
    return Promise.resolve();
  };
  setAudioPaused(false);
  await sleep(60);
  test("a resume that never settles is asked again", () => assert(c.state === "running" && calls >= 2, `${c.state}, ${calls} calls`));

  // ... or is refused the first time.
  setAudioPaused(true);
  calls = 0;
  c.resume = function () {
    calls++;
    if (calls === 1) return Promise.reject(Object.assign(new Error("not allowed"), { name: "NotAllowedError" }));
    this.set("running");
    return Promise.resolve();
  };
  setAudioPaused(false);
  await sleep(60);
  test("a refused resume is asked again", () => assert(c.state === "running" && calls >= 2, `${c.state}, ${calls} calls`));

  // Paused (a hidden page): the browser's stop isn't undone, nor retried, until the page shows.
  setAudioPaused(true);
  calls = 0;
  c.set("interrupted");
  await sleep(60);
  test("no resume while the page is paused", () => assert(c.state === "interrupted" && calls === 0, `${c.state}, ${calls} calls`));
  setAudioPaused(false);
  await sleep(60);
  test("...and it runs once the page shows", () => assert(c.state === "running", c.state));

  // A resume() WebKit held from before a pause, carried out once the page is hidden.
  let late;
  c.resume = function () {
    return new Promise((ok) => (late = () => (this.set("running"), ok())));
  };
  c.set("interrupted");
  await sleep(10);
  setAudioPaused(true);
  await sleep(10);
  late();
  await sleep(30);
  test("a resume carried out while the page is paused is silenced again", () => assert(c.state === "suspended", c.state));
  delete c.resume;
  setAudioPaused(false);
  await sleep(60);

  // Issue 2786: a context that stops again right after each resume isn't asked in a loop, nor
  // logged line by line.
  assert(c.state === "running", `flapping setup: ${c.state}`);
  calls = 0;
  c.resume = function () {
    calls++;
    this.set("running");
    setTimeout(() => this.set("interrupted"), 1);
    return Promise.resolve();
  };
  c.set("interrupted");
  await sleep(300);
  const stateLines = lines.filter((l) => /^audio: (running|interrupted|suspended)$/.test(l)).length;
  // 300 ms at retries of 5, 10, 20, 20, ... ms: about 16 asks. State lines: at most 6 in the
  // 10 s window this whole block runs in.
  test("a context that keeps stopping is asked at the retry delay", () => assert(calls >= 3 && calls <= 25, `${calls} calls`));
  test("...and its state lines are capped", () => assert(stateLines <= 6, `${stateLines} lines: ${lines.slice(0, 12).join(" | ")}`));
  delete c.resume;

  // A pause and a show start the retries over: the first retry after a show comes at firstMs, not
  // at the delay a long stop had reached.
  setAudioPaused(true);
  setAudioPaused(false);
  await sleep(60);
  Object.assign(audioRetry, { firstMs: 4, maxMs: 500 });
  calls = 0;
  let stuck = true;
  c.resume = function () {
    calls++;
    if (stuck) return new Promise(() => {});
    this.set("running");
    return Promise.resolve();
  };
  c.set("interrupted");
  // Retries at 4, 12, 28, 60, 124, 252, 508 ms; the 7th arms the 500 ms delay.
  for (let t = 0; calls < 7 && t < 2000; t += 2) await sleep(2);
  setAudioPaused(true);
  await sleep(5);
  stuck = false;
  calls = 0;
  c.resume = function () {
    // The show's own resume() never settles (WebKit); the retry's runs.
    if (calls++ === 0) return new Promise(() => {});
    this.set("running");
    return Promise.resolve();
  };
  setAudioPaused(false);
  await sleep(100);
  test("after a show the first retry comes soon, not at the long stop's delay", () => assert(c.state === "running", `${c.state}, ${calls} calls`));
  delete c.resume;
  Object.assign(audioRetry, { firstMs: 5, maxMs: 20 });
  closeAudio(addr);
})();

await (async () => {
  // Issue 2729, a fresh page: the context starts only at a gesture (iOS, Safari), which the
  // statechange tells, and is then resumed by itself after a stop like any other.
  startState = "suspended";
  const audio = await import(pathToFileURL(join(dir, "audio.mjs")).href + "?fresh");
  Object.assign(audio.audioRetry, { firstMs: 5, maxMs: 20, stableMs: 30 });
  const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
  const addr = 0x7100;
  const before = globalThis.audioContext;
  await audio.openAudio(wasmMemory, addr, addr + 16, 4096, 22050, 2, () => {});
  const c = globalThis.audioContext;
  test("a fresh page's context starts suspended", () => assert(c !== before && c.state === "suspended", `${c === before ? "the old context" : c.state}`));
  c.fire = true;
  let calls = 0;
  c.resume = function () {
    calls++;
    if (!this.gesture) return Promise.reject(Object.assign(new Error("not allowed"), { name: "NotAllowedError" }));
    // The start shows in the statechange; the promise itself settles only later (WebKit).
    this.set("running");
    return new Promise(() => {});
  };
  c.set("interrupted");
  await sleep(60);
  test("before the first gesture's start, no resume by itself", () => assert(c.state === "interrupted" && calls === 0, `${c.state}, ${calls} calls`));
  c.gesture = true;
  audio.unlockAudio();
  await sleep(10);
  c.set("interrupted");
  await sleep(60);
  test("once a gesture started it, a stop is resumed by itself", () => assert(c.state === "running" && calls >= 2, `${c.state}, ${calls} calls`));
  audio.closeAudio(addr);
  startState = "running";
})();

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
