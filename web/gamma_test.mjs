// Offline checks of the display's gamma ramp on the page (gamma.ts, deusex-web issue 3329): the
// table reaches whatever draws the canvas (the 2D presenter, the 2D canvas, WebGL 2, WebGPU), a
// ramp set while nothing new is presented acts on the frame already shown, and without a ramp each
// draws exactly as it did, with no further pass.
// Run: third_party/node22/bin/node web/gamma_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

globalThis.window = globalThis;
globalThis.location = { search: "?nopipecache", href: "http://x/" };
Object.defineProperty(globalThis, "navigator", { value: { gpu: { getPreferredCanvasFormat: () => "bgra8unorm" } }, configurable: true });
globalThis.GPUBufferUsage = { MAP_READ: 1, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128 };
globalThis.sessionStorage = { getItem: () => null, setItem() {} };
globalThis.fetch = () => Promise.reject(new Error("offline"));
let frames = [];
globalThis.requestAnimationFrame = (f) => frames.push(f);
const refresh = () => { const f = frames; frames = []; for (const g of f) g(0); };

const dir = mkdtempSync(join(tmpdir(), "gamma-test-"));
const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
for (const name of ["gamma", "present", "webgl", "webgpu", "gpuloss", "runningtime", "gljournal", "envname", "readpixels"]) {
  writeFileSync(join(dir, `${name}.js`), (await transformWithOxc(read(`${name}.ts`), `${name}.ts`, { lang: "ts" })).code);
}
writeFileSync(join(dir, "screen.js"), 'export const SCALE = "sharp"; export function fit() { return [0, 0, 8, 8]; } export function setGameSize() {}\n');
writeFileSync(join(dir, "scalers.js"), "export const SHARP = 'sharp'; export const COPY = 'copy'; export const PRELUDE = '';\n");
const { applyGamma, gammaTable, gammaWords, setGammaTable, shownCanvas } = await import(join(dir, "gamma.js"));
const { Presenter } = await import(join(dir, "present.js"));
const { WebGL } = await import(join(dir, "webgl.js"));
const { WebGPUPlayer, MAGIC } = await import(join(dir, "webgpu.js"));

/** Red inverted, green halved, blue as it is. */
const table = new Uint8Array(768);
for (let i = 0; i < 256; i++) [table[i], table[256 + i], table[512 + i]] = [255 - i, i >> 1, i];

