// Offline check of testrun.ts's load_failure report (winapi program.rs report_failure: a DLL of
// the program that didn't load): logged, kept for test runs (theseusLoadFailures), and sent to
// telemetry, which a hosted unsampled session posts too (telemetry.ts CRASH_KINDS).
// Run: node web/testrun_test.mjs (node 22)
import assert from "node:assert/strict";

// testrun.ts and telemetry.ts need node's type transform (node 22: --experimental-transform-types):
// without it the test starts itself again with it, as telemetry_test.mjs does.
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

const posts = [];
Object.assign(globalThis, {
  addEventListener() {},
  document: { addEventListener() {}, visibilityState: "visible" },
  location: { search: "?exe=dxd_prog", href: "https://example.test/play.html" },
  devicePixelRatio: 2, innerWidth: 800, innerHeight: 600, crossOriginIsolated: true,
  visualViewport: undefined,
  setInterval: () => 0,
  Worker: class { constructor() { throw new Error("no workers here"); } },
  fetch: (url, init) => { posts.push(JSON.parse(init.body)); return Promise.resolve(); },
});
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "test", hardwareConcurrency: 4, sendBeacon() {} }, configurable: true });
const warned = [];
console.warn = (text) => warned.push(String(text));
const { Telemetry } = await import("./telemetry.ts");
const { TestRun } = await import("./testrun.ts");

const telemetry = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: false });
const memory = new WebAssembly.Memory({ initial: 1, maximum: 2, shared: true });
const run = new TestRun(memory, "dxd_prog", telemetry);
run.report("load_failure", JSON.stringify({ kind: "load-failure", module: "SoftDrv.dll", why: "its image can't be read" }));
telemetry.release();
await telemetry.flush();

const samples = posts.flatMap((p) => p.samples);
const failure = samples.find((s) => s.kind === "load-failure");
assert.ok(failure, `an unsampled hosted session posts it: ${JSON.stringify(samples.map((s) => s.kind))}`);
assert.equal(failure.module, "SoftDrv.dll");
assert.equal(failure.exe, "dxd_prog");
assert.equal(globalThis.theseusLoadFailures.length, 1);
assert.ok(warned.some((w) => w.startsWith("THESEUS_LOAD_FAILURE ")), "logged");
// The same failure again (a game retrying a missing DLL every frame): not sent again; and many
// different ones stay within telemetry's crash budget (MAX_CRASHES).
posts.length = 0;
for (let i = 0; i < 5; i++) run.report("load_failure", JSON.stringify({ kind: "load-failure", module: "SoftDrv.dll", why: "its image can't be read" }));
await telemetry.flush();
assert.equal(posts.flatMap((p) => p.samples).filter((s) => s.kind === "load-failure").length, 0, "a repeat isn't sent");
assert.equal(globalThis.theseusLoadFailures.length, 1);
for (let i = 0; i < 500; i++) run.report("load_failure", JSON.stringify({ kind: "load-failure", module: `M${i}.dll`, why: "x" }));
await telemetry.flush();
const sent = posts.flatMap((p) => p.samples).filter((s) => s.kind === "load-failure").length;
assert.ok(sent > 0 && sent <= 50, `bounded by the crash budget: ${sent}`);
console.log("testrun: ok");
