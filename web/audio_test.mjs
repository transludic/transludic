// Offline checks of the page's audio (audio.ts): the ring player (its AudioWorklet processor,
// run here against a ring in shared memory) and the totals of the program's streams.
// - A stopped player says it's done with the ring (RELEASED), so the program reuses it (issue 963).
// - While the program isn't told it plays (RUNNING 0: a context just resumed, before the page
//   skips what the ring held), the player leaves the ring alone; a skip the page makes while the
//   player renders isn't undone by the player's own read (issue 969).
// - Totals of two streams add up, rather than one stream's report overwriting the other's, and a
//   closed stream's stay counted (issue 970).
// Run: third_party/node22/bin/node web/audio_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

globalThis.location = { search: "" };
globalThis.window = globalThis;
globalThis.addEventListener = () => {};

const dir = mkdtempSync(join(tmpdir(), "audio-test-"));
const ts = async (name) => (await transformWithOxc(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"), `${name}.ts`, { lang: "ts" })).code;
for (const name of ["audio", "audiostate", "resample"]) writeFileSync(join(dir, `${name}.mjs`), (await ts(name)).replace(/"\.\/(\w+)\.js"/g, '"./$1.mjs"'));
const { processor, audioStats, noteStreamStats, endStreamStats } = await import(join(dir, "audio.mjs"));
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
function player() {
  const memory = new SharedArrayBuffer(16 + SIZE);
  const counters = new Int32Array(memory, 0, 4);
  const p = new RingPlayer({ processorOptions: { memory, counters: 0, data: 16, size: SIZE, rate: 44100, channels: 2, fade: false } });
  const out = () => [[new Float32Array(128), new Float32Array(128)]];
  return { p, counters, out };
}

let failed = 0;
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

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
