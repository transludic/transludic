// Offline check of guestmem.ts: guest addresses land at the published base in wasm memory, reads
// past the guest's size or before the words exist fail, and the words read as numbers.
// Run: node web/guestmem_test.mjs (node 22)
import assert from "node:assert/strict";

// A plain `node web/<name>_test.mjs` (merge-fixes runs every web test so): the TypeScript module
// it tests needs node's type stripping (node 22: --experimental-strip-types), so without it the
// test starts itself again with it. (Hence the dynamic import below: a static import of a .ts
// file fails before any code here runs.)
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-strip-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}
const { readGuest, readWords } = await import("./guestmem.ts");

const memory = new WebAssembly.Memory({ initial: 1, maximum: 4, shared: true });
const base = 0x1000, size = 0x800;
const bytes = new Uint8Array(memory.buffer);
// 47's position as the follower reads it: three f32 at guest 0x100.
new DataView(memory.buffer).setFloat32(base + 0x100, 4292.75, true);
new DataView(memory.buffer).setFloat32(base + 0x104, -396, true);
bytes[base + 0x7ff] = 0xab;
const word = (v) => () => v;
const g = { wasmMemory: memory, guestWords: { guest: word(base), guestSize: word(size), presents: word(42) } };

const hex = readGuest(g, 0x100, 8);
const back = Buffer.from(hex, "hex");
assert.equal(back.readFloatLE(0), 4292.75);
assert.equal(back.readFloatLE(4), -396);
assert.equal(readGuest(g, 0x7ff, 1), "ab");
assert.equal(readGuest(g, 0x7ff, 0), "");
assert.throws(() => readGuest(g, 0x7ff, 2), /outside/);
assert.throws(() => readGuest(g, -1, 1), /outside/);
assert.throws(() => readGuest(g, 1.5, 1), /outside/);
assert.throws(() => readGuest({ wasmMemory: memory, guestWords: {} }, 0, 1), /no guest memory/);
// The memory grows (guest-dynamic): reads follow its buffer.
memory.grow(1);
assert.equal(readGuest(g, 0x7ff, 1), "ab");
assert.deepEqual(readWords(g), { guest: base, guestSize: size, presents: 42 });
assert.deepEqual(readWords({}), {});
console.log("guestmem: ok");
