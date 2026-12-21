// Offline checks of the program's clock across a pause (pauseclock.ts, lifecycle.ts; deusex-web
// issue 2512): every worker's clock stands still from the moment the program stops to the resume,
// and goes on from there at the resume, so no worker's clock is held still after it, and the
// program's workers and the page's ticker agree about the time.
// Run: third_party/node22/bin/node web/pauseclock_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "pauseclock-test-"));
const ts = async (name, edit = (s) => s) => {
  const src = edit(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"));
  writeFileSync(join(dir, `${name}.mjs`), (await transformWithOxc(src, `${name}.ts`, { lang: "ts" })).code);
};
await ts("pauseclock");
// The page's pause, its audio left out (a stub).
writeFileSync(join(dir, "audio.mjs"), "export function setAudioPaused() {}\n");
await ts("lifecycle", (s) => s.replace('"./audio.js"', '"./audio.mjs"').replace('"./pauseclock.js"', '"./pauseclock.mjs"'));
const clockMod = await import(join(dir, "pauseclock.mjs"));
const { pausedNow, programTime, newClock, freeze, resume, SHIFT, FROZEN } = clockMod;

// One machine time (ms since the epoch) that the page and the workers read, each from its own
// time origin, as performance.now() does.
let real = 1_800_000_000_000;
const PAGE = real - 300; // the page started first,
const PROGRAM = real - 200; // then the program's worker,
const THREAD = real - 100; // then a thread's.
const at = (origin) => () => real - origin;

function page(search = "") {
  const lists = new Map();
  const on = (type, f) => (lists.get(type) ?? lists.set(type, []).get(type)).push(f);
  const doc = { visibilityState: "visible", addEventListener: on };
  Object.assign(globalThis, {
    document: doc,
    window: { addEventListener: on },
    location: { search },
  });
  Object.defineProperty(globalThis, "performance", { value: { timeOrigin: PAGE, now: at(PAGE) }, configurable: true });
  return {
    doc,
    fire: (type) => (lists.get(type) ?? []).forEach((f) => f()),
  };
}
const { Pause } = await import(join(dir, "lifecycle.mjs"));

/** The program's two workers' clocks (worker.ts: the program's own and a thread's), and the page's
 * ticker's reading (host.ts). */
function program(clock) {
  return {
    main: pausedNow(clock, at(PROGRAM), 0, PROGRAM),
    thread: pausedNow(clock, at(THREAD), THREAD - PROGRAM, PROGRAM),
    ticker: () => programTime(clock, real - PAGE + (PAGE - PROGRAM), PAGE - PROGRAM),
  };
}
const near = (a, b, why) => assert.ok(Math.abs(a - b) <= 1, `${why}: ${a}, expected ${b}`);

// A tab switch while a thread runs on: Hitman Blood Money's (issue 2512). The page hides, the
// program stops at a held call (its frame), a thread keeps reading the clock, and the program's
// worker, blocked, reads it once a second for 10 s (host/src/wasm.rs send_sync_buf). Shown again
// 20 s later, every clock goes on from where the program stopped: before the fix the thread's
// clock stood still for 20 s after the show and the program's for 10 s (a still picture).
{
  const p = page();
  const pause = new Pause(() => {});
  const w = program(pause.clock);
  const t0 = w.main();
  near(w.thread(), t0, "the thread's clock is the program's");
  real += 1000;
  near(w.main() - t0, 1000, "running");
  p.doc.visibilityState = "hidden";
  p.fire("visibilitychange");
  real += 50;
  const stopped = w.main();
  assert.equal(pause.hold(() => {}, true), true, "the frame is held: the program stops");
  const during = [];
  for (let i = 0; i < 200; i++) {
    real += 100;
    during.push(w.thread());
    if (i % 10 === 0 && i < 100) during.push(w.main());
    during.push(w.ticker());
  }
  for (const t of during) near(t, stopped, "the clock stands still while paused");
  p.doc.visibilityState = "visible";
  p.fire("visibilitychange");
  real += 100;
  near(w.main(), stopped + 100, "the program's clock goes on at the show");
  near(w.thread(), stopped + 100, "the thread's clock goes on at the show");
  near(w.ticker(), stopped + 100, "the ticker's too");
  real += 5000;
  near(w.main(), stopped + 5100, "the program's clock keeps time");
  near(w.thread(), stopped + 5100, "the thread's too");
  near(pause.clock[SHIFT], 20000, "the shift is the time stopped");
  assert.equal(pause.clock[FROZEN], 0);
  assert.equal(globalThis.pauseState().pausedMs, pause.clock[SHIFT]);
}

// Pauses add up; a pause in which the program never stopped (nothing held: it asked the page
// nothing) shifts nothing, and its clock ran on through it.
{
  const p = page();
  const pause = new Pause(() => {});
  const w = program(pause.clock);
  const t0 = w.main();
  for (let i = 0; i < 2; i++) {
    p.doc.visibilityState = "hidden";
    p.fire("visibilitychange");
    pause.hold(() => {}, false); // a log line: the program goes on
    pause.hold(() => {}, true);
    real += 7000;
    w.thread();
    p.doc.visibilityState = "visible";
    p.fire("visibilitychange");
  }
  near(pause.clock[SHIFT], 14000, "two pauses of 7 s");
  near(w.main(), t0, "no time passed while stopped");
  p.doc.visibilityState = "hidden";
  p.fire("visibilitychange");
  real += 3000;
  near(w.thread(), t0 + 3000, "not stopped: the clock runs");
  p.doc.visibilityState = "visible";
  p.fire("visibilitychange");
  near(pause.clock[SHIFT], 14000, "nothing held, nothing shifted");
  real += 10;
  near(w.main(), t0 + 3010, "the program's clock agrees");
}

// The resume's two steps: the shift grows before the clock runs again, and a reader between them
// still reads the stopped time, never that time less the pause.
{
  const clock = newClock(PAGE);
  const w = program(clock);
  const t0 = w.main();
  const since = freeze(clock, real - PAGE);
  real += 4000;
  Atomics.add(clock, SHIFT, 4000); // resume's first step
  near(w.thread(), t0, "between the steps: the stopped time");
  near(w.ticker(), t0, "the ticker's too");
  Atomics.sub(clock, SHIFT, 4000);
  assert.equal(resume(clock, since, real - PAGE), 4000);
  real += 1;
  near(w.main(), t0 + 1, "after: on from there");
}

// A worker reading the stopped clock waits a little at each read (no spinning through a pause),
// and never long: the page's resume is the only way out of a pause, and a read is no place to hang.
{
  const clock = newClock(PAGE);
  const w = program(clock);
  freeze(clock, real - PAGE);
  const start = Date.now();
  for (let i = 0; i < 20; i++) w.thread();
  const ms = Date.now() - start;
  assert.ok(ms >= 10 && ms < 2000, `20 stopped reads took ${ms} ms`);
}

// ?nopause: no shift, no stop (the workers get no clock then; the page's clock is left alone).
{
  const p = page("?nopause");
  const pause = new Pause(() => {});
  assert.equal(pause.enabled, false);
  pause.set("test", true);
  pause.hold(() => {}, true);
  real += 2000;
  pause.set("test", false);
  assert.equal(pause.clock[SHIFT], 0);
  assert.equal(pause.clock[FROZEN], 0);
  void p;
}

// The workers read this clock, not one of their own (worker.ts): the program's worker and its
// threads alike.
{
  const src = readFileSync(new URL("./worker.ts", import.meta.url), "utf8");
  assert.equal(src.match(/performance\.now = pausedNow\(/g)?.length, 2, "both workers' clocks are pausedNow");
  assert.ok(!/paused\[0\]/.test(src), "no worker subtracts the shift by itself");
  const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
  assert.ok(/programTime\(this\.pause\.clock/.test(host), "the ticker reads the same clock");
}

console.log("pauseclock: ok");
