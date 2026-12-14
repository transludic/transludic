// Offline check of wheel.ts (deusex-web issue 1796): one wheel click is one notch whatever the
// browser reports for it (Chrome 100 px, Firefox 3 lines, a page), and a trackpad's small deltas
// add up to notches.
// Run: third_party/node22/bin/node web/wheel_test.mjs (needs web/node_modules: vite's oxc transform)
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const dir = mkdtempSync(join(tmpdir(), "wheel-test-"));
writeFileSync(join(dir, "wheel.mjs"), (await transformWithOxc(readFileSync(new URL("./wheel.ts", import.meta.url), "utf8"), "wheel.ts", { lang: "ts" })).code);
const { WheelNotches, discreteWheel } = await import(join(dir, "wheel.mjs"));
// host.ts's onwheel takes its notches from WheelNotches (not its own pixel count).
// deltaMode is read before deltaY: Firefox reports a wheel in lines only to a page that asks for
// deltaMode first; read the other way, it reports pixels (~57 px, under half a notch).
const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
assert.match(host, /const mode = e\.deltaMode;\s*const notches = -this\.wheelNotches\.take\(e\.deltaY, mode, discreteWheel\(e, mode\)\)/);

const clicks = (deltaY, mode, n) => { const w = new WheelNotches(); return Array.from({ length: n }, () => w.take(deltaY, mode)); };
assert.deepEqual(clicks(100, 0, 4), [1, 1, 1, 1], "Chrome on Windows: 100 px a click");
assert.deepEqual(clicks(-100, 0, 2), [-1, -1], "and up");
assert.deepEqual(clicks(3, 1, 3), [1, 1, 1], "Firefox: 3 lines a click");
assert.deepEqual(clicks(1, 2, 2), [1, 1], "a page a click");
assert.deepEqual(clicks(4, 0, 30).reduce((a, b) => a + b), 1, "a trackpad: 120 px is a notch");
// A mouse wheel's click (discrete: lines, pages, or Chrome's wheelDelta in whole 120s) is at
// least one notch, even when the browser reports fewer pixels than a notch (Firefox: 57 px).
const discrete = (deltaY, mode, n) => { const w = new WheelNotches(); return Array.from({ length: n }, () => w.take(deltaY, mode, true)); };
assert.deepEqual(discrete(57, 0, 3), [1, 1, 1], "Firefox in pixels: 57 px a click");
assert.deepEqual(discrete(-57, 0, 2), [-1, -1], "and up");
assert.deepEqual(discrete(1, 1, 2), [1, 1], "one line a click");
assert.deepEqual(discrete(0, 1, 1), [0], "no motion, no notch");
assert.equal(discreteWheel({ deltaY: 3, wheelDeltaY: -120 }, 1), true);
assert.equal(discreteWheel({ deltaY: 57, wheelDeltaY: -120 }, 0), true, "a click by wheelDelta");
assert.equal(discreteWheel({ deltaY: 4, wheelDeltaY: -5 }, 0), false, "a trackpad's small delta");
assert.equal(discreteWheel({ deltaY: 4 }, 0), false);
console.log("wheel_test: ok");