let failed = 0;
async function test(name, fn) {
  setGammaTable(undefined);
  try {
    await fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}

await test("each channel's level is looked up in its own part of the table; alpha stays", () => {
  const px = new Uint8Array([0, 0, 0, 7, 255, 255, 255, 255, 10, 20, 30, 40]);
  applyGamma(px, table);
  assert.deepEqual([...px], [255, 0, 0, 7, 0, 127, 255, 255, 245, 10, 30, 40]);
});

await test("the shaders' words hold the table's bytes in order, wherever the message's array starts", () => {
  const at3 = new Uint8Array(771);
  at3.set(table, 3);
  setGammaTable(at3.subarray(3));
  assert.equal(gammaWords().length, 192); // 48 four-component vectors
  assert.deepEqual([...new Uint8Array(gammaWords().buffer)], [...table]);
  at3.fill(0); // the page's copy is its own
  assert.deepEqual([...gammaTable()], [...table]);
  setGammaTable(undefined);
  assert.equal(gammaWords(), undefined);
});

await test("the host's message has the page's method, which reaches every way of drawing the canvas", () => {
  const rs = readFileSync(new URL("../host/src/wasm.rs", import.meta.url), "utf8");
  assert.match(rs, /send_async\(\s*"set_gamma"/);
  const m = read("host.ts").match(/\n  set_gamma\(.*?\n  }\n/s)?.[0] ?? "";
  for (const call of ["setGammaTable(table)", "webgpu?.reshow()", "webgl?.reshow()", "presenter.queueRedraw()", "drawShown()"]) assert.ok(m.includes(call), call);
  // The 2D canvas is drawn in one place, through the ramp.
  assert.equal(read("host.ts").match(/\bdraw2d\(/g).length, 1);
});

/** A 2D canvas holding real pixels. */
function canvas2d(w, h, fill = 0) {
  const c = { width: w, height: h, reads: 0, px: undefined };
  const ctx = {
    getImageData: () => (c.reads++, { data: new Uint8ClampedArray(c.px) }),
    putImageData: (d) => (c.px = new Uint8ClampedArray(d.data)),
  };
  c.px = new Uint8ClampedArray(w * h * 4).fill(fill);
  c.getContext = () => ctx;
  return c;
}

await test("the 2D canvas: the surface itself without a ramp, a toned copy with one", () => {
  const [src, scratch] = [canvas2d(2, 1, 100), canvas2d(0, 0)];
  assert.equal(shownCanvas(src, scratch), src);
  assert.equal(src.reads, 0, "read back without a ramp");
  setGammaTable(table);
  assert.equal(shownCanvas(src, scratch), scratch);
  assert.deepEqual([scratch.width, scratch.height, ...scratch.px], [2, 1, 155, 50, 100, 100, 155, 50, 100, 100]);
  assert.deepEqual([...src.px], Array(8).fill(100), "the surface itself changed");
});

/** A WebGL 2 context recording its calls; `state` answers getParameter and isEnabled. */
function recorder(state = {}) {
  const calls = [];
  let n = 0;
  const gl = new Proxy({}, {
    get: (_, k) => {
      if (typeof k !== "string") return undefined;
      if (/^[A-Z][A-Z_0-9]*$/.test(k)) return k;
      if (k === "getExtension") return () => null;
      if (k === "isContextLost") return () => false;
      if (k === "getParameter") return (p) => state[p] ?? null;
      if (k === "isEnabled") return (c) => !!state[c];
      if (k === "getUniformLocation") return (_p, name) => name;
      return (...a) => { calls.push([k, ...a]); return k.startsWith("create") ? { k, n: ++n } : k === "getShaderInfoLog" ? "" : {}; };
    },
  });
  return { gl, calls, names: () => calls.map((c) => c[0]), of: (k) => calls.filter((c) => c[0] === k) };
}

await test("the 2D presenter: one pass more with a ramp, drawn again when only the ramp changes", () => {
  const { gl, calls, of } = recorder();
  const p = Presenter.create({ width: 8, height: 8, style: {}, addEventListener() {}, getContext: () => gl }, () => {}, () => ({ ok: true, why: "" }));
  const s = p.createSurface(4, 4);
  p.setRgba(s, new Uint8Array(64));
  p.show(s);
  refresh();
  const plain = of("drawArrays").length;
  assert.ok(plain >= 1);
  assert.equal(of("uniform4uiv").length, 0);
  calls.length = 0;
  setGammaTable(table);
  p.queueRedraw();
  p.queueRedraw(); // (several changes in a frame: one draw)
  refresh();
  assert.equal(of("drawArrays").length, plain + 1);
  assert.deepEqual(of("uniform4uiv"), [["uniform4uiv", "Ramp", gammaWords()]]);
  // Back to levels shown as they are: as before the ramp.
  calls.length = 0;
  setGammaTable(undefined);
  p.queueRedraw();
  refresh();
  assert.equal(of("drawArrays").length, plain);
  assert.equal(of("uniform4uiv").length, 0);
});

await test("WebGL 2: Present copies without a ramp; draws through it with one, the program's state kept", () => {
  const state = {
    CURRENT_PROGRAM: "the program's", VERTEX_ARRAY_BINDING: "its array", ACTIVE_TEXTURE: "TEXTURE5", TEXTURE_BINDING_2D: "its texture",
    SAMPLER_BINDING: "its sampler", VIEWPORT: [1, 2, 3, 4], COLOR_WRITEMASK: [true, false, true, false], BLEND: true, CULL_FACE: true,
  };
  const { gl, calls, names, of } = recorder(state);
  globalThis.document = { visibilityState: "visible", createElement: () => ({ style: {}, setAttribute() {}, addEventListener() {}, getContext: () => gl2 }), getElementById: () => null, body: { appendChild() {} } };
  const gl2 = { COLOR_BUFFER_BIT: 1, RGBA: 1, UNSIGNED_BYTE: 1, isContextLost: () => false, clearColor() {}, clear() {}, getExtension: () => null, readPixels: (x, y, w, h, f, t, out) => out.set([51, 102, 153, 255]) };
  const mem = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
  const player = new WebGL(mem, { width: 0, height: 0, style: {}, addEventListener() {}, getContext: () => gl }, () => {});
  const run = (cmds) => { new Uint32Array(mem.buffer).set(cmds, 16); player.run(64, cmds.length); };
  run([100]);
  calls.length = 0;
  player.reshow(); // nothing presented yet
  assert.equal(calls.length, 0);
  run([48, 0, 64, 32]);
  assert.equal(of("blitFramebuffer").length, 1);
  assert.equal(of("drawArrays").length, 0);

  calls.length = 0;
  setGammaTable(table);
  player.reshow(); // the frame shown, through the ramp
  assert.equal(of("drawArrays").length, 1);
  assert.deepEqual(of("uniform4uiv"), [["uniform4uiv", "Ramp", gammaWords()]]);
  assert.deepEqual(of("texStorage2D").map((c) => c.slice(4)), [[64, 32]]);
  const after = calls.slice(names().indexOf("drawArrays") + 1);
  const last = (k) => after.filter((c) => c[0] === k).at(-1)?.slice(1);
  assert.deepEqual(last("useProgram"), ["the program's"]);
  assert.deepEqual(last("bindVertexArray"), ["its array"]);
  assert.deepEqual(last("bindTexture"), ["TEXTURE_2D", "its texture"]);
  assert.deepEqual(last("bindSampler"), [0, "its sampler"]);
  assert.deepEqual(last("activeTexture"), ["TEXTURE5"]);
  assert.deepEqual(last("viewport"), [1, 2, 3, 4]);
  assert.deepEqual(last("colorMask"), [true, false, true, false]);
  assert.deepEqual(after.filter((c) => c[0] === "enable").map((c) => c[1]), ["BLEND", "CULL_FACE"]);

  // The next frame: the shader and the copy are kept, the ramp still in force.
  calls.length = 0;
  run([48, 0, 64, 32]);
  assert.equal(of("createProgram").length + of("createTexture").length, 0);
  assert.equal(of("drawArrays").length, 1);
  // Commands since the present: the framebuffer may hold half a frame, so a ramp waits.
  run([46, 0x4000]);
  calls.length = 0;
  player.reshow();
  assert.equal(calls.length, 0);
});

await test("WebGPU: the present's blit goes through the ramp's pipeline while there is one", () => {
  const log = { pipelines: [], writes: [], drawn: [], submits: 0 };
  const pass = () => ({ setPipeline: (p) => log.drawn.push(p), setBindGroup() {}, draw() {}, end() {}, setViewport() {}, setScissorRect() {}, setStencilReference() {}, setBlendConstant() {} });
  const device = {
    queue: { writeBuffer: (b, at, data) => log.writes.push([b.label, data]), writeTexture() {}, submit() { log.submits++; } },
    lost: new Promise(() => {}), addEventListener() {},
    createBuffer: (d) => ({ ...d, destroy() {} }), createBindGroupLayout: (d) => ({ d }), createPipelineLayout: (d) => ({ d }), createBindGroup: (d) => ({ d }), createSampler: (d) => ({ d }),
    createShaderModule: (d) => ({ code: d.code, getCompilationInfo: () => Promise.resolve({ messages: [] }) }),
    createRenderPipeline: (d) => { const p = { d, getBindGroupLayout: () => ({}) }; log.pipelines.push(p); return p; },
    createTexture: (d) => ({ format: d.format, width: 64, height: 64, createView: () => ({}), destroy() {} }),
    createCommandEncoder: () => ({ beginRenderPass: pass, finish: () => ({}) }),
    pushErrorScope() {}, popErrorScope: () => Promise.resolve(null),
  };
  const canvas = { width: 0, height: 0, style: {}, dataset: {}, getContext: () => ({ configure() {}, getCurrentTexture: () => ({ width: 64, height: 64, createView: () => ({}) }) }) };
  const memory = { buffer: new ArrayBuffer(1 << 16) };
  const logs = [];
  const player = new WebGPUPlayer(memory, canvas, device, (t) => logs.push(t));
  const run = (w) => { new Uint32Array(memory.buffer).set([MAGIC, ...w]); player.run(0, w.length + 1); };
  const create = (h, kind, obj) => {
    const b = new TextEncoder().encode(JSON.stringify(obj));
    const p = new Uint8Array((b.length + 3) & ~3);
    p.set(b);
    return [1, h, kind, b.length, ...new Uint32Array(p.buffer)];
  };
  run([...create(10, 5, { w: 64, h: 64, d: 1, levels: 1, format: "bgra8unorm", dim: "2d", usage: 16, label: "rt" }), ...create(11, 6, { tex: 10, dim: "2d", mip: 0, mips: 1, layer: 0, layers: 1 })]);
  const present = [60, 11, 64, 64];
  const throughRamp = () => /ramp/.test(log.drawn.at(-1).d.fragment.module.code);
  const ramps = () => log.writes.filter(([label]) => label === "player gamma ramp");
  player.reshow(); // nothing presented yet
  assert.equal(log.drawn.length, 0);
  run(present);
  assert.equal(log.drawn.length, 1);
  assert.ok(!throughRamp());

  setGammaTable(table);
  player.reshow();
  assert.equal(log.drawn.length, 2, "the shown frame drawn again");
  assert.ok(throughRamp());
  assert.deepEqual(ramps().map((r) => r[1]), [gammaWords()]);
  run(present);
  assert.ok(throughRamp());
  assert.equal(log.drawn.length, 3);
  assert.equal(ramps().length, 1, "the same ramp uploaded again");
  assert.equal(log.pipelines.length, 2);

  // Its view released since the present: nothing to show again until the next.
  run([2, 10]);
  setGammaTable(undefined);
  player.reshow();
  assert.equal(log.drawn.length, 3);
  assert.deepEqual(logs, []);
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("gamma_test: ok");
process.exit(0);
