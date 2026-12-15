// Offline check of beacon.ts, the first-party event beacon (deusex-web plans/ANALYTICS.md §3):
// the funnel's events and exactly their fields (no identifier), the stage a leave reports (before
// the tap, before the first frame, playing), once; the telemetry's opt-out (stored "off",
// ?notelemetry, GPC, DNT) stops it, also when turned off mid-page; offline or a failing send drops
// silently; the landing page's GOG clicks; and that only a hosted build with an events URL has it.
// Run: third_party/node22/bin/node web/beacon_test.mjs (needs web/node_modules: vite's oxc transform)
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const web = import.meta.dirname;
const dir = mkdtempSync(join(tmpdir(), "beacon-test-"));
const js = async (src, out) => writeFileSync(join(dir, out), (await transformWithOxc(readFileSync(join(web, src), "utf8"), src, { lang: "ts" })).code);
await js("beacon.ts", "beacon.js");
await js("telemetry.ts", "telemetry.js");

/** Every field an event may carry: nothing else, and never an identifier. */
const FIELDS = new Set(["v", "e", "p", "g", "ref", "touch", "ret", "ms", "bytes", "exp", "stage", "vis", "play"]);
const MiB = 2 ** 20;

function fakeEnv() {
  const env = { sent: [], ok: true, on: true, t: 1000, throws: false };
  return Object.assign(env, {
    send(url, body) {
      if (env.throws) throw new Error("beacon refused");
      env.sent.push({ url, ...JSON.parse(body) });
      return true;
    },
    allowed: () => env.ok,
    online: () => env.on,
    now: () => env.t,
  });
}

