// SPDX-License-Identifier: Apache-2.0
// Offline check of the gamma ramp on a WebGL context that is lost (gamma.ts, webgl.ts; deusex-web issue
// 3329): a lost context answers null to getParameter (the WebGL specification, "The context lost
// flag": methods with a nullable result return null), and commands may still arrive before the page
// hears of the loss. The frame can't be shown then; nothing may throw.
// Run: third_party/node22/bin/node web/gamma_lost_test.mjs (needs web/node_modules, as gamma_test.mjs)
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

globalThis.window = globalThis;
globalThis.location = { search: "", href: "http://x/" };
globalThis.sessionStorage = { getItem: () => null, setItem() {} };
globalThis.fetch = () => Promise.reject(new Error("offline"));
// (The page first tries a context of its own, reading back a pixel: gpuloss.ts verifyWebGL.)
const tried = { COLOR_BUFFER_BIT: 1, RGBA: 1, UNSIGNED_BYTE: 1, isContextLost: () => false, clearColor() {}, clear() {}, getExtension: () => null, readPixels: (x, y, w, h, f, t, out) => out.set([51, 102, 153, 255]) };
globalThis.document = { visibilityState: "visible", createElement: () => ({ style: {}, setAttribute() {}, addEventListener() {}, getContext: () => tried }), getElementById: () => null, body: { appendChild() {} } };

const dir = mkdtempSync(join(tmpdir(), "gamma-lost-test-"));
for (const name of ["gamma", "webgl", "gpuloss", "runningtime", "gljournal", "envname", "readpixels"]) {
  const text = readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8");
  writeFileSync(join(dir, `${name}.js`), (await transformWithOxc(text, `${name}.ts`, { lang: "ts" })).code);
}
writeFileSync(join(dir, "screen.js"), 'export const SCALE = "sharp"; export function fit() { return [0, 0, 8, 8]; } export function setGameSize() {}\n');
const { setGammaTable } = await import(join(dir, "gamma.js"));
const { WebGL } = await import(join(dir, "webgl.js"));

const state = { CURRENT_PROGRAM: "its program", VIEWPORT: [1, 2, 3, 4], COLOR_WRITEMASK: [true, true, true, true] };
let lost = false;
let draws = 0;
const gl = new Proxy({}, {
  get: (_, k) => {
    if (typeof k !== "string") return undefined;
    if (/^[A-Z][A-Z_0-9]*$/.test(k)) return k;
    if (k === "getExtension") return () => null;
    if (k === "isContextLost") return () => lost;
    if (k === "getParameter") return (p) => (lost ? null : (state[p] ?? null));
    if (k === "isEnabled") return () => false;
    if (k === "drawArrays") return () => void draws++;
    return () => (lost ? null : {});
  },
});
const mem = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
const player = new WebGL(mem, { width: 0, height: 0, style: {}, addEventListener() {}, getContext: () => gl }, () => {});
const present = () => { new Uint32Array(mem.buffer).set([48, 0, 64, 32], 16); player.run(64, 4); };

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

const table = new Uint8Array(768).map((_, i) => 255 - (i % 256));
test("a frame through the ramp while the context is there", () => {
  setGammaTable(table);
  present();
  if (draws !== 1) throw new Error(`${draws} draws`);
});
test("a frame presented on a lost context, with a ramp set, doesn't throw", () => {
  lost = true;
  present();
});
process.exit(failed ? 1 : 0);
