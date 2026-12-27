// Offline checks of the WebGPU player (webgpu.ts) against a fake device that fails what WebGPU's
// validation fails (a pipeline's target with no shader output, a draw with no pipeline or an
// invalid one, a pass used after it ended, an encoder used after finish, a destroyed buffer).
// Run: third_party/node22/bin/node web/webgpu_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

// ---- the page's globals
globalThis.location = { search: "?nopipecache" };
globalThis.window = globalThis;
Object.defineProperty(globalThis, "navigator", { value: { gpu: { getPreferredCanvasFormat: () => "bgra8unorm" } }, configurable: true });
globalThis.GPUBufferUsage = { MAP_READ: 1, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128 };
globalThis.GPUMapMode = { READ: 1 };
globalThis.fetch = () => Promise.reject(new Error("offline"));

let errors = [];
class GPUBuffer {
  constructor(d) { Object.assign(this, { size: d.size, label: d.label, destroyed: false }); }
  destroy() { this.destroyed = true; }
  mapAsync() { return Promise.resolve(); }
  getMappedRange() { return new ArrayBuffer(this.size); }
  unmap() {}
}
globalThis.GPUBuffer = GPUBuffer;

class Pass {
  constructor(desc) { this.desc = desc; this.ended = false; this.pipeline = null; this.calls = []; }
  check(what) { if (this.ended) errors.push(`${what} on an ended pass`); }
  setPipeline(p) { this.check("setPipeline"); if (p?.__bad) errors.push("an invalid pipeline set"); this.pipeline = p; this.calls.push(["setPipeline", p]); }
  draw(...a) {
    this.check("draw");
    if (!this.pipeline) errors.push("draw with no pipeline");
    this.calls.push(["draw", ...a]);
  }
  drawIndexed(...a) { this.draw(...a); }
  end() { this.check("end"); this.ended = true; }
}
// A viewport or scissor outside the pass's attachment fails WebGPU's validation (the command buffer).
Pass.prototype.size = function () {
  const a = this.desc.colorAttachments.find((c) => c) ?? this.desc.depthStencilAttachment;
  return a?.view?.__size;
};
Pass.prototype.setViewport = function (x, y, w, h, ...rest) {
  this.check("setViewport");
  const sz = this.size();
  if (sz && (x + w > sz[0] || y + h > sz[1])) errors.push(`viewport ${[x, y, w, h]} outside the ${sz} target`);
  this.calls.push(["setViewport", x, y, w, h, ...rest]);
};
Pass.prototype.setScissorRect = function (x, y, w, h) {
  this.check("setScissorRect");
  const sz = this.size();
  if (sz && (x + w > sz[0] || y + h > sz[1])) errors.push(`scissor ${[x, y, w, h]} outside the ${sz} target`);
  this.calls.push(["setScissorRect", x, y, w, h]);
};
for (const m of ["setBindGroup", "setStencilReference", "setBlendConstant", "setVertexBuffer", "setIndexBuffer"]) {
  Pass.prototype[m] = function (...a) { this.check(m); this.calls.push([m, ...a]); };
}
class Encoder {
  constructor(dev) { this.dev = dev; this.finished = false; this.passes = []; }
  beginRenderPass(d) {
    if (this.finished) errors.push("beginRenderPass on a finished encoder");
    for (const a of d.colorAttachments) if (a && !a.view) errors.push("a color attachment with no view");
    const p = new Pass(d);
    this.passes.push(p);
    this.dev.passes.push(p);
    return p;
  }
  copyTextureToTexture() { if (this.finished) errors.push("copy on a finished encoder"); }
  copyTextureToBuffer() {}
  finish() { this.finished = true; return this; }
}
function texture(d) {
  const t = {
    format: d.format, width: d.size[0], height: d.size[1], dimension: d.dimension, label: d.label, destroyed: false,
    createView: () => ({ __view: true, __size: [d.size[0], d.size[1]] }), destroy() { this.destroyed = true; },
  };
  return t;
}
function device() {
  const dev = {
    passes: [], pipelines: [], buffers: [], submits: 0,
    queue: {
      writeBuffer(b, at, data, off = 0, size) {
        if (b.destroyed && b !== dev.aux) errors.push("write to a destroyed buffer");
        // A typed array's offset and size count its elements; past its end, or the buffer's, throws.
        const k = ArrayBuffer.isView(data) ? data.BYTES_PER_ELEMENT ?? 1 : 1;
        const n = size ?? (data.byteLength / k - off);
        if (off + n > data.byteLength / k || at + n * k > b.size) {
          errors.push(`writeBuffer of ${n} elements at ${off} from ${data.byteLength} bytes into ${b.size}`);
          throw new DOMException("writeBuffer out of range", "OperationError");
        }
      },
      writeTexture() {},
      submit(cbs) { dev.submits++; for (const e of cbs) for (const p of e.passes) if (!p.ended) errors.push("submit with an open pass"); },
    },
    lost: new Promise(() => {}),
    addEventListener() {},
    createBuffer(d) { const b = new GPUBuffer(d); dev.buffers.push(b); return b; },
    createBindGroupLayout: (d) => ({ d }),
    createPipelineLayout: (d) => ({ d }),
    createBindGroup: (d) => ({ d }),
    createSampler: (d) => ({ d }),
    createShaderModule: (d) => ({ code: d.code, getCompilationInfo: () => Promise.resolve({ messages: [] }) }),
    createRenderPipeline(d) {
      // A target written (write mask not 0) needs the fragment shader's output at its location.
      const code = d.fragment.module.code;
      const fs = code.slice(code.indexOf("@fragment"));
      const outs = new Set([...code.matchAll(/@location\((\d+)\)\s*\w+\s*:\s*vec4f,/g)].map((m) => Number(m[1])));
      if (/->\s*@location\(0\)/.test(fs)) outs.add(0);
      d.fragment.targets.forEach((t, i) => {
        if (t && (t.writeMask ?? 15) !== 0 && !outs.has(i)) errors.push(`pipeline: target ${i} has no shader output`);
      });
      const p = { d, getBindGroupLayout: () => ({}) };
      dev.pipelines.push(p);
      return p;
    },
    createRenderPipelineAsync(d) { return Promise.resolve(dev.createRenderPipeline(d)); },
    createTexture: texture,
    createCommandEncoder: () => new Encoder(dev),
    pushErrorScope() {},
    popErrorScope: () => Promise.resolve(null),
  };
  return dev;
}
function canvas() {
  return {
    width: 0, height: 0, style: {}, dataset: {},
    getContext: () => ({ configure() {}, getCurrentTexture: () => ({ width: 64, height: 64, createView: () => ({}) }) }),
  };
}

