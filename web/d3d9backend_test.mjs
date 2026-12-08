// Offline check of d3d9backend.ts: which Direct3D 9 backend a program starts on. The page's
// ?d3d9= wins, then the program's preference, then the build's per-program setting, else WebGPU.
// Run: node web/d3d9backend_test.mjs (node 22)
import assert from "node:assert/strict";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const { d3d9Backend, parseBackendMap } = await import("./d3d9backend.ts");
const p = (s) => new URLSearchParams(s);
const none = new Map();

// Default: WebGPU.
assert.equal(d3d9Backend(p(""), "halo_prog", {}, none), "webgpu");
// The program prefers WebGL 2.
assert.equal(d3d9Backend(p(""), "x_prog", { d3d9Backend: "gl" }, none), "gl");
// The build's setting, for programs without their own.
const build = parseBackendMap("x_prog=gl, y_prog=webgpu, z_prog=bogus,=gl,w_prog");
assert.deepEqual([...build], [["x_prog", "gl"], ["y_prog", "webgpu"]]);
assert.equal(d3d9Backend(p(""), "x_prog", {}, build), "gl");
assert.equal(d3d9Backend(p(""), "z_prog", {}, build), "webgpu");
// The program's own preference over the build's.
assert.equal(d3d9Backend(p(""), "x_prog", { d3d9Backend: "webgpu" }, build), "webgpu");
// ?d3d9= over both (the Halo sweeps' sweep-webgl uses ?d3d9=gl; the GPU-loss reload too).
assert.equal(d3d9Backend(p("d3d9=gl"), "y_prog", { d3d9Backend: "webgpu" }, build), "gl");
assert.equal(d3d9Backend(p("d3d9=webgpu"), "x_prog", { d3d9Backend: "gl" }, build), "webgpu");
// Any other ?d3d9= value means WebGL 2, as before the setting existed.
assert.equal(d3d9Backend(p("d3d9=vulkan"), "x_prog", {}, none), "gl");
console.log("d3d9backend_test: ok");
