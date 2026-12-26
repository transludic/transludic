// Offline checks of webgl.ts's clears (issue 2203): no gl.clear with an empty mask reaches the
// context. Chrome answers each with "Performance warning: clear() called with no buffers in
// bitmask", which counts against its 256 console messages per context; Crysis on the web used
// them up in its load, after which real GL errors went unreported. The program's empty Clear is
// dropped (it clears nothing, GL ES 3.0 4.2.3), and Present's canvas touch clears the depth plane
// the canvas doesn't have instead of nothing.
// Run: third_party/node22/bin/node web/glclear_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

globalThis.location = { search: "", href: "http://x/?exe=cry_prog" };
const dir = mkdtempSync(join(tmpdir(), "glclear-test-"));
const ts = async (name) => {
  const src = readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8");
  const { code } = await transformWithOxc(src, `${name}.ts`, { lang: "ts" });
  writeFileSync(join(dir, `${name}.js`), code);
};
for (const m of ["gpuloss", "runningtime", "gamma", "webgl", "gljournal", "envname", "readpixels"]) await ts(m); // runningtime: gpuloss.ts imports it
writeFileSync(join(dir, "screen.js"), "export function setGameSize() {}\n");

// verifyWebGL's scratch canvas: a context that draws.
globalThis.document = {
  visibilityState: "visible",
  createElement: () => ({
    style: {}, setAttribute() {}, addEventListener() {},
    getContext: () => ({ COLOR_BUFFER_BIT: 1, RGBA: 1, UNSIGNED_BYTE: 1, isContextLost: () => false, clearColor() {}, clear() {}, getExtension: () => null, readPixels: (x, y, w, h, f, t, out) => out.set([51, 102, 153, 255]) }),
  }),
  getElementById: () => null,
  body: { appendChild() {} },
};
globalThis.sessionStorage = { getItem: () => null, setItem() {} };
globalThis.performance ??= { now: () => Date.now() };

// The game's context: records every call; the GL constants webgl.ts names.
const calls = [];
const gl0 = {
  COLOR_BUFFER_BIT: 0x4000, DEPTH_BUFFER_BIT: 0x100, STENCIL_BUFFER_BIT: 0x400,
  FRAMEBUFFER: 0x8d40, READ_FRAMEBUFFER: 0x8ca8, DRAW_FRAMEBUFFER: 0x8ca9, SCISSOR_TEST: 0x0c11, NEAREST: 0x2600,
  getExtension: () => null, isContextLost: () => false,
  createFramebuffer: () => ({ fb: 1 }),
};
const gl = new Proxy({}, {
  get: (_, k) => (k in gl0 ? gl0[k] : (...a) => { calls.push([k, ...a]); return null; }),
});
const canvas = { getContext: () => gl, addEventListener() {}, width: 0, height: 0, style: {} };
const { WebGL } = await import(join(dir, "webgl.js"));
const mem = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
const webgl = new WebGL(mem, canvas, () => {});
const u = new Uint32Array(mem.buffer);
const run = (cmds) => { u.set(cmds, 16); webgl.run(64, cmds.length); };
const clears = () => calls.filter((c) => c[0] === "clear").map((c) => c[1]);

// The program's Clear: an empty one is dropped, the others reach the context as they are.
run([100]); // CoreProfile (a d3d9 program: no journal)
calls.length = 0;
run([46, 0]);
assert.deepEqual(clears(), [], "Clear(0) reaches the context");
run([46, 0x4100]);
assert.deepEqual(clears(), [0x4100], "Clear(COLOR | DEPTH)");

// Present: the canvas is touched with a clear that names a plane, then the frame is copied.
calls.length = 0;
run([48, 0, 800, 600]);
assert.deepEqual(clears(), [0x100], "Present touches the canvas with a depth clear (it has no depth plane)");
const i = calls.findIndex((c) => c[0] === "clear");
assert.deepEqual(calls[i - 1], ["bindFramebuffer", 0x8d40, null], "the touch is on the canvas");
assert.ok(calls.slice(i).some((c) => c[0] === "blitFramebuffer"), "then the frame is copied");
console.log("glclear_test: ok");
process.exit(0);
