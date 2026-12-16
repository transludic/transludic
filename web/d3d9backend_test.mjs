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

// The d3d9 backend's read-backs of float and 10-bit render targets (GetRenderTargetData into
// R32F/G16R16F/A16B16G16R16F, A2R10G10B10/A2B10G10R10): readPixels as RGBA/FLOAT and
// RGBA/UNSIGNED_INT_2_10_10_10_REV. WebGL 2 takes only a Float32Array for FLOAT and a Uint32Array
// for the packed type (WebGL 2 spec, readPixels: any other view type is INVALID_OPERATION and
// nothing is written), and the program's buffer may sit at any byte offset.
{
  const { readPixelsInto } = await import("./readpixels.ts");
  const [RGBA, UNSIGNED_BYTE, FLOAT, RGB10A2] = [0x1908, 0x1401, 0x1406, 0x8368];
  const want = { [UNSIGNED_BYTE]: Uint8Array, [FLOAT]: Float32Array, [RGB10A2]: Uint32Array };
  let error = 0;
  const gl = {
    readPixels(x, y, w, h, format, type, view) {
      if (!(view instanceof want[type])) { error = 0x502; return; }
      if (type === FLOAT) view.set([1.0, -2.0, 0.5, 0.25]);
      else if (type === RGB10A2) view.set([3 * 2 ** 30 + (1 << 20) + (0x155 << 10) + 0x3ff]);
      else view.set([1, 2, 3, 4]);
    },
    getError() { const e = error; error = 0; return e; },
  };
  const mem = new Uint8Array(new SharedArrayBuffer(64));
  assert.equal(readPixelsInto(gl, 0, 0, 1, 1, RGBA, FLOAT, mem.subarray(1, 17)), 0);
  // 1.0, -2.0, 0.5, 0.25 as little-endian IEEE floats.
  assert.deepEqual([...mem.subarray(1, 17)], [0, 0, 0x80, 0x3f, 0, 0, 0, 0xc0, 0, 0, 0, 0x3f, 0, 0, 0x80, 0x3e]);
  assert.equal(readPixelsInto(gl, 0, 0, 1, 1, RGBA, RGB10A2, mem.subarray(33, 37)), 0);
  // A 3, B 1, G 0x155, R 0x3ff: 0xc01557ff, little-endian.
  assert.deepEqual([...mem.subarray(33, 37)], [0xff, 0x57, 0x15, 0xc0]);
  assert.equal(readPixelsInto(gl, 0, 0, 1, 1, RGBA, UNSIGNED_BYTE, mem.subarray(41, 45)), 0);
  assert.deepEqual([...mem.subarray(41, 45)], [1, 2, 3, 4]);
}
console.log("d3d9backend_test: ok");