// ---- webgpu.ts as JavaScript, with screen.ts's one import stubbed
const dir = mkdtempSync(join(tmpdir(), "webgpu-test-"));
const src = readFileSync(new URL("./webgpu.ts", import.meta.url), "utf8");
const { code } = await transformWithOxc(src, "webgpu.ts", { lang: "ts" });
writeFileSync(join(dir, "screen.js"), "export function setGameSize() {}\n");
// (and its gpuloss.ts import: settle, for the device's promises)
writeFileSync(join(dir, "gpuloss.js"), (await transformWithOxc(readFileSync(new URL("./gpuloss.ts", import.meta.url), "utf8"), "gpuloss.ts", { lang: "ts" })).code);
// (and gpuloss.ts's own runningtime.ts import)
writeFileSync(join(dir, "runningtime.js"), (await transformWithOxc(readFileSync(new URL("./runningtime.ts", import.meta.url), "utf8"), "runningtime.ts", { lang: "ts" })).code);
writeFileSync(join(dir, "gamma.js"), (await transformWithOxc(readFileSync(new URL("./gamma.ts", import.meta.url), "utf8"), "gamma.ts", { lang: "ts" })).code);
writeFileSync(join(dir, "webgpu.mjs"), code.replace(/"\.\/screen\.js"/, '"./screen.js"'));
const { WebGPUPlayer, MAGIC, requestGpu } = await import(join(dir, "webgpu.mjs"));

