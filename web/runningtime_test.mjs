// Offline checks of the page's running time (runningtime.ts; deusex-web issue 2619): a page-side wait
// that decides for good counts only the time the page ran, so a page frozen (its browser process
// suspended) or hidden while it waits doesn't use it up, and a wait ends late, never early. Its users'
// deadlines (gpuloss.ts) are checked in gpuloss_test.mjs section 9.
// Run: third_party/node22/bin/node web/runningtime_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "runningtime-test-"));
const ts = async (name) => {
  const src = readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8");
  writeFileSync(join(dir, `${name}.js`), (await transformWithOxc(src, `${name}.ts`, { lang: "ts" })).code);
};
await ts("runningtime");
// The page's document and window, there before runningtime.ts loads: its hide count (pageHides)
// listens to them from then on, as on the page.
const listeners = new Map();
const on = (type, f) => (listeners.get(type) ?? listeners.set(type, []).get(type)).push(f);
const fire = (type) => (listeners.get(type) ?? []).forEach((f) => f());
const doc = { visibilityState: "visible", addEventListener: on };
Object.assign(globalThis, { document: doc, window: { addEventListener: on }, addEventListener: on, location: { search: "", href: "http://x/" } });
const { RunningTime, afterRunning, pageRunning, pageEnv, pageHides, hideCounter, STEP_MS } = await import(join(dir, "runningtime.js"));

// ---- a fake page: time moves by hand, intervals run when it does
function env({ running = true } = {}) {
  const e = {
    t: 0, timers: new Map(), next: 1,
    now: () => e.t,
    running: () => running,
    hideCount: 0,
    hides: () => e.hideCount,
    setRunning: (r) => (running = r),
    setInterval: (f, ms) => { const id = e.next++; e.timers.set(id, { f, ms, due: e.t + ms }); return id; },
    clearInterval: (id) => e.timers.delete(id),
  };
  // Hidden and shown again with no timer run between (Safari runs none in a hidden tab).
  e.hideUnseen = (ms) => {
    e.hideCount++;
    e.t += ms;
    for (const tm of e.timers.values()) tm.due = Math.max(tm.due, e.t);
  };
  e.advance = async (ms) => {
    const end = e.t + ms;
    while (true) {
      let first;
      for (const [id, tm] of e.timers) if (tm.due <= end && (!first || tm.due < first[1].due)) first = [id, tm];
      if (!first) break;
      e.t = first[1].due;
      first[1].due += first[1].ms;
      first[1].f();
      await new Promise((r) => setImmediate(r));
    }
    e.t = end;
    await new Promise((r) => setImmediate(r));
  };
  return e;
}

