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

/** Every assertion, against `publish` (audiostate.ts's, or one of the mutants below). */
function check(publish) {
  const counters = new Int32Array(new SharedArrayBuffer(12));
  const set = (w, r, run) => { counters[WRITE] = w; counters[READ] = r; counters[RUNNING] = run; };

  // Before the first tap the context is "suspended": stopped.
  set(0, 0, 0);
  assert.equal(publish("suspended", counters), false);
  assert.equal(counters[RUNNING], 0);

  // Running: plays; the ring (empty) is left as it is.
  set(4096, 4096, 0);
  assert.equal(publish("running", counters), true);
  assert.deepEqual([...counters], [4096, 4096, 1]);

  // Playing with 8000 bytes queued, another "running": nothing skipped.
  set(12096, 4096, 1);
  assert.equal(publish("running", counters), true);
  assert.deepEqual([...counters], [12096, 4096, 1]);

  // Every other state stops it, and leaves the counters alone.
  for (const state of ["suspended", "interrupted", "closed"]) {
    set(12096, 4096, 1);
    assert.equal(publish(state, counters), false, state);
    assert.deepEqual([...counters], [12096, 4096, 0], state);
  }

  // Back to running from interrupted: what the ring held is skipped (read = write).
  set(12096, 4096, 0);
  assert.equal(publish("running", counters), true);
  assert.deepEqual([...counters], [12096, 12096, 1]);
}

check(publishAudioState);

// The test checks the behaviour, not just that audiostate.ts exists: each mutant fails it.
// The logic before audiostate.ts (audio.ts onstatechange, main) without its skip: the ring's
// stale bytes would play after a resume, though the program counted them drained already.
const noSkip = (state, c) => {
  const running = state === "running";
  Atomics.store(c, RUNNING, running ? 1 : 0);
  return running;
};
// "interrupted" (iOS: a call, another app's audio) taken as playing: the program would wait on a
// ring nothing reads.
const interruptedPlays = (state, c) => publishAudioState(state === "interrupted" ? "running" : state, c);
for (const [name, mutant] of [["no skip on resume", noSkip], ["interrupted plays", interruptedPlays]]) {
  assert.throws(() => check(mutant), assert.AssertionError, `the test passes with ${name}`);
}

console.log("audiostate: ok");
