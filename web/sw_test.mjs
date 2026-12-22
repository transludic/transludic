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

// Offline page navigations (issue 2728). Cloudflare Pages answers /play.html with a 308 to /play, so only
// /play is ever stored; a browser that doesn't keep the 308 itself (Safari, by the report) asks here for
// /play.html again. Links and the store's keys as the worker sees them:
const navigate = async ({ url, online, store = {}, mode = "navigate" }) => {
  const seen = { put: [], fetched: [], matched: [] };
  const ls = {};
  const ctx = vm.createContext({
    self: { ...self, addEventListener: (t, f) => (ls[t] = f) },
    caches: {
      open: async () => ({ put: async (key) => void seen.put.push(key) }),
      // (A stored value: its body, or [body, its Date header].)
      match: async (key) => (seen.matched.push(key), key in store
        ? new Response([store[key]].flat()[0], { status: 200, headers: [store[key]].flat()[1] ? { Date: store[key][1] } : {} })
        : undefined),
    },
    fetch: async (r) => {
      seen.fetched.push(r.url);
      if (!online) throw new TypeError("Load failed");
      return online();
    },
    Headers, Response, URL, console,
  });
  vm.runInContext(readFileSync(new URL("./public/sw.js", import.meta.url), "utf8"), ctx);
  let answered;
  const keep = [];
  ls.fetch({
    request: { method: "GET", url, mode, cache: "default", headers: new Headers() },
    respondWith: (p) => (answered = p),
    waitUntil: (p) => keep.push(p),
  });
  try {
    seen.response = await answered;
  } catch (e) {
    seen.error = e;
  }
  await Promise.all(keep);
  return seen;
};
const at = (path) => `https://play.test${path}`;
const page = { [at("/")]: "landing", [at("/play")]: "play page", [at("/privacy")]: "privacy page" };

// The published landing page's card links (deusex-web publish/build.py writes them: play.html?exe=<program>).
const programs = ["abe", "duk", "dxd", "halo", "hbmd", "sc", "ssk", "th2", "thf"];
for (const l of [...programs.map((x) => `play.html?exe=${x}_prog`), "play.html", "play.html?exe=duk_prog&x=1#top"]) {
  const v = await navigate({ url: at(`/${l}`), store: page });
  assert.equal(v.error, undefined, `offline ${l}: ${v.error}`);
  assert.equal(await v.response.text(), "play page", l);
  assert.equal(v.response.status, 200, "answered, not redirected: the page's own URL keeps its query");
  assert.equal(v.response.headers.get("Cross-Origin-Opener-Policy"), "same-origin");
  assert.deepEqual(v.fetched, [at(`/${l}`)], "the network first, asked once");
}
for (const [path, body] of [["/index.html", "landing"], ["/?x=1", "landing"], ["/play?exe=duk_prog", "play page"], ["/privacy.html", "privacy page"]]) {
  const v = await navigate({ url: at(path), store: page });
  assert.equal(await v.response?.text(), body, path);
}
assert.equal(await (await navigate({ url: at("/sub/index.html"), store: { [at("/sub/")]: "sub" } })).response?.text(), "sub");
// Both stored: the newer copy by its Date (Pages refreshes only /play; a page precache kept under /play.html after an
// offline answer goes stale there; on a server without pretty URLs /play.html is the fresh one); no Dates or a tie: its own.
const [older, later] = ["Mon, 21 Dec 2026 10:00:00 GMT", "Mon, 21 Dec 2026 12:00:00 GMT"];
for (const [own, other, want] of [[undefined, undefined, "own"], [older, older, "own"], [older, later, "play page"], [later, older, "own"], [undefined, older, "play page"], [older, undefined, "own"]]) {
  const store = { ...page, [at("/play")]: other ? ["play page", other] : "play page", [at("/play.html")]: own ? ["own", own] : "own" };
  assert.equal(await (await navigate({ url: at("/play.html?exe=duk_prog"), store })).response.text(), want, `own ${own}, /play ${other}`);
}
// Not a navigation (a script's fetch of /play.html): its own key only, the network's failure passed on.
{
  const v = await navigate({ url: at("/play.html"), store: page, mode: "same-origin" });
  assert.equal(v.response, undefined);
  assert.match(String(v.error), /Load failed/);
  assert.deepEqual(v.matched, [at("/play.html")]);
}
// Nothing stored: the network's own failure, not another page.
for (const store of [{}, { [at("/")]: "landing" }]) {
  const v = await navigate({ url: at("/play.html?exe=duk_prog"), store });
  assert.equal(v.response, undefined);
  assert.match(String(v.error), /Load failed/);
}
// Online: the network's answer and its key as before, the store not looked at; a redirect is passed on, not stored.
{
  const fresh = () => Object.defineProperty(new Response("new page", { status: 200 }), "type", { value: "basic" });
  const v = await navigate({ url: at("/play?exe=duk_prog"), online: fresh, store: page });
  assert.equal(await v.response.text(), "new page");
  assert.deepEqual([v.put, v.matched], [[at("/play")], []]);
  const redirect = Object.defineProperties(new Response(null), { type: { value: "opaqueredirect" }, status: { value: 0 } });
  const w = await navigate({ url: at("/play.html?exe=duk_prog"), online: () => redirect, store: page });
  assert.equal(w.response, redirect);
  assert.deepEqual([w.put, w.matched], [[], []]);
}
console.log("sw_test: ok");