// ---- a command buffer (rec.rs's form)
const Op = { Create: 1, Destroy: 2, WriteBuffer: 20, Discard: 22, Targets: 30, Clear: 31, SetPipeline: 32, SetBindGroup: 33, Draw: 36, Viewport: 38, Scissor: 39, Blit: 50, Present: 60, Submit: 62 };
class Rec {
  constructor() { this.w = [MAGIC]; }
  op(op, ...args) { this.w.push(op, ...args); return this; }
  bytes(b) {
    this.w.push(b.length);
    const padded = new Uint8Array((b.length + 3) & ~3);
    padded.set(b);
    this.w.push(...new Uint32Array(padded.buffer));
    return this;
  }
  create(h, kind, obj) { this.w.push(Op.Create, h, kind); return this.bytes(new TextEncoder().encode(JSON.stringify(obj))); }
  f(x) { return new Uint32Array(new Float32Array([x]).buffer)[0]; }
}
function play(player, memory, rec) {
  new Uint32Array(memory.buffer).set(rec.w);
  return player.run(0, rec.w.length);
}
function setup() {
  errors = [];
  const memory = { buffer: new ArrayBuffer(1 << 20) };
  const dev = device();
  const logs = [];
  const player = new WebGPUPlayer(memory, canvas(), dev, (t) => logs.push(t));
  return { memory, dev, player, logs };
}
const FS1 = "@fragment fn main() -> @location(0) vec4f { return vec4f(1.0); }";
/** Handles: 1 shader, 2 layout, 3 pipeline (one target, `fmt`), 10.. textures and their views. */
function scene(r, colors, fmt = "bgra8unorm") {
  r.create(1, 1, { code: FS1, label: "s" });
  r.create(2, 3, { groups: [] });
  r.create(3, 4, { layout: 2, vs: 1, fs: 1, buffers: [], topology: "triangle-list", cull: "none", depth: null, targets: [{ format: fmt, blend: null, mask: 15 }] });
  for (let i = 0; i < colors; i++) {
    r.create(10 + 2 * i, 5, { w: 64, h: 64, d: 1, levels: 1, format: fmt, dim: "2d", usage: 16, label: `rt${i}` });
    r.create(11 + 2 * i, 6, { tex: 10 + 2 * i, dim: "2d", mip: 0, mips: 1, layer: 0, layers: 1 });
  }
  return r;
}
const targets = (r, views) => r.op(Op.Targets, 64, 64, views[0] ?? 0, views[1] ?? 0, views[2] ?? 0, views[3] ?? 0, 0);
const clear = (r, rect) => r.op(Op.Clear, 1, r.f(0), r.f(0), r.f(0), r.f(1), r.f(1), 0, ...rect);

let failed = 0;
async function test(name, fn) {
  try {
    await fn();
    if (errors.length) throw new Error(errors.join("; "));
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}
function assert(c, what) { if (!c) throw new Error(what); }

await test("a partial clear with two render targets bound makes a valid pipeline", () => {
  const { memory, player } = setup();
  const r = targets(scene(new Rec(), 2), [11, 13]);
  clear(r, [0, 0, 8, 8]).op(Op.Submit);
  play(player, memory, r);
});

await test("more clears and blits in a submit than its aux holds", () => {
  const { memory, player } = setup();
  const r = targets(scene(new Rec(), 2), [11]);
  // A draw first, so the clears are quads in an open pass.
  r.op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0);
  for (let i = 0; i < 2100; i++) clear(r, [0, 0, 8, 8]);
  r.op(Op.Draw, 3, 1, 0, 0);
  for (let i = 0; i < 2100; i++) r.op(Op.Blit, 13, 11, 0, 0, 8, 8, 0, 0, 8, 8, 0); // rt1 into rt0
  r.op(Op.Submit);
  play(player, memory, r);
});

