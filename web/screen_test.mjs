// Offline checks of the canvas's backing store (screen.ts trackDevicePixels): it follows the
// device pixels the canvas covers, also when only the pixel ratio changes (the window dragged to a
// denser monitor: the CSS size, and so a content-box ResizeObserver, stays the same, issue 972).
// Run: third_party/node22/bin/node web/screen_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const observers = [];
// (deviceBox: the browser has the device-pixel box (Chrome); else observe() refuses it (Safari).)
let deviceBox = false;
globalThis.ResizeObserver = class {
  constructor(f) { this.f = f; observers.push(this); }
  observe(el, options) {
    if (options?.box === "device-pixel-content-box" && !deviceBox) throw new TypeError("box");
    this.el = el;
    this.options = options;
  }
};
const queries = [];
globalThis.window = globalThis;
globalThis.location = { search: "" };
globalThis.devicePixelRatio = 1;
globalThis.matchMedia = (q) => {
  const m = { q, listeners: [], addEventListener(type, f) { this.listeners.push(f); } };
  queries.push(m);
  return m;
};

const dir = mkdtempSync(join(tmpdir(), "screen-test-"));
const src = readFileSync(new URL("./screen.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "screen.mjs"), (await transformWithOxc(src, "screen.ts", { lang: "ts" })).code);
const { trackDevicePixels } = await import(join(dir, "screen.mjs"));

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

test("a change of pixel ratio alone resizes the backing store", () => {
  const canvas = { width: 0, height: 0, getBoundingClientRect: () => ({ width: 400, height: 300 }) };
  let resized = 0;
  trackDevicePixels(canvas, () => resized++);
  observers.at(-1).f([{}]);
  assert(canvas.width === 400 && canvas.height === 300, `at 1x: ${canvas.width}x${canvas.height}`);
  // To a 2x monitor: the CSS size is the same.
  devicePixelRatio = 2;
  for (const q of queries.filter((q) => q.q.includes("1dppx"))) for (const f of q.listeners) f();
  assert(canvas.width === 800 && canvas.height === 600, `at 2x: ${canvas.width}x${canvas.height}`);
  // And back: the query for 2x answers.
  devicePixelRatio = 1;
  for (const q of queries.filter((q) => q.q.includes("2dppx"))) for (const f of q.listeners) f();
  assert(canvas.width === 400, `back at 1x: ${canvas.width}`);
  assert(resized === 3, `resized ${resized} times`);
});

test("the device-pixel box is observed where the browser has it, and then no media query", () => {
  deviceBox = true;
  const before = queries.length;
  trackDevicePixels({ width: 0, height: 0, getBoundingClientRect: () => ({ width: 4, height: 3 }) }, () => {});
  assert(observers.at(-1).options?.box === "device-pixel-content-box", JSON.stringify(observers.at(-1).options));
  assert(queries.length === before, "no resolution query (the observer sees ratio changes)");
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
