// Offline check of public/sw.js (the page's service worker): the copy of a kept answer is stored
// inside the fetch event's waitUntil, so a browser (WebKit) can't end the worker while a large
// wasm is still being written to the cache, leaving an offline return visit with nothing to load.
// Run: third_party/node22/bin/node web/sw_test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const listeners = {};
const stored = [];
let putDone;
let cachedCopy;
const self = {
  location: { origin: "https://play.test" },
  addEventListener: (t, f) => (listeners[t] = f),
  skipWaiting() {}, clients: { claim: async () => {} },
};
const caches = {
  open: async () => ({ put: (key, r) => new Promise((ok) => (putDone = () => { stored.push(key); ok(); })) }),
  match: async () => cachedCopy,
};
const fetch = async () => Object.defineProperty(new Response("wasm bytes", { status: 200 }), "type", { value: "basic" });
const ctx = vm.createContext({ self, caches, fetch, Headers, Response, URL, console });
vm.runInContext(readFileSync(new URL("./public/sw.js", import.meta.url), "utf8"), ctx);

const waited = [];
let answered;
listeners.fetch({
  request: { method: "GET", url: "https://play.test/dxd_prog.wasm", mode: "cors", cache: "default", headers: new Headers() },
  respondWith: (p) => (answered = p),
  waitUntil: (p) => waited.push(p),
});
const response = await answered;
assert.equal(response.status, 200);
await new Promise((ok) => setTimeout(ok, 10));
assert.equal(waited.length, 1, "the cache write is not under the event's waitUntil");
let settled = false;
waited[0].then(() => (settled = true));
await new Promise((ok) => setTimeout(ok, 10));
assert.equal(settled, false, "waitUntil settled before the write finished");
putDone();
await waited[0];
assert.deepEqual(stored, ["https://play.test/dxd_prog.wasm"]);

// A waitUntil that throws (the event no longer extendable) doesn't turn a fresh answer into the
// cache's stale copy, or a first visit's into a failure.
for (const stale of [new Response("stale bytes", { status: 200 }), undefined]) {
  cachedCopy = stale;
  let fresh;
  listeners.fetch({
    request: { method: "GET", url: "https://play.test/dxd_prog.wasm", mode: "cors", cache: "default", headers: new Headers() },
    respondWith: (p) => (fresh = p),
    waitUntil: () => { throw new DOMException("not extendable", "InvalidStateError"); },
  });
  const r = await fresh;
  assert.equal(await r.text(), "wasm bytes", stale ? "a throwing waitUntil served the stale copy" : "a throwing waitUntil failed a first visit");
}
console.log("sw_test: ok");
