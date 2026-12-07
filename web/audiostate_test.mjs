// The AudioContext's state as the program sees it (audiostate.ts): only "running" plays the ring;
// suspended, iOS's "interrupted" and closed stop it (the program's queue then drains by the
// clock, host::RingQueue). A switch back to running skips what the ring held; another
// "running" doesn't.
// Run: node web/audiostate_test.mjs (node 22)
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-strip-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}
const { publishAudioState, WRITE, READ, RUNNING } = await import("./audiostate.ts");
import assert from "node:assert/strict";

const counters = new Int32Array(new SharedArrayBuffer(12));
const set = (w, r, run) => { counters[WRITE] = w; counters[READ] = r; counters[RUNNING] = run; };

// Before the first tap the context is "suspended": stopped.
set(0, 0, 0);
assert.equal(publishAudioState("suspended", counters), false);
assert.equal(counters[RUNNING], 0);

// Running: plays; the ring (empty) is left as it is.
set(4096, 4096, 0);
assert.equal(publishAudioState("running", counters), true);
assert.deepEqual([...counters], [4096, 4096, 1]);

// Playing with 8000 bytes queued, another "running": nothing skipped.
set(12096, 4096, 1);
assert.equal(publishAudioState("running", counters), true);
assert.deepEqual([...counters], [12096, 4096, 1]);

// Every other state stops it, and leaves the counters alone.
for (const state of ["suspended", "interrupted", "closed"]) {
  set(12096, 4096, 1);
  assert.equal(publishAudioState(state, counters), false, state);
  assert.deepEqual([...counters], [12096, 4096, 0], state);
}

// Back to running from interrupted: what the ring held is skipped (read = write).
set(12096, 4096, 0);
assert.equal(publishAudioState("running", counters), true);
assert.deepEqual([...counters], [12096, 12096, 1]);

console.log("audiostate: ok");
