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
const listeners = new Map();
Object.assign(globalThis, {
  addEventListener(type, f) { listeners.set(type, [...(listeners.get(type) ?? []), f]); },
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
const { Telemetry, telemetrySampled, noticeText, telemetryNotice, allowLinkLogs, linkAllowed, linkAsk } = await import("./telemetry.ts");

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

// Issue 1826: a rejection is sent once, as "unhandledrejection" (gpuloss.ts watchRejections), not
// also as an "error" by the Telemetry's own listener.
assert.equal(listeners.get("unhandledrejection"), undefined, "Telemetry doesn't listen for rejections itself");
assert.ok(listeners.get("error")?.length, "(it still takes uncaught errors)");
// Issue 1826: a rejection in a loop is one report per signature, and rejections count against the
// session's cap (MAX_CRASHES, 50) with the other failures.
posts.length = 0;
const f = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: false });
for (let i = 0; i < 1000; i++) f.sample({ kind: "unhandledrejection", signature: "TypeError: x is N @ a.js", name: "TypeError", message: `x is ${i}`, at: "a.js:1:2" });
f.release();
await f.flush();
assert.deepEqual(kinds(), ["start", "unhandledrejection"], "a loop: one report");
posts.length = 0;
const g = new Telemetry("https://example.test/api/telemetry", { hosted: true, sampled: false });
for (let i = 0; i < 1000; i++) g.sample({ kind: "unhandledrejection", signature: `E${i}`, name: "Error", message: `E${i}`, at: "" });
g.sample({ kind: "fail", fail: "trap" });
g.release();
await g.flush();
assert.equal(kinds().filter((k) => k === "unhandledrejection").length, 50, "distinct rejections: capped at MAX_CRASHES");
assert.ok(!kinds().includes("fail"), "and they use up the same cap");
assert.equal(g["rejections"].size, 50, "signatures past the cap aren't kept (memory stays bounded)");

// Who sends the full log: a random fraction of sessions; a ?telemetry link only in a browser whose
// visitor allowed it here before (stored). Someone else's link turns nothing on.
const link = new URLSearchParams("?exe=sc_prog&telemetry");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.05), true, "the random draw");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.5), false);
assert.equal(telemetrySampled(link, 0.1, 0.5), false, "a ?telemetry link alone samples nothing");
allowLinkLogs(link);
assert.equal(telemetrySampled(link, 0.1, 0.5), true, "the link, in a browser that allowed it");
assert.equal(telemetrySampled(new URLSearchParams("?telemetry&exe=sc_prog"), 0.1, 0.5), true, "the same link (its parameters in another order)");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog"), 0.1, 0.5), false, "the opt-in alone: the random draw as usual");
assert.equal(telemetrySampled(link, 0, 0.5), true);
// Issue 1826: "Allow" says "this link", so it allows this link only: not another ?telemetry link
// (another game, another token), and not an older all-links grant ("logs").
assert.equal(telemetrySampled(new URLSearchParams("?exe=duk_prog&telemetry"), 0.1, 0.5), false, "another game's ?telemetry link");
assert.equal(telemetrySampled(new URLSearchParams("?exe=sc_prog&telemetry=abc"), 0.1, 0.5), false, "another token");
store.set("theseus-telemetry", "off");
assert.equal(telemetrySampled(link, 0.1, 0.5), false, "turned off: no link either");
store.clear();
store.set("theseus-telemetry", "logs");
assert.equal(telemetrySampled(link, 0.1, 0.5), false, "the old all-links grant grants nothing");
store.clear();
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
// A build with the event beacon (beacon.ts): one plain sentence on what it counts, with no
// identifier; the same "Turn off" stops it, and the off line names it. A build with the beacon
// but no telemetry server: the sentence alone.
const ev = noticeText({ on: true, sampled: false, byLink: false, fraction: 0.1, events: true });
assert.match(ev, /It also counts how far each visit gets \(page opened, game started, loaded or left, with the bytes downloaded, the country, the browser and whether it has a touch screen\), with no identifier and no IP address kept\. Never your keystrokes/);
assert.doesNotMatch(unsampled, /counts how far/, "no beacon: no sentence about it");
assert.equal(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1, events: true }), "Crash reports, logs and anonymous counts are off for this browser. ");
assert.equal(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1, coverage: 5, events: true }), "Crash reports, logs, code coverage and anonymous counts are off for this browser. ");
assert.equal(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1 }), "Crash reports and logs are off for this browser. ");
assert.match(noticeText({ on: true, sampled: false, byLink: false, fraction: 0.1, events: true, telemetry: false }), /^This page counts how far each visit gets .*no IP address kept\. $/);
assert.equal(noticeText({ on: false, sampled: false, byLink: false, fraction: 0.1, events: true, telemetry: false }), "Anonymous counts are off for this browser. ");
// The notice on the start screen of a build with the beacon and no telemetry server: shown with
// the beacon's sentence while it runs; "Turn off" stores the shared opt-out; nothing under GPC/DNT
// (the beacon is off by the browser's setting: "off" without a stored choice).
{
  const el = () => ({ children: [], text: "", set textContent(t) { this.text = t; this.children = []; }, get textContent() { return this.text || this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join(""); },
    replaceChildren(...c) { this.children = c; this.text = ""; }, append(...c) { this.children.push(...c); }, remove() { this.removed = true; } });
  globalThis.document.createElement = el;
  const screen = { kids: [], appendChild(c) { this.kids.push(c); } };
  const line = telemetryNotice(screen, undefined, 0.1, 0, "on", false);
  assert.equal(screen.kids.length, 1);
  assert.match(line.textContent, /^This page counts how far each visit gets .*Turn off$/);
  const off = line.children.find((c) => typeof c !== "string");
  off.onclick({ preventDefault() {} });
  assert.equal(store.get("theseus-telemetry"), "off");
  assert.match(line.textContent, /^Anonymous counts are off for this browser\. Turn on$/);
  store.clear();
  const screen2 = { kids: [], appendChild(c) { this.kids.push(c); } };
  telemetryNotice(screen2, undefined, 0.1, 0, "off", false);
  assert.equal(screen2.kids.length, 0, "off by the browser's setting: no notice");
  // A build with neither (the line isn't even asked for by host.ts) and telemetry off by GPC: none.
  telemetryNotice(screen2, undefined, 0.1, 0, "", true);
  assert.equal(screen2.kids.length, 0);
}
// A ?cov=1 link asks too (coverage.ts takes linkAllowed): the notice names what each link asks for.
assert.equal(linkAsk(new URLSearchParams("?exe=sc_prog")), "");
assert.match(linkAsk(new URLSearchParams("?cov=1")), /^This link \(\?cov=1\) asks to send which parts of the game's code ran/);
assert.match(linkAsk(new URLSearchParams("?telemetry&cov=1")), /\(\?telemetry, \?cov=1\).*full log.*code ran/);
assert.equal(linkAsk(new URLSearchParams("?cov=0")), "");
const covLink = new URLSearchParams("?exe=sc_prog&cov=1");
assert.equal(linkAllowed(covLink), false);
allowLinkLogs(covLink);
assert.equal(linkAllowed(covLink), true);
assert.equal(linkAllowed(new URLSearchParams("?exe=duk_prog&cov=1")), false, "another link: not allowed");
assert.match(noticeText({ on: true, sampled: true, byLink: true, fraction: 0.1 }), /allowed it for this link\./);
store.clear();
console.log("telemetry: ok");
