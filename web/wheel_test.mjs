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
const { WheelNotches } = await import(join(dir, "wheel.mjs"));
// host.ts's onwheel takes its notches from WheelNotches (not its own pixel count).
assert.match(readFileSync(new URL("./host.ts", import.meta.url), "utf8"), /wheelNotches\.take\(e\.deltaY, e\.deltaMode\)/);

const clicks = (deltaY, mode, n) => { const w = new WheelNotches(); return Array.from({ length: n }, () => w.take(deltaY, mode)); };
assert.deepEqual(clicks(100, 0, 4), [1, 1, 1, 1], "Chrome on Windows: 100 px a click");
assert.deepEqual(clicks(-100, 0, 2), [-1, -1], "and up");
assert.deepEqual(clicks(3, 1, 3), [1, 1, 1], "Firefox: 3 lines a click");
assert.deepEqual(clicks(1, 2, 2), [1, 1], "a page a click");
assert.deepEqual(clicks(4, 0, 30).reduce((a, b) => a + b), 1, "a trackpad: 120 px is a notch");
console.log("wheel_test: ok");