try {
  const { Beacon, EVENT_NAMES, watchGogLinks } = await import(join(dir, "beacon.js"));
  assert.deepEqual([...EVENT_NAMES], ["page_view", "play", "first_frame", "ready", "leave", "gog_click"]);

  // The whole funnel of a first visit.
  let env = fakeEnv();
  let b = new Beacon("https://api.test/v1/event", "play", "duk_prog", env);
  let got = [0, 0];
  b.bytes = () => got;
  b.pageView("https://news.example.org/some/path?q=secret", "retroludic.test", true);
  assert.deepEqual(env.sent[0], { url: "https://api.test/v1/event", v: 1, e: "page_view", p: "play", g: "duk_prog", ref: "news.example.org", touch: 1 });
  got = [0, 9.96 * MiB];
  env.t = 2000;
  b.play(false);
  assert.deepEqual(env.sent[1], { url: "https://api.test/v1/event", v: 1, e: "play", p: "play", g: "duk_prog", ret: 0, exp: Math.round(100 * 104857.6) });
  got = [4.02 * MiB, 9.96 * MiB];
  env.t = 5432;
  b.firstFrame();
  b.firstFrame(); // once
  assert.equal(b.stage, "frame");
  assert.deepEqual(env.sent[2], { url: "https://api.test/v1/event", v: 1, e: "first_frame", p: "play", g: "duk_prog", ms: 3400, bytes: Math.round(40 * 104857.6), exp: Math.round(100 * 104857.6) });
  env.t = 7000;
  b.ready();
  assert.equal(b.stage, "playing");
  assert.equal(env.sent[3].e, "ready");
  assert.equal(env.sent[3].ms, 5000);
  env.t = 67_400;
  b.leave();
  b.leave(); // once
  assert.deepEqual(env.sent[4], { url: "https://api.test/v1/event", v: 1, e: "leave", p: "play", g: "duk_prog", stage: "playing", vis: 66, play: 60, bytes: Math.round(40 * 104857.6), exp: Math.round(100 * 104857.6) });
  assert.equal(env.sent.length, 5);
  for (const s of env.sent) for (const k of Object.keys(s)) assert.ok(k === "url" || FIELDS.has(k), `unexpected field ${k}`);

  // A crash after the first frame (issue 1795): no ready, ever, and the leave says "crashed".
  {
    const env = fakeEnv();
    const b = new Beacon("https://api.test/v1/event", "play", "duk_prog", env);
    b.play(false);
    b.firstFrame();
    b.failed();
    b.ready();
    assert.equal(b.stage, "crashed");
    b.leave();
    assert.deepEqual(env.sent.map((x) => [x.e, x.stage]), [["play", undefined], ["first_frame", undefined], ["leave", "crashed"]]);
  }

  // Leaving before the first frame: the stage and the bytes so far, against what was expected.
  env = fakeEnv();
  b = new Beacon("/v1/event", "play", "dxd_prog", env);
  b.bytes = () => [12 * MiB, 60 * MiB];
  b.play(true);
  assert.equal(env.sent[0].ret, 1, "returning");
  env.t = 31_000;
  b.leave();
  assert.deepEqual([env.sent[1].e, env.sent[1].stage, env.sent[1].bytes, env.sent[1].exp, env.sent[1].play, env.sent[1].vis], ["leave", "loading", 12 * MiB, 60 * MiB, 0, 30]);
  // Leaving the start screen without a tap; and a frame or ready before any tap sends nothing.
  env = fakeEnv();
  b = new Beacon("/v1/event", "play", "sc_prog", env);
  b.firstFrame();
  b.ready();
  b.leave();
  assert.deepEqual(env.sent.map((s) => [s.e, s.stage]), [["leave", "start"]]);
  // The landing page: no bytes, its own stage; a same-site referrer is no referrer.
  env = fakeEnv();
  b = new Beacon("/v1/event", "landing", "", env);
  b.pageView("https://retroludic.test/play?exe=duk_prog", "retroludic.test", false);
  b.leave();
  assert.deepEqual(env.sent.map((s) => [s.e, s.p, s.g, s.ref, s.touch, s.stage, s.bytes]), [["page_view", "landing", "", "", 0, undefined, undefined], ["leave", "landing", "", undefined, undefined, "landing", undefined]]);
  b.pageView("not a url", "x", false);
  assert.equal(env.sent[2].ref, "");

  // Turned off mid-page (the notice's or privacy page's "Turn off"): nothing more, even if it is
  // turned back on (that takes effect at the next start).
  env = fakeEnv();
  b = new Beacon("/v1/event", "play", "duk_prog", env);
  b.play(false);
  env.ok = false;
  b.firstFrame();
  env.ok = true;
  b.ready();
  b.leave();
  assert.deepEqual(env.sent.map((s) => s.e), ["play"]);
  assert.equal(b.sending, false);
  // Offline: dropped, still on; a send that throws: dropped, never thrown to the game.
  env = fakeEnv();
  b = new Beacon("/v1/event", "play", "duk_prog", env);
  env.on = false;
  b.play(false);
  assert.deepEqual(env.sent, []);
  assert.equal(b.sending, true);
  env.on = true;
  env.throws = true;
  b.firstFrame();
  b.leave();
  assert.deepEqual(env.sent, []);

  // The landing page's GOG links: the card's game; other links aren't counted.
  env = fakeEnv();
  b = new Beacon("/v1/event", "landing", "", env);
  let onClick;
  watchGogLinks(b, { addEventListener: (t, f) => (t === "click" ? (onClick = f) : 0) });
  const a = (href, prog) => { const l = { href, closest: (s) => (s === "a[href]" ? l : s === "[data-prog]" && prog ? { dataset: { prog } } : null) }; return l; };
  onClick({ target: a("https://www.gog.com/en/game/deus_ex", "dxd_prog") });
  onClick({ target: a("https://gog.com.evil.test/x", "dxd_prog") });
  onClick({ target: a("https://retroludic.test/play?exe=thf_prog", "thf_prog") });
  onClick({ target: { closest: () => null } });
  assert.deepEqual(env.sent.map((s) => [s.e, s.g]), [["gog_click", "dxd_prog"]]);

  // hostedBeacon in a browser: sendBeacon with a text/plain Blob, and the telemetry's opt-out.
  const posts = [];
  const store = new Map();
  const nav = { onLine: true, maxTouchPoints: 5, sendBeacon: (url, blob) => (posts.push([url, blob]), true) };
  Object.defineProperty(globalThis, "navigator", { value: nav, configurable: true });
  const listeners = {};
  Object.assign(globalThis, {
    localStorage: { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)), removeItem: (k) => store.delete(k) },
    document: { referrer: "", visibilityState: "visible", addEventListener: (t, f) => (listeners["doc:" + t] = f) },
    location: { hostname: "retroludic.test", search: "" },
    addEventListener: (t, f) => (listeners[t] = f),
    matchMedia: () => ({ matches: false }),
  });
  const { hostedBeacon } = await import(join(dir, "beacon.js"));
  const sent = async () => Promise.all(posts.splice(0).map(async ([url, blob]) => [url, blob.type, JSON.parse(await blob.text())]));
  hostedBeacon("https://api.test/v1/event", "play", "duk_prog", new URLSearchParams("?exe=duk_prog"));
  let p = await sent();
  assert.deepEqual(p, [["https://api.test/v1/event", "text/plain", { v: 1, e: "page_view", p: "play", g: "duk_prog", ref: "", touch: 1 }]]);
  // leave at the first hidden visibilitychange, once (pagehide after it adds nothing).
  globalThis.document.visibilityState = "hidden";
  listeners["doc:visibilitychange"]();
  listeners["pagehide"]();
  p = await sent();
  assert.deepEqual(p.map((x) => [x[2].e, x[2].stage]), [["leave", "start"]]);
  // A pagehide with no visibilitychange (a navigation) also leaves.
  hostedBeacon("/v1/event", "landing", "", new URLSearchParams(""));
  listeners["pagehide"]();
  assert.deepEqual((await sent()).map((x) => x[2].e), ["page_view", "leave"]);
  // The opt-outs: nothing at all.
  for (const [what, set] of [
    ["stored off", () => store.set("theseus-telemetry", "off")],
    ["?notelemetry", () => "notelemetry"],
    ["GPC", () => (nav.globalPrivacyControl = true)],
    ["DNT", () => (nav.doNotTrack = "1")],
  ]) {
    store.clear();
    delete nav.globalPrivacyControl;
    delete nav.doNotTrack;
    const q = set() === "notelemetry" ? "?exe=duk_prog&notelemetry" : "?exe=duk_prog";
    const ob = hostedBeacon("/v1/event", "play", "duk_prog", new URLSearchParams(q));
    ob.play(false);
    ob.leave();
    assert.deepEqual(await sent(), [], what);
    assert.equal(ob.sending, false, what);
  }
  // "logs" (the visitor allowed ?telemetry links) is not an opt-out.
  store.clear();
  delete nav.globalPrivacyControl;
  delete nav.doNotTrack;
  store.set("theseus-telemetry", "logs");
  hostedBeacon("/v1/event", "play", "duk_prog", new URLSearchParams("?exe=duk_prog"));
  assert.equal((await sent()).length, 1);
  // Offline in the browser: nothing posted.
  nav.onLine = false;
  hostedBeacon("/v1/event", "play", "duk_prog", new URLSearchParams("?exe=duk_prog"));
  assert.deepEqual(await sent(), []);

  // A return visit: the game's downloads are in OPFS (<game>/cache, opfs.ts), not just its own
  // writes (<game>/files); none, or no storage at all: not returning.
  const { hasGameFiles } = await import(join(dir, "beacon.js"));
  const dirOf = (entries) => ({ async getDirectoryHandle(n) { if (!(n in entries)) throw new DOMException("no", "NotFoundError"); return entries[n]; }, async *keys() { yield* Object.keys(entries); } });
  nav.storage = { getDirectory: async () => dirOf({ duk_prog: dirOf({ cache: dirOf({ "DUKE3D.GRP": {} }), files: dirOf({}) }), sc_prog: dirOf({ cache: dirOf({}), files: dirOf({ "save.sav": {} }) }) }) };
  assert.equal(await hasGameFiles("duk_prog"), true, "downloads kept: returning");
  assert.equal(await hasGameFiles("sc_prog"), false, "only the game's writes: not returning");
  assert.equal(await hasGameFiles("dxd_prog"), false, "nothing: not returning");
  nav.storage = undefined;
  assert.equal(await hasGameFiles("duk_prog"), false, "no storage API");

  // Only a hosted build with an events URL has a beacon: the default build and the dev server
  // none (config.ts EVENTS_URL; host.ts and landing.ts create one only with it).
  const config = readFileSync(join(web, "config.ts"), "utf8");
  assert.match(config, /export const EVENTS_URL = HOSTED && import\.meta\.env\.VITE_THESEUS_EVENTS_URL \?/);
  assert.match(readFileSync(join(web, "host.ts"), "utf8"), /const beacon = HOSTED && EVENTS_URL \? hostedBeacon\(/);
  assert.match(readFileSync(join(web, "site/landing.ts"), "utf8"), /if \(EVENTS_URL\) watchGogLinks\(hostedBeacon\(/);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.log("beacon: ok");