// Issue 953: the aux upload's size was in bytes, so 513 clears or blits in a submit threw, and
// every submit after it.
await test("600 clears in a submit upload their aux, and the next frame submits", () => {
  const { memory, dev, player } = setup();
  const r = targets(scene(new Rec(), 1), [11]).op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0);
  for (let i = 0; i < 600; i++) clear(r, [0, 0, 8, 8]);
  r.op(Op.Submit);
  play(player, memory, r);
  const n = dev.submits;
  play(player, memory, targets(new Rec(), [11]).op(Op.Draw, 3, 1, 0, 0).op(Op.Submit));
  assert(n === 1 && dev.submits === 2, `submits ${n}, then ${dev.submits}`);
});

// Issue 959: a clear on a smaller target put back the program's viewport and scissor unclamped.
await test("a rect clear on a smaller target after a larger one's scissor and viewport stays inside it", () => {
  const { memory, player } = setup();
  const r = scene(new Rec(), 1);
  r.create(20, 5, { w: 16, h: 16, d: 1, levels: 1, format: "bgra8unorm", dim: "2d", usage: 16, label: "small" });
  r.create(21, 6, { tex: 20, dim: "2d", mip: 0, mips: 1, layer: 0, layers: 1 });
  targets(r, [11]).op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0);
  r.op(Op.Viewport, r.f(0), r.f(0), r.f(64), r.f(64), r.f(0), r.f(1)).op(Op.Scissor, 0, 0, 64, 64);
  r.op(Op.Targets, 16, 16, 21, 0, 0, 0, 0).op(Op.Draw, 3, 1, 0, 0);
  clear(r, [0, 0, 8, 8]).op(Op.Draw, 3, 1, 0, 0).op(Op.Submit);
  play(player, memory, r);
});

await test("a pipeline found invalid after it was set is neither set again nor drawn with", () => {
  const { memory, dev, player, logs } = setup();
  const r = targets(scene(new Rec(), 2), [11]);
  r.op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0).op(Op.Submit);
  play(player, memory, r);
  player.objs[3].__bad = true; // (popErrorScope's answer, a frame later)
  const draws = dev.passes.flatMap((p) => p.calls).filter((c) => c[0] === "draw").length;
  // A new pass (restore), and a draw with the program's pipeline still set (rec.rs doesn't set it again).
  const s = targets(new Rec(), [13]).op(Op.Draw, 3, 1, 0, 0);
  clear(s, [0, 0, 8, 8]).op(Op.Draw, 3, 1, 0, 0).op(Op.Submit);
  play(player, memory, s);
  assert(dev.passes.flatMap((p) => p.calls).filter((c) => c[0] === "draw").length === draws + 1, "draws with it skipped (the clear's quad drawn)");
  assert(logs.some((l) => l.includes("invalid")), "logged");
});

await test("a clear waiting for a target destroyed before anything was drawn", () => {
  const { memory, dev, player } = setup();
  const r = targets(scene(new Rec(), 1), [11]);
  clear(r, [0, 0, 0, 0]).op(Op.Destroy, 11).op(Op.Submit);
  play(player, memory, r);
  assert(dev.passes.length === 0, "no pass on the destroyed view");
});

