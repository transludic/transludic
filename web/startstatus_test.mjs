// Offline check of startstatus.ts: what the page says while a game starts (issue 317).
// Run: node web/startstatus_test.mjs (node 22)
import assert from "node:assert/strict";

if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const { StartStatus, statusLine, STALL_MS, GIVE_UP_MS } = await import("./startstatus.ts");

let t = 0;
const clock = () => t;
const line = (s) => statusLine(s.view());

// Before the first frame: the download (start.ts's bar says the bytes), then the stages, with the
// seconds since the tap.
{
  t = 0;
  const s = new StartStatus(clock);
  assert.equal(line(s), undefined);
  t = 3600;
  s.wasmDone();
  assert.equal(line(s), "Compiling game code… 3 s");
  t = 4800;
  s.instantiated();
  assert.equal(line(s), "Starting game… 4 s");
  // A late wasmDone (its last progress after the instantiation) doesn't go back.
  s.wasmDone();
  assert.equal(s.view().stage, "start");
}

// Halo as measured (issue 317): the splash presented once at 4.8 s, nothing new until the menu at
// 11.3 s while it reads ui.map: "Loading…" from 2 s after the splash, counting, kept through a
// stretch without reads, gone at the menu's frames, and for good once they're steady.
{
  t = 0;
  const s = new StartStatus(clock);
  s.wasmDone();
  s.instantiated();
  s.fileReads(40);
  t = 4800;
  s.frame();
  let reads = 40;
  const read = (at) => { t = at; s.fileReads(reads += 3); };
  read(5000);
  assert.equal(line(s), undefined, "just after the first frame: nothing yet");
  read(4800 + STALL_MS);
  assert.equal(line(s), "Loading… 2 s");
  read(9000);
  // No reads for a while (computing between them): still loading, the count goes on.
  t = 10900;
  assert.equal(line(s), "Loading… 6 s");
  t = 11300;
  s.frame();
  assert.equal(line(s), undefined, "a new frame clears it");
  for (let k = 1; k <= 5; k++) {
    t = 11300 + 33 * k;
    s.frame();
  }
  assert.ok(s.finished, "steady frames end it");
  read(30000);
  assert.equal(line(s), undefined, "ended for good, even if frames stop (a still menu)");
}

// A still screen without reads (Duke's logos, shown for a time; a splash waiting for a click):
// the game's own, no "Loading…".
{
  t = 0;
  const s = new StartStatus(clock);
  s.instantiated();
  s.fileReads(10);
  t = 1000;
  s.frame();
  for (t = 1000; t < 20000; t += 250) {
    s.fileReads(10);
    assert.equal(line(s), undefined, `still screen at ${t} ms`);
  }
}

// The player clicks the still splash while it loads (is it alive?): the status stays (there's no
// input() to end it; only frames or the time limit do).
{
  t = 0;
  const s = new StartStatus(clock);
  s.instantiated();
  s.fileReads(0);
  t = 1000;
  s.frame();
  t = 3500;
  s.fileReads(4);
  assert.equal(line(s), "Loading… 2 s");
  assert.equal(s.input, undefined, "input doesn't end the status");
  t = 6000;
  s.fileReads(9);
  assert.equal(line(s), "Loading… 5 s");
}


// Reading but never presenting steadily: ended GIVE_UP_MS after the first frame.
{
  t = 0;
  const s = new StartStatus(clock);
  s.instantiated();
  s.fileReads(0);
  t = 500;
  s.frame();
  t = 500 + STALL_MS + 1000;
  s.fileReads(1);
  assert.equal(line(s), "Loading… 3 s");
  t = 500 + GIVE_UP_MS + 1;
  s.fileReads(2);
  assert.equal(line(s), undefined);
  assert.ok(s.finished);
}

// Frames sampled (the page's timer reads framesShown every 250 ms): a jump of 5 is steady; a
// splash drawn twice (two frames, then nothing) isn't.
{
  t = 0;
  const s = new StartStatus(clock);
  s.instantiated();
  s.fileReads(0);
  t = 4000;
  s.frames(2);
  assert.equal(s.view().stage, "running");
  t = 6500;
  s.fileReads(5);
  assert.equal(line(s), "Loading… 2 s");
  t = 9000;
  s.frames(2);
  assert.equal(line(s), "Loading… 5 s", "the same count: no new frame");
  t = 9250;
  s.frames(9);
  assert.ok(s.finished);
}

console.log("startstatus_test: ok");
