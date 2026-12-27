// Offline checks that the WebGPU player's device promises (webgpu.ts, through gpuloss.ts settle)
// never leave an unhandled rejection when the device is lost: Chrome's GPU process crash rejects a
// pending popErrorScope ("Instance dropped in popErrorScope") before device.lost resolves. A
// rejection that isn't a loss is still reported. Also gpuloss.ts watchRejections' signatures.
// Run: third_party/node22/bin/node web/webgpuloss_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

globalThis.location = { search: "?nopipecache", href: "http://x/" };
globalThis.window = globalThis;
Object.defineProperty(globalThis, "navigator", { value: { gpu: { getPreferredCanvasFormat: () => "bgra8unorm" } }, configurable: true });
globalThis.GPUBufferUsage = { MAP_READ: 1, COPY_SRC: 4, COPY_DST: 8, INDEX: 16, VERTEX: 32, UNIFORM: 64, STORAGE: 128 };
globalThis.GPUMapMode = { READ: 1 };
globalThis.fetch = () => Promise.reject(new Error("offline"));

const dir = mkdtempSync(join(tmpdir(), "webgpuloss-test-"));
for (const name of ["webgpu", "gamma", "gpuloss", "runningtime"]) { // runningtime: gpuloss.ts imports it
  const { code } = await transformWithOxc(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"), `${name}.ts`, { lang: "ts" });
  writeFileSync(join(dir, `${name}.js`), code);
}
writeFileSync(join(dir, "screen.js"), "export function setGameSize() {}\n");
const { WebGPUPlayer, MAGIC } = await import(join(dir, "webgpu.js"));
const { settle, REJECTED, watchRejections, LOSS_GRACE_MS } = await import(join(dir, "gpuloss.js"));

const unhandled = [];
process.on("unhandledRejection", (e) => unhandled.push(String(e)));
const tick = (ms) => new Promise((r) => setTimeout(r, ms));

/** A device just able to make a shader, a pipeline layout and a render pipeline; `pop` answers
 * popErrorScope; lose() resolves `lost`. */
function device(pop) {
  let lose;
  const dev = {
    lost: new Promise((r) => (lose = r)),
    queue: { writeBuffer() {}, writeTexture() {}, submit() {} },
    addEventListener() {},
    createBuffer: (d) => ({ size: d.size, destroy() {} }),
    createBindGroupLayout: (d) => ({ d }),
    createPipelineLayout: (d) => ({ d }),
    createSampler: (d) => ({ d }),
    createShaderModule: (d) => ({ code: d.code, getCompilationInfo: () => Promise.reject(new Error("Instance dropped")) }),
    createRenderPipeline: (d) => ({ d }),
    pushErrorScope() {},
    popErrorScope: pop,
  };
  dev.lose = () => lose({ reason: "unknown", message: "A valid external Instance reference no longer exists." });
  return dev;
}
const canvas = { width: 0, height: 0, style: {}, dataset: {}, getContext: () => ({ configure() {} }) };
function pipelineCommands() {
  const w = [MAGIC];
  const create = (h, kind, obj) => {
    const b = new TextEncoder().encode(JSON.stringify(obj));
    const padded = new Uint8Array((b.length + 3) & ~3);
    padded.set(b);
    w.push(1, h, kind, b.length, ...new Uint32Array(padded.buffer));
  };
  create(1, 1, { code: "@fragment fn main() -> @location(0) vec4f { return vec4f(1.0); }", label: "s" });
  create(2, 3, { groups: [] });
  create(3, 4, { layout: 2, vs: 1, fs: 1, buffers: [], topology: "triangle-list", cull: "none", depth: null, targets: [{ format: "bgra8unorm", blend: null, mask: 15 }] });
  return w;
}
function play(dev) {
  const memory = { buffer: new ArrayBuffer(1 << 16) };
  const logs = [];
  const player = new WebGPUPlayer(memory, canvas, dev, (t) => logs.push(t));
  const w = pipelineCommands();
  new Uint32Array(memory.buffer).set(w);
  player.run(0, w.length);
  return logs;
}

// 1. The GPU process crashed: popErrorScope (and getCompilationInfo) reject, then the device is lost.
{
  const dev = device(() => Promise.reject(new Error("OperationError: Instance dropped in popErrorScope")));
  const logs = play(dev);
  await tick(5);
  dev.lose();
  await tick(50);
  assert.deepEqual(unhandled, [], "no unhandled rejection at a loss");
  assert.ok(!logs.some((l) => /failed/.test(l)), `a loss's rejection isn't reported: ${logs.join("; ")}`);
}

// 2. A rejection with the device alive is reported (after LOSS_GRACE_MS), still not unhandled.
{
  const dev = device(() => Promise.reject(new Error("something else")));
  const logs = play(dev);
  await tick(LOSS_GRACE_MS + 100);
  assert.deepEqual(unhandled, []);
  assert.ok(logs.some((l) => /popErrorScope \(pipeline\) failed: Error: something else/.test(l)), logs.join("; "));
}

// 3. settle: a value passes through; a rejection resolves to REJECTED.
{
  assert.equal(await settle(Promise.resolve(7), "x", undefined, () => assert.fail()), 7);
  const reports = [];
  assert.equal(await settle(Promise.reject(new Error("e")), "x", undefined, (t) => reports.push(t)), REJECTED);
  assert.deepEqual(reports, ["WebGPU: x failed: Error: e"]);
}

// 4. watchRejections: a signature (name, message without numbers, where) to the console and telemetry.
{
  let handler;
  const samples = [];
  watchRejections((s) => samples.push(s), { addEventListener: (k, f) => k === "unhandledrejection" && (handler = f) });
  const e = new Error("Instance dropped in popErrorScope 42");
  e.name = "OperationError";
  e.stack = "OperationError: Instance dropped\n    at WebGPUPlayer.create (https://x/webgpu.ts:630:15)";
  handler({ reason: e });
  assert.equal(samples[0].kind, "unhandledrejection");
  assert.equal(samples[0].signature, "OperationError: Instance dropped in popErrorScope N @ WebGPUPlayer.create (https://x/webgpu.ts)");
}
console.log("webgpuloss_test: ok");
process.exit(0);