await test("an op that throws is skipped, and the rest of the buffer runs", () => {
  const { memory, dev, player, logs } = setup();
  const reported = [];
  player.onError = (t) => reported.push(t);
  const createTexture = dev.createTexture;
  dev.createTexture = (d) => { if (d.label === "boom") throw new Error("boom"); return createTexture(d); };
  let wrote = 0;
  dev.queue.writeBuffer = () => wrote++;
  const r = scene(new Rec(), 1);
  r.create(20, 5, { w: 8, h: 8, d: 1, levels: 1, format: "bgra8unorm", dim: "2d", usage: 4, label: "boom" });
  r.create(21, 9, { size: 16, usage: 8, label: "b" });
  r.op(Op.WriteBuffer, 21, 0, 4, 0x01020304);
  targets(r, [11]).op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0).op(Op.Submit);
  play(player, memory, r);
  assert(wrote === 1, "the write after it went");
  assert(dev.submits === 1, "submitted");
  assert(logs.some((l) => l.includes("boom")) && reported.length === 1, "reported");
});

await test("a destroyed buffer's spare storage (Discard) is destroyed with it", () => {
  const { memory, dev, player } = setup();
  const r = targets(scene(new Rec(), 1), [11]).op(Op.SetPipeline, 3);
  r.create(21, 9, { size: 16, usage: 32, label: "d3d9 0x1234" });
  // Discarded while the frame uses it, a few times a frame.
  for (let frame = 0; frame < 3; frame++) {
    for (let k = 0; k < 4; k++) r.op(34, 0, 21, 0).op(Op.Draw, 3, 1, 0, 0).op(Op.Discard, 21);
    r.op(Op.Submit);
  }
  r.op(Op.Destroy, 21).op(Op.Submit);
  play(player, memory, r);
  const bufs = dev.buffers.filter((b) => b.label === "d3d9 0x1234");
  assert(bufs.length >= 2, `spares made (${bufs.length})`);
  assert(bufs.every((b) => b.destroyed), `${bufs.filter((b) => !b.destroyed).length} of ${bufs.length} left`);
  assert(player.pool.size === 0, "pool empty");
});

await test("a vertex buffer with \"step\":\"instance\" steps per instance; others per vertex", () => {
  const { memory, dev, player } = setup();
  const r = scene(new Rec(), 1);
  r.create(4, 4, {
    layout: 2, vs: 1, fs: 1, topology: "triangle-list", cull: "none", depth: null, targets: [{ format: "bgra8unorm", blend: null, mask: 15 }],
    buffers: [{ stride: 12, attrs: [[0, "float32x3", 0]] }, { stride: 64, attrs: [[4, "float32x4", 0]], step: "instance" }],
  });
  play(player, memory, r);
  const b = dev.pipelines.at(-1).d.vertex.buffers;
  assert(b[0].stepMode === "vertex" && b[1].stepMode === "instance", JSON.stringify(b.map((x) => x.stepMode)));
});

await test("the device's features name the player's instancing (theseus-instancing), not asked of WebGPU", async () => {
  let asked;
  const dev = device();
  navigator.gpu.requestAdapter = async () => ({ features: new Set(["texture-compression-bc"]), info: {}, requestDevice: async (d) => { asked = d.requiredFeatures; return dev; } });
  const gpu = await requestGpu(() => {});
  delete navigator.gpu.requestAdapter;
  assert(gpu.features.includes("theseus-instancing") && gpu.features.includes("texture-compression-bc"), gpu.features.join());
  assert(!asked.includes("theseus-instancing"), "not a WebGPU feature");
});

await test("a sampler's \"aniso\" is its maxAnisotropy; 1 without", () => {
  const { memory, dev, player } = setup();
  const made = [];
  dev.createSampler = (d) => (made.push(d), { d });
  const base = { mag: "linear", min: "linear", mip: "linear", u: "repeat", v: "repeat", w: "repeat", lodMin: 0, lodMax: 32 };
  const r = new Rec();
  r.create(30, 7, { ...base, aniso: 8 });
  r.create(31, 7, base);
  play(player, memory, r);
  assert(made.at(-2).maxAnisotropy === 8 && made.at(-1).maxAnisotropy === 1, JSON.stringify(made.map((d) => d.maxAnisotropy)));
});