assert.equal(STEP_MS, 250);
{
  // RunningTime: the page's running time counts, a hidden page's doesn't, a jump counts one step.
  const e = env(), r = new RunningTime(e);
  e.t = 200;
  assert.equal(r.check(), 200);
  e.t = 300_000;
  assert.equal(r.check(), 200 + STEP_MS, "a jump counts at most STEP_MS");
  e.setRunning(false);
  e.t = 300_100;
  assert.equal(r.check(), 450, "hidden or paused time doesn't count");
  e.setRunning(true);
  e.t = 300_150;
  assert.equal(r.check(), 450, "the first check after the page shows counts nothing: it didn't run at the last");
  e.t = 300_350;
  assert.equal(r.check(), 650, "then from that check on");
  e.t = 300_100;
  assert.equal(r.check(), 650, "a clock read that goes back counts nothing");
  e.t = 300_200;
  assert.equal(r.check(), 750, "and the next counts from that read");
}
{
  // Edge accrual (review of eed4529dc): hidden, the tab's interval throttled to a check a second,
  // then visible: the step across the show counts none of the hidden second.
  const e = env(), r = new RunningTime(e);
  e.t = 250;
  assert.equal(r.check(), 250);
  e.setRunning(false);
  e.t = 1250;
  assert.equal(r.check(), 250, "hidden at the check: nothing");
  e.t = 2250;
  e.setRunning(true);
  assert.equal(r.check(), 250, "hidden at the last check, visible now: nothing of the throttled second");
  e.t = 2500;
  assert.equal(r.check(), 500, "running at both: the step counts");
  // Hidden between two checks and back before the second: both checks saw it run, so the step counts
  // (at most STEP_MS): it ends late at worst, never early.
  e.setRunning(false);
  e.setRunning(true);
  e.t = 2750;
  assert.equal(r.check(), 750);
  // Made hidden: nothing counts until two checks in a row see it run.
  const h = env({ running: false }), rh = new RunningTime(h);
  h.t = 1000;
  h.setRunning(true);
  assert.equal(rh.check(), 0, "made hidden, shown by the first check: nothing");
  h.t = 1250;
  assert.equal(rh.check(), 250);
}
{
  // A hide no check saw (ffp-owner's review of 07db6c349): a visible check, the page hidden with no
  // timer run (Safari; Chrome's intensive throttling, its back/forward cache), shown, then a check:
  // both checks found it running, but the step across the hide counts nothing.
  const e = env(), r = new RunningTime(e);
  e.t = 250;
  assert.equal(r.check(), 250);
  e.hideCount++;
  e.t = 100_250;
  assert.equal(r.check(), 250, "a step across an unseen hide counts nothing");
  e.t = 100_500;
  assert.equal(r.check(), 500, "the next step counts");
  // Hides before the running time began don't matter.
  const z = env();
  z.hideCount = 3;
  const rz = new RunningTime(z);
  z.t = 250;
  assert.equal(rz.check(), 250, "hides before it was made count nothing against it");
  // afterRunning across an unseen hide: one step late, never early.
  const a = env();
  let fired = false;
  afterRunning(a, 1000).done.then(() => (fired = true));
  await a.advance(750);
  a.hideUnseen(60_000);
  await a.advance(0);
  assert.equal(fired, false, "750 ms, and the step across the hide counts nothing");
  await a.advance(250);
  assert.equal(fired, true, "one step late");
}
{
  // hideCounter: a visibilitychange to hidden, a freeze, a pagehide each count; a show doesn't.
  const l = new Map();
  const add = (type, f) => (l.get(type) ?? l.set(type, []).get(type)).push(f);
  const fireTo = (type) => (l.get(type) ?? []).forEach((f) => f());
  const d = { visibilityState: "visible", addEventListener: add };
  const n = hideCounter(d, { addEventListener: add });
  assert.equal(n(), 0);
  d.visibilityState = "hidden";
  fireTo("visibilitychange");
  assert.equal(n(), 1, "hidden");
  d.visibilityState = "visible";
  fireTo("visibilitychange");
  assert.equal(n(), 1, "a show isn't a hide");
  fireTo("freeze");
  assert.equal(n(), 2, "Chrome's freeze");
  fireTo("pagehide");
  assert.equal(n(), 3, "pagehide (the back/forward cache)");
  assert.equal(hideCounter(undefined, undefined)(), 0, "no document or window (a worker, node): none");
  // The page's own (pageHides, pageEnv.hides): listening to the page's document and window.
  assert.equal(pageEnv.hides, pageHides);
  const h0 = pageHides();
  doc.visibilityState = "hidden";
  fire("visibilitychange");
  doc.visibilityState = "visible";
  fire("visibilitychange");
  assert.equal(pageHides(), h0 + 1, "the page's visibilitychange");
  fire("freeze");
  fire("pagehide");
  assert.equal(pageHides(), h0 + 3, "the page's freeze and pagehide");
}
{
  // afterRunning: done after `ms` of running time; its check stops then, or when cancelled.
  const e = env();
  let fired = false;
  afterRunning(e, 1000).done.then(() => (fired = true));
  await e.advance(750);
  assert.equal(fired, false);
  await e.advance(250);
  assert.equal(fired, true, "after 1000 ms of running time");
  assert.equal(e.timers.size, 0, "its check stops");
  const e2 = env();
  let fired2 = false;
  const w2 = afterRunning(e2, 1000);
  w2.done.then(() => (fired2 = true));
  w2.cancel();
  assert.equal(e2.timers.size, 0);
  await e2.advance(5000);
  assert.equal(fired2, false, "cancelled");
  // Its checks are STEP_MS apart.
  const e3 = env();
  afterRunning(e3, 1000);
  assert.deepEqual([...e3.timers.values()].map((t) => t.ms), [STEP_MS]);
}
{
  // afterRunning across a hide: the hidden minute and the first step after the show don't count, so
  // the wait ends one step late, never early.
  const e = env();
  let fired = false;
  afterRunning(e, 1000).done.then(() => (fired = true));
  await e.advance(500);
  e.setRunning(false);
  await e.advance(60_000);
  assert.equal(fired, false, "hidden time doesn't count");
  e.setRunning(true);
  await e.advance(500);
  assert.equal(fired, false, "500 + 250 ms counted: the step across the show is lost");
  await e.advance(250);
  assert.equal(fired, true, "1000 ms of running time, one step late");
}
{
  // A page frozen while it waits: the clock jumps and the due check fires once when it wakes; the
  // jump counts one step.
  const e = env();
  let fired = false;
  afterRunning(e, 1000).done.then(() => (fired = true));
  await e.advance(250);
  e.t += 357_000;
  for (const tm of e.timers.values()) tm.due = Math.max(tm.due, e.t);
  await e.advance(0);
  assert.equal(fired, false, "a 357 s freeze counts STEP_MS");
  await e.advance(500);
  assert.equal(fired, true);
}
{
  // pageRunning: visible, and the program not paused (lifecycle.ts pauseState).
  const saved = { document: globalThis.document, pauseState: globalThis.pauseState };
  try {
    delete globalThis.document;
    delete globalThis.pauseState;
    assert.equal(pageRunning(), true, "no document (a worker, node): runs");
    globalThis.document = { visibilityState: "hidden" };
    assert.equal(pageRunning(), false, "hidden");
    globalThis.document = { visibilityState: "visible" };
    assert.equal(pageRunning(), true);
    globalThis.pauseState = () => ({ paused: true });
    assert.equal(pageRunning(), false, "the program paused (the menu, a harness)");
    globalThis.pauseState = () => ({ paused: false });
    assert.equal(pageRunning(), true);
    globalThis.document = { visibilityState: "hidden" };
    assert.equal(pageRunning(), false, "hidden though not paused");
    // pageEnv: the page's own clock, state and timers.
    assert.equal(pageEnv.running(), false, "pageEnv: pageRunning");
    globalThis.document = { visibilityState: "visible" };
    assert.equal(pageEnv.running(), true);
    const t0 = performance.now(), t1 = pageEnv.now();
    assert.ok(t1 >= t0 && t1 - t0 < 1000, "pageEnv.now is performance.now()");
    let ticks = 0;
    const id = pageEnv.setInterval(() => ticks++, 1);
    await new Promise((r) => setTimeout(r, 30));
    pageEnv.clearInterval(id);
    const after = ticks;
    await new Promise((r) => setTimeout(r, 30));
    assert.ok(after > 0 && ticks === after, "pageEnv's interval runs, and stops when cleared");
  } finally {
    for (const [k, v] of Object.entries(saved)) if (v === undefined) delete globalThis[k]; else globalThis[k] = v;
  }
}

{
  // lifecycle.ts's pause, through its globalThis.pauseState (the contract pageRunning reads): paused,
  // the page doesn't run. A rename of pauseState or its `paused` fails here.
  writeFileSync(join(dir, "audio.js"), "export function setAudioPaused() {}\n");
  await ts("pauseclock");
  await ts("lifecycle");
  const { Pause } = await import(join(dir, "lifecycle.js"));
  globalThis.document = doc;
  doc.visibilityState = "visible";
  const pause = new Pause(() => {});
  assert.equal(pageRunning(), true);
  globalThis.pauseGame(true);
  assert.equal(pause.paused, true);
  assert.equal(pageRunning(), false, "lifecycle.ts paused: the page doesn't run");
  globalThis.pauseGame(false);
  assert.equal(pageRunning(), true);
  doc.visibilityState = "hidden";
  fire("visibilitychange");
  assert.equal(pause.paused, true, "lifecycle.ts pauses a hidden page");
  doc.visibilityState = "visible";
  assert.equal(pageRunning(), false, "paused for the hide until lifecycle.ts sees the show");
  fire("visibilitychange");
  assert.equal(pageRunning(), true);
}

console.log("runningtime_test: ok");
process.exit(0);
