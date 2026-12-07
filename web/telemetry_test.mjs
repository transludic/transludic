// Offline check of telemetry.ts's hosted filter: an unsampled hosted session (what most visitors
// are) posts its faked-feature table ("faked", testrun.ts) but never an input recording, and holds
// everything until the start screen's tap (release).
// Run: node web/telemetry_test.mjs (node 22)
import assert from "node:assert/strict";

// A plain `node web/<name>_test.mjs` (merge-fixes runs every web test so): telemetry.ts needs
// node's type transform (node 22: --experimental-transform-types), so without it the test starts
// itself again with it, as guestmem_test.mjs does. (Its import of the module below is dynamic.)
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

// The browser globals the constructor touches.
const posts = [];
Object.assign(globalThis, {
  addEventListener() {},
  document: { addEventListener() {}, visibilityState: "visible" },
  location: { search: "?exe=sc_prog&secret=1", href: "https://example.test/play.html" },
  devicePixelRatio: 2, innerWidth: 800, innerHeight: 600, crossOriginIsolated: true,
  visualViewport: undefined,
  setInterval: () => 0,
  Worker: class { constructor() { throw new Error("no workers here"); } },
  fetch: (url, init) => { posts.push(JSON.parse(init.body)); return Promise.resolve(); },
});
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "test", hardwareConcurrency: 4, sendBeacon() {} }, configurable: true });
const { Telemetry } = await import("./telemetry.ts");

const kinds = () => posts.flatMap((p) => p.samples.map((s) => s.kind));
const t = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: false });
t.sample({ kind: "faked", exe: "sc_prog", faked: [{ kind: "stub", area: "dsound", what: "IDirectSound3DBuffer", n: 1 }] });
t.sample({ kind: "input", events: [[1, 2, 3]] });
t.sample({ kind: "mark", name: "menu" });
await t.flush();
assert.deepEqual(posts, [], "nothing before the tap");
t.release();
await t.flush();
assert.deepEqual(kinds(), ["start", "faked"], "unsampled: start and the faked table; no input, no mark");
assert.equal(posts[0].samples[1].faked[0].what, "IDirectSound3DBuffer");
assert.equal(posts[0].samples[0].params, "?exe=sc_prog", "only the known page parameters");

// A sampled session sends the rest too, but still never input.
posts.length = 0;
const s = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: true });
s.sample({ kind: "input", events: [] });
s.sample({ kind: "mark", name: "level" });
s.release();
await s.flush();
assert.deepEqual(kinds(), ["start", "mark"]);
console.log("telemetry: ok");