await test("a present with more than the cap of frames in flight waits for the oldest, or a timeout", async () => {
  const { memory, dev, player } = setup();
  const pending = [];
  dev.queue.onSubmittedWorkDone = () => new Promise((ok) => pending.push(ok));
  const frame = () => {
    const r = targets(new Rec(), [11]).op(Op.SetPipeline, 3).op(Op.Draw, 3, 1, 0, 0).op(Op.Present, 11, 0, 0);
    return play(player, memory, r);
  };
  play(player, memory, scene(new Rec(), 1));
  assert(frame() === undefined && frame() === undefined, "two frames go");
  const w = frame();
  assert(w instanceof Promise, "the third waits");
  let resolved = false;
  w.then(() => (resolved = true));
  await new Promise((ok) => setTimeout(ok, 0));
  assert(!resolved, "until the first is done");
  pending[0]();
  await w;
  // The GPU never answering (a hidden tab): a timeout, not a stall.
  const t0 = Date.now();
  await frame();
  assert(Date.now() - t0 < 2000, "timed out");
  player.inflightCap = 0;
  assert(frame() === undefined, "no cap");
});

await test("?asyncpipe: a depth-tested pipeline's big draws wait for it; small draws and untested pipelines don't", async () => {
  const { memory, dev, player } = setup();
  player.asyncPipelines = true;
  let finish;
  dev.createRenderPipelineAsync = (d) => new Promise((ok) => { finish = () => ok(dev.createRenderPipeline(d)); });
  const depth = { format: "depth24plus", write: true, compare: "less", bias: 0, slope: 0 };
  const r = scene(new Rec(), 1);
  r.create(4, 4, { layout: 2, vs: 1, fs: 1, buffers: [], topology: "triangle-list", cull: "none", depth, targets: [{ format: "bgra8unorm", blend: null, mask: 15 }] });
  r.create(5, 4, { layout: 2, vs: 1, fs: 1, buffers: [], topology: "triangle-list", cull: "back", depth: null, targets: [{ format: "bgra8unorm", blend: null, mask: 15 }] });
  play(player, memory, r);
  const made = dev.pipelines.length;
  assert(player.objs[4].__pending && !player.objs[5].__pending, "only the depth-tested one later");
  const draws = () => dev.passes.flatMap((p) => p.calls).filter((c) => c[0] === "draw").length;
  play(player, memory, targets(new Rec(), [11]).op(Op.SetPipeline, 4).op(Op.Draw, 300, 1, 0, 0).op(Op.SetPipeline, 5).op(Op.Draw, 300, 1, 0, 0).op(Op.Submit));
  assert(draws() === 1, `the big draw skipped (${draws()})`);
  assert(player.pipeStats.asyncSkipped === 1, "counted");
  finish();
  await new Promise((ok) => setTimeout(ok, 0));
  assert(player.objs[4].__pending === undefined, "the handle's pipeline is the made one");
  play(player, memory, targets(new Rec(), [11]).op(Op.SetPipeline, 4).op(Op.Draw, 300, 1, 0, 0).op(Op.Submit));
  assert(draws() === 2, "drawn once ready");
  // Another, still being made: a quad's draw makes it now.
  const q = new Rec();
  q.create(6, 4, { layout: 2, vs: 1, fs: 1, buffers: [], topology: "triangle-strip", cull: "none", depth, targets: [{ format: "bgra8unorm", blend: null, mask: 15 }] });
  targets(q, [11]).op(Op.SetPipeline, 6).op(Op.Draw, 4, 1, 0, 0).op(Op.Submit);
  play(player, memory, q);
  assert(draws() === 3, "the quad drawn");
  const setp = dev.passes.at(-1).calls.filter((c) => c[0] === "setPipeline");
  assert(setp.length === 1 && !setp[0][1].__pending, "set with the made pipeline");
  assert(dev.pipelines.length >= made + 2, "made");
  player.asyncPipelines = false;
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
