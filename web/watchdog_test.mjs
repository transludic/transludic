// Offline check of the telemetry's watchdog and consent (issue 335): the watchdog worker
// (watchdog.ts) posts by itself, so a hosted session must not start it before the start screen's
// tap (Telemetry.release), and the start screen's "Turn off" (Telemetry.disable) must stop it.
// Also watchdog.ts itself: no post without its init, and none after {stop}.
// Run: node web/watchdog_test.mjs (node 22)
import assert from "node:assert/strict";

// telemetry.ts needs node's type transform (see telemetry_test.mjs): start again with it.
if (!process.features.typescript) {
  const { spawnSync } = await import("node:child_process");
  const flags = ["--experimental-transform-types", "--disable-warning=ExperimentalWarning", ...process.execArgv];
  const r = spawnSync(process.execPath, [...flags, ...process.argv.slice(1)], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}

// The browser globals Telemetry's constructor touches, and a Worker that records what it's told.
const workers = [];
class FakeWorker {
  constructor(url) {
    this.url = String(url);
    this.messages = [];
    this.terminated = false;
    workers.push(this);
  }
  postMessage(m) {
    if (!this.terminated) this.messages.push(m);
  }
  terminate() {
    this.terminated = true;
  }
}
const intervals = [];
Object.assign(globalThis, {
  addEventListener() {},
  document: { addEventListener() {}, visibilityState: "visible" },
  location: { search: "?exe=sc_prog", href: "https://example.test/play.html" },
  devicePixelRatio: 1, innerWidth: 800, innerHeight: 600, crossOriginIsolated: true,
  visualViewport: undefined, screen: { width: 1920, height: 1080 },
  setInterval: (f) => intervals.push(f),
  Worker: FakeWorker,
  fetch: () => Promise.resolve(),
});
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "test", hardwareConcurrency: 4, sendBeacon() {} }, configurable: true });
const { Telemetry } = await import("./telemetry.ts");
const URL_ = "https://example.test/api/telemetry";
/** Whether any watchdog was given somewhere to post. */
const toldUrl = () => workers.some((w) => !w.terminated && w.messages.some((m) => m.init?.url));

// Hosted: nothing before the tap.
{
  workers.length = 0;
  const t = new Telemetry(URL_, { hosted: true, sampled: false });
  t.threads(new SharedArrayBuffer(64), 0, 1);
  assert.equal(toldUrl(), false, "hosted: no watchdog with an endpoint before the tap");
  t.release();
  assert.equal(toldUrl(), true, "hosted: the watchdog starts at the tap");
  assert.ok(workers[0].messages.some((m) => m.threads), "the thread slots given before the tap reach it");
  // Turn off after the tap: the watchdog stops.
  t.disable();
  assert.equal(toldUrl(), false, "Turn off: the watchdog is stopped");
  assert.ok(workers[0].messages.some((m) => m.stop), "and told to stop before it is terminated");
}

// Hosted, turned off on the start screen before the tap: never a watchdog.
{
  workers.length = 0;
  const t = new Telemetry(URL_, { hosted: true, sampled: false });
  t.disable();
  t.release();
  assert.equal(workers.length, 0, "turned off before the tap: no watchdog at all");
}

// The dev server's ?telemetry (not held): at once, as before.
{
  workers.length = 0;
  new Telemetry("./__telemetry");
  assert.equal(toldUrl(), true, "dev ?telemetry: the watchdog starts at once");
}

// watchdog.ts itself, with a clock and timers of the test's.
{
  let now = 0;
  const ticks = [];
  const posts = [];
  const saved = { setInterval: globalThis.setInterval, fetch: globalThis.fetch, performance: globalThis.performance };
  globalThis.setInterval = (f) => ticks.push(f);
  globalThis.fetch = (url, init) => {
    posts.push({ url, body: JSON.parse(init.body) });
    return Promise.resolve();
  };
  Object.defineProperty(globalThis, "performance", { value: { now: () => now, timeOrigin: 0 }, configurable: true });
  globalThis.onmessage = null; // (a worker global the module sets)
  await import("./watchdog.ts");
  const send = (data) => globalThis.onmessage({ data });
  const tick = (ms) => {
    now += ms;
    for (const f of ticks) f();
  };
  // Beats without an init: nothing can be posted.
  send({ beat: 0, visible: true });
  tick(20000);
  assert.equal(posts.length, 0, "no init: no post");
  send({ init: { url: URL_, session: "s1", origin: 0 } });
  send({ beat: now, visible: true });
  tick(9000);
  assert.equal(posts.length, 1, "blocked for 9 s after its init: one pageBlocked");
  assert.equal(posts[0].body.samples[0].kind, "pageBlocked");
  send({ stop: true });
  send({ beat: now, visible: true });
  tick(30000);
  assert.equal(posts.length, 1, "after {stop}: no pageResumed, no pageBlocked");
  globalThis.setInterval = saved.setInterval;
  globalThis.fetch = saved.fetch;
  Object.defineProperty(globalThis, "performance", { value: saved.performance, configurable: true });
}
console.log("watchdog: ok");
