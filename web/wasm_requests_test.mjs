// web/wasm_requests.py finds a loop that would read the stop requests once in a browser: a plain
// load of tcir_safepoint_requests in a loop that nothing can change memory in. build-wasm.sh runs
// it on every module it writes for the page (wasm_check_test.mjs has that part).
// Modules here are written by hand.
// Run: node web/wasm_requests_test.mjs   (node 22 and python3; no node_modules)
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const tmp = mkdtempSync(join(tmpdir(), "theseus-wasmrequests-"));

function leb(n) {
  const out = [];
  do {
    const b = n & 0x7f;
    n >>>= 7;
    out.push(n ? b | 0x80 : b);
  } while (n);
  return out;
}
/** A signed one, as i32.const has. */
function sleb(n) {
  const out = [];
  for (;;) {
    const b = n & 0x7f;
    n >>= 7;
    if ((n === 0 && !(b & 0x40)) || (n === -1 && b & 0x40)) return [...out, b];
    out.push(b | 0x80);
  }
}
/** An address as the linker leaves it: five bytes, whatever its size. */
const padded = (n) => [0, 7, 14, 21, 28].map((k) => ((n >>> k) & 0x7f) | (k < 28 ? 0x80 : 0));
const str = (s) => [...leb(Buffer.byteLength(s)), ...Buffer.from(s)];
const section = (id, body) => [id, ...leb(body.length), ...body];
const list = (items) => [...leb(items.length), ...items.flat()];

// Below 2^31 and above it (where i32.const is negative), plus 1- to 5-byte LEB128/SLEB128
// boundary addresses where the unsigned and signed encodings differ in length or top byte.
const ADDRESSES = [
  0x40,
  0x1234,
  0x2000,
  0x100000,
  0x08000000,
  0x52eff20c,
  0x7fffffff,
  0x80000000,
  0x92eff20c,
];
const zero = [0x41, 0];
const end = 0x0b;
const drop = 0x1a;

/** Instructions around the word at `at`. */
const word = (at) => ({
  /** Its load, with the address in the instruction, and with the address as a constant. */
  load: [...zero, 0x28, 2, ...leb(at)],
  byConstant: [0x41, ...sleb(at | 0), 0x28, 2, 0],
  /** As a rewritten atomic load is: a nop in the place of the byte it had more. */
  afterNop: [0x41, ...sleb(at | 0), 0x01, 0x28, 2, 0],
  fromLinker: [...zero, 0x28, 2, ...padded(at)],
  atomic: [...zero, 0xfe, 0x10, 2, ...leb(at)],
});
/** `f` (function 1) with `body`; function 0 is imported, 2 calls it, 3 only computes, 4 tail-calls it. */
function module(at, body, { exported = "tcir_safepoint_requests" } = {}) {
  const fn = (code) => {
    const b = [...list([[1, 0x7f]]), ...code, end];
    return [...leb(b.length), ...b];
  };
  return Buffer.from([
    ...[0, 0x61, 0x73, 0x6d, 1, 0, 0, 0],
    ...section(1, list([[0x60, 0, 0]])),
    ...section(2, list([
      [...str("env"), ...str("base"), 3, 0x7f, 0],
      [...str("env"), ...str("safepoint"), 0, 0],
      [...str("env"), ...str("memory"), 2, 3, 1, ...leb(65536)],
    ])),
    ...section(3, list([[0], [0], [0], [0]])),
    ...section(4, list([[0x70, 0, 1]])),
    // Of the globals, one is imported, and one before the word's isn't an i32.
    ...section(6, list([[0x7e, 0, 0x42, 0x7f, end], [0x7f, 0, 0x41, ...sleb(at | 0), end]])),
    ...section(7, list([[...str("f"), 0, 1], [...str(exported), 3, 2]])),
    ...section(10, list([fn(body), fn([0x10, 0]), fn([...zero, 0x28, 2, 16, drop]), fn([0x12, 0])])),
    ...section(0, [...str("name"), ...section(1, list([[1, ...str("t_401000")]]))]),
  ]);
}
let count = 0;
function check(bytes) {
  const path = join(tmp, `${count++}.wasm`);
  writeFileSync(path, bytes);
  const r = spawnSync("python3", ["-I", join(import.meta.dirname, "wasm_requests.py"), path], { encoding: "utf8" });
  return { rc: r.status, out: r.stdout + r.stderr };
}
/** The loop goes on reading the word. */
function reads(what, at, body, loads, looped) {
  const bytes = module(at, body);
  assert.ok(WebAssembly.validate(bytes), `${what}: not a valid module`);
  const r = check(bytes);
  assert.equal(r.rc, 0, `${what}: ${r.out}`);
  assert.match(r.out, new RegExp(`: ${loads} plain loads of the stop requests, ${looped} in loops: ok`), what);
}
/** A browser may read it once: the check fails and names the function. */
function silent(what, at, body) {
  const bytes = module(at, body);
  assert.ok(WebAssembly.validate(bytes), `${what}: not a valid module`);
  const r = check(bytes);
  assert.equal(r.rc, 1, `${what}: ${r.out}`);
  assert.match(r.out, /FAILED: 1 in 1 functions are in a loop that neither stores nor calls.*: t_401000$/m, what);
}

const loop = (...body) => [0x03, 0x40, ...body.flat(), end];
const when = (...body) => [0x04, 0x40, ...body.flat(), end];
const store = [...zero, ...zero, 0x36, 2, 8];

