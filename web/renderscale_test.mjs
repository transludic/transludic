// Offline checks of the automatic render scale's step-down (renderscale.ts watchScale): the next
// start draws one step smaller only when frames are late and the program itself isn't why. Its
// waits inside the program (gl_run's guestWaitMs: blocked on another of its threads, or in a timed
// wait) count with its work: a threaded OpenGL game that waits for its own worker isn't held up by
// the GPU (issue 2739).
// Run: third_party/node22/bin/node web/renderscale_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const stored = new Map();
globalThis.localStorage = {
  getItem: (k) => stored.get(k) ?? null,
  setItem: (k, v) => stored.set(k, v),
  removeItem: (k) => stored.delete(k),
};
let clock = 1;
Object.defineProperty(performance, "now", { value: () => clock });

const dir = mkdtempSync(join(tmpdir(), "renderscale-test-"));
const { code } = await transformWithOxc(readFileSync(new URL("./renderscale.ts", import.meta.url), "utf8"), "renderscale.ts", { lang: "ts" });
writeFileSync(join(dir, "renderscale.mjs"), code);
const { watchScale } = await import(join(dir, "renderscale.mjs"));

/** 70 s of a game drawing at 3x under a 60 fps cap (16.7 ms a frame), a frame every `gap` ms with
 * `args()` as the hook's arguments: the scale stored for the next start (undefined: unchanged). */
function next(gap, args) {
  stored.clear();
  clock = 1;
  const watch = watchScale("game", 60, () => ({ width: 1920, dataset: { width: "640" } }), () => {});
  while (clock < 70_000) {
    watch(...args());
    clock += gap;
  }
  return stored.get("theseus-res-auto-game");
}

const cases = [
  // [name, what the next start's scale must be, frame gap (ms), the hook's (workerMs, guestWaitMs)]
  ["late frames, the program idle: the GPU's fault, a step down", "2", 25, () => [3, 0]],
  ["late frames, waiting for the program's own worker: no step", undefined, 25, () => [3, 21]],
  ["late frames, waits as long as the frame and no work at all: no step", undefined, 25, () => [0, 24]],
  ["late frames, a short wait: still the GPU's fault, a step down", "2", 25, () => [3, 2]],
  ["late frames, the program's own work: no step", undefined, 25, () => [22, 0]],
  ["frames on time: no step", undefined, 16.7, () => [3, 0]],
  // A module built before guestWaitMs: judged by its work alone.
  ["an older module, the program idle: a step down", "2", 25, () => [3]],
  ["an older module, busy: no step", undefined, 25, () => [22]],
  ["a module that reports no times: a step down", "2", 25, () => [undefined]],
];
let failed = 0;
for (const [name, want, gap, args] of cases) {
  try {
    assert.equal(next(gap, args), want);
    console.log(`ok: ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAILED: ${name}: next start's scale ${e.actual}, expected ${e.expected}`);
  }
}
if (failed) {
  console.log(`renderscale_test: ${failed} of ${cases.length} failed`);
  process.exit(1);
}
console.log(`renderscale_test: ${cases.length} ok`);
