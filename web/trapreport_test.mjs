// Offline check of trapreport.ts (worker.ts's report for a program that stopped by itself): the
// kind from the error, the engine's stack (deusex-web issue 1860: a bare "RuntimeError:
// unreachable executed" said nothing about where), and the guest's state never overriding them.
// Run: node web/trapreport_test.mjs (node 22)
import assert from "node:assert/strict";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const { trapFields } = await import("./trapreport.ts");

// A trap with a stack: kind trap, the message, the stack (wasm frames) kept.
const trap = new Error("unreachable executed");
trap.stack = "RuntimeError: unreachable executed\n    at dos::flat::bios::mouse_events (wasm-function[123]:0x4567)";
let f = trapFields(trap);
assert.equal(f.kind, "trap");
assert.equal(f.msg, "Error: unreachable executed");
assert.match(f.stack, /mouse_events \(wasm-function\[123\]/);

// The guest's state joins in, but never overrides kind, msg or stack.
f = trapFields(trap, { kind: "x", msg: "y", stack: "z", eip: "0x401000", thread: 1 });
assert.deepEqual([f.kind, f.msg, f.eip, f.thread], ["trap", "Error: unreachable executed", "0x401000", 1]);
assert.match(f.stack, /mouse_events/);

// A long stack is cut at 3000 characters.
const long = new Error("x");
long.stack = "y".repeat(5000);
assert.equal(trapFields(long).stack.length, 3000);

// Kinds: the host's stack overflowing, memory running out; a non-Error has no stack.
assert.equal(trapFields(new RangeError("Maximum call stack size exceeded")).kind, "stack");
assert.equal(trapFields(new Error("Out of memory")).kind, "oom");
f = trapFields("unreachable");
assert.deepEqual(f, { kind: "trap", msg: "unreachable" });

console.log("trapreport_test: ok");
