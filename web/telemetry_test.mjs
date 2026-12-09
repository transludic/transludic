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
const store = new Map();
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) };
const { Telemetry, telemetrySampled, noticeText, allowLinkLogs, linkAllowed, linkAsk } = await import("./telemetry.ts");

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

// The page's own failures (gpuloss.ts) are crash reports too: sent by an unsampled session.
posts.length = 0;
const u = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: false });
u.sample({ kind: "gpu-blocked", why: "webgl" });
u.sample({ kind: "unhandledrejection", signature: "x", name: "TypeError", message: "m", at: "a.js:1" });
u.release();
await u.flush();
assert.deepEqual(kinds(), ["start", "gpu-blocked", "unhandledrejection"], "unsampled: gpu-blocked and unhandledrejection go");

// Who sends the full log: a random fraction of sessions; a ?telemetry link only in a browser whose
// visitor allowed it here before (stored). Someone else's link turns nothing on.
const link = new URLSearchParams("?exe=sc_prog&telemetry");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.05), true, "the random draw");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.5), false);
assert.equal(telemetrySampled(link, 0.1, 0.5), false, "a ?telemetry link alone samples nothing");
allowLinkLogs();
assert.equal(store.get("theseus-telemetry"), "logs");
assert.equal(telemetrySampled(link, 0.1, 0.5), true, "the link, in a browser that allowed it");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.5), false, "the opt-in alone: the random draw as usual");
assert.equal(telemetrySampled(link, 0, 0.5), true);
store.clear();

// The notice says that logs go, from how many sessions, what is in them, and how to turn it off.
const unsampled = noticeText({ on: true, sampled: false, byLink: false, fraction: 0.1 });
assert.match(unsampled, /random 10% of sessions/);
assert.match(unsampled, /log/);
assert.match(unsampled, /files|settings|errors/);
const picked = noticeText({ on: true, sampled: true, byLink: false, fraction: 0.1 });
assert.match(picked, /This session/);
assert.match(picked, /random 10%/);
assert.match(noticeText({ on: true, sampled: true, byLink: true, fraction: 0.1 }), /This session sends the game's full log/);
assert.doesNotMatch(noticeText({ on: true, sampled: false, byLink: false, fraction: 0 }), /%/, "no sampling: no sentence about it");
assert.match(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1 }), /off for this browser/);
// A build with the coverage variant for this game: one sentence on it, with its share.
const cov = noticeText({ on: true, sampled: false, byLink: false, fraction: 0.1, coverage: 5 });
assert.match(cov, /A random 5% of visitors also run a slower build of the game that uploads which parts of its code ran: no personal data and no log\./);
assert.doesNotMatch(unsampled, /code ran/, "no coverage build: no sentence about it");
assert.doesNotMatch(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1, coverage: 5 }), /code ran/);
// A ?cov=1 link asks too (coverage.ts takes linkAllowed): the notice names what each link asks for.
assert.equal(linkAsk(new URLSearchParams("?exe=sc_prog")), "");
assert.match(linkAsk(new URLSearchParams("?cov=1")), /^This link \(\?cov=1\) asks to send which parts of the game's code ran/);
assert.match(linkAsk(new URLSearchParams("?telemetry&cov=1")), /\(\?telemetry, \?cov=1\).*full log.*code ran/);
assert.equal(linkAsk(new URLSearchParams("?cov=0")), "");
assert.equal(linkAllowed(), false);
allowLinkLogs();
assert.equal(linkAllowed(), true);
store.clear();
console.log("telemetry: ok");