try {
  for (const at of ADDRESSES) {
    const w = word(at);
    // Op::Barrier: the load, and the safepoint's call out of the way.
    for (const load of [w.load, w.byConstant, w.afterNop, w.fromLinker]) {
      reads("a barrier", at, loop(load, when([0x10, 0]), [0x0c, 0]), 1, 1);
      reads("a barrier outside a loop", at, [...load, ...when([0x10, 0])], 1, 0);
      silent("the call lost", at, loop(load, when([0x01]), [0x0c, 0]));
    }
    // The address in a local, as the optimiser leaves it with more than one load.
    const held = [0x41, ...sleb(at | 0), 0x21, 0];
    const again = [0x20, 0, 0x28, 2, 0];
    silent("the address in a local", at, [...held, ...loop(again, [0x0d, 0])]);
    silent("the address through a local", at, loop([0x41, ...sleb(at | 0), 0x22, 0, 0x28, 2, 0], [0x0d, 0]));
    reads("the address in a local, a call", at, [...held, ...again, drop, ...loop(again, [0x10, 0], [0x0d, 0])], 2, 1);
  }
  const at = ADDRESSES[0];
  const w = word(at);
  // What else keeps the load in its place.
  reads("a store", at, loop(w.load, store, [0x0d, 0]), 1, 1);
  reads("another atomic", at, loop(w.load, [...zero, 0xfe, 0x10, 2, 4, 0x6a], [0x0d, 0]), 1, 1);
  reads("a fill", at, loop(w.load, [...zero, ...zero, ...zero, 0xfc, 11, 0], [0x0d, 0]), 1, 1);
  reads("a call through a function", at, loop(w.load, [0x10, 2], [0x0d, 0]), 1, 1);
  // An atomic load of the word is never moved, and isn't counted.
  reads("an atomic load", at, loop(w.atomic, [0x0d, 0]), 0, 0);
  // A function that may be inlined, and changes nothing.
  silent("a call of a function without a store", at, loop(w.load, [0x10, 3], [0x0d, 0]));
  // The store and the call are on ways out of the loop, or behind a branch no one takes back.
  silent("a store after the loop", at, [0x02, 0x40, ...loop(w.load, [0x0d, 1], [0x0c, 0]), end, ...store]);
  silent("a call on the way out", at, [0x02, 0x40, ...loop(w.load, when([0x10, 0], [0x0c, 2]), [0x0c, 0]), end]);
  silent("a call on the way out of a table", at, [
    ...[0x02, 0x40],
    ...loop([0x02, 0x40], w.load, [0x0e, 1, 0, 1], [end], [0x10, 0], [0x0f]),
    end,
  ]);
  // Tail calls leave the function, so they do not keep a loop polling (H208).
  silent("a return_call on the way out", at, loop(w.load, when([0x12, 0]), [0x0c, 0]));
  silent("a return_call_indirect on the way out", at, loop(w.load, when([...zero, 0x13, 0, 0]), [0x0c, 0]));
  reads("a call_indirect in the loop", at, loop(w.load, [...zero, 0x11, 0, 0], [0x0d, 0]), 1, 1);
  reads("a call to a function that tail-calls", at, loop(w.load, [0x10, 4], [0x0d, 0]), 1, 1);
  // The inner loop is the one that waits; the outer one's store doesn't help it. The other way
  // round, the inner loop's store is in the outer loop too.
  silent("a store in the loop around it", at, loop(loop(w.load, [0x0d, 0]), store, w.load, [drop], zero, [0x0d, 0]));
  reads("a store in a loop inside it", at, loop(w.load, [drop], loop(store, zero, [0x0d, 0]), zero, [0x0d, 0]), 1, 1);
  // An if with an else: both ways are in the loop.
  reads("a call in an else", at, loop(w.load, [0x04, 0x40, 0x01, 0x05, 0x10, 0, end], [0x0c, 0]), 1, 1);
  // A text without a jump back is no loop.
  reads("no jump back", at, loop(w.load, [drop]), 1, 0);
  // Constants, SIMD and the rest are skipped at their right lengths: each of these has the bytes
  // of a call or a branch inside.
  const skipped = [
    [0x43, 0x10, 0, 0x0c, 0, drop],
    [0x44, 0x0b, 0x10, 0, 0x0c, 0, 0x0b, 0x10, 0, drop],
    [0xfd, 12, ...Array(16).fill(0x0b), 0xfd, 21, 1, drop],
    [...zero, 0xfd, 0, 4, 0x10, 0xfd, 0xe1, 1, drop],
    [0x42, 0x0b, 0xa7, drop],
    [0x43, 0, 0, 0, 0, 0xfc, 0, drop],
    [0x3f, 0, drop],
  ];
  silent("a loop with more in it", at, loop(...skipped, w.load, [0x0d, 0]));

  // Not a module whose loads can be found: status 2, never 0.
  for (const [what, bytes, message] of [
    ["another export", module(at, loop(w.load, [0x0d, 0]), { exported: "tcir_max_depth" }), /no exported global tcir_safepoint_requests/],
    ["text", Buffer.from("not wasm"), /not a wasm module/],
    ["cut", module(at, w.load).subarray(0, 60), /a section runs past the end|index out of range/],
    ["an instruction it doesn't know", module(at, [...w.load, drop, 0xf0]), /instruction 0xf0/],
  ]) {
    const r = check(bytes);
    assert.equal(r.rc, 2, `${what}: ${r.out}`);
    assert.match(r.out, message, what);
  }
  console.log("wasm_requests_test: ok");
} finally {
  rmSync(tmp, { recursive: true, force: true });
}
