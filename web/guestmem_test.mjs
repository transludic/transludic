// Offline check of guestmem.ts: guest addresses land at the published base in wasm memory, reads
// past the guest's size or before the words exist fail, and the words read as numbers.
// Run: node --experimental-strip-types web/guestmem_test.mjs
import assert from "node:assert/strict";
import { readGuest, readWords } from "./guestmem.ts";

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
