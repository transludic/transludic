// The page's service worker (registered by offline.ts): offline play and cross-origin isolation.
//
// - Every response it passes on gets COOP/COEP (and CORP), so the page is cross-origin isolated
//   (SharedArrayBuffer) even on a server that doesn't send them, and offline.
// - The page, scripts, styles, the programs' wasm and file indexes are kept in the Cache API as
//   they load, by URL (the page's without the query, offline.ts cacheKey): the network first (so a
//   new build is used as soon as it's there), the cache when the network fails.
// - Game files (?v=<hash or size>, opfs.ts; any other origin's file that isn't a module, wasm or
//   index) and Range requests are passed through untouched: the file worker keeps those in OPFS
//   ("Download for offline").
// Written for this project; coi-serviceworker (MIT, public/coi-serviceworker.min.js) showed the
// header technique.

const CACHE = "theseus-offline-v1"; // offline.ts CACHE

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

/** offline.ts isGameFile. */
function isGameFile(url) {
  const v = url.searchParams.get("v");
  if (v !== null && /^[0-9a-f]{16}$/.test(v) && url.pathname.endsWith(".wasm")) return true;
  return v !== null && /^([0-9a-f]{16}|\d+)$/.test(v) && !/\.(js|mjs|ts|wasm|json|css|html|webmanifest)$/.test(url.pathname);
}

/** offline.ts cacheKey: a page navigation's URL without the query (the page is the same page for
 * every ?exe=...), anything else's whole. */
function cacheKey(url, navigation) {
  const u = new URL(url);
  if (navigation) u.search = "";
  u.hash = "";
  return u.href;
}

/** The other key the page of a navigation to `key` may be stored under: without its .html (/play.html:
 * /play, /index.html: /). Cloudflare Pages redirects the one to the other, so the worker only ever stores the
 * latter; offline, a browser that didn't keep the redirect asks for the former again (issue 2728).
 * undefined: none. */
function prettyKey(key) {
  const u = new URL(key);
  if (!u.pathname.endsWith(".html")) return undefined;
  u.pathname = u.pathname.replace(/(\/index)?\.html$/, (_, index) => (index ? "/" : ""));
  return u.href;
}

/** The later of two stored answers by their Date header (one without a Date counts as the oldest; a tie
 * or no Date on either: `a`). */
function newer(a, b) {
  if (!a || !b) return a ?? b;
  const at = (r) => Date.parse(r.headers.get("Date") ?? "") || 0;
  return at(b) > at(a) ? b : a;
}

/** `response` with the isolation headers (an opaque response can't be changed: as it is). The
 * page's own files (the navigation, the workers' scripts) are marked same-origin; another origin's
 * (a CORS answer from the data server) cross-origin, as before. */
function isolated(response) {
  if (response.status === 0) return response;
  const headers = new Headers(response.headers);
  headers.set("Cross-Origin-Embedder-Policy", "require-corp");
  headers.set("Cross-Origin-Opener-Policy", "same-origin");
  headers.set("Cross-Origin-Resource-Policy", response.type === "cors" ? "cross-origin" : "same-origin");
  // (A 304, 204 or 205 has no body, and a Response given one throws: WebKit revalidates a worker
  // script it loaded before, the program's second worker from the same URL, and gets a 304.)
  const body = [204, 205, 304].includes(response.status) ? null : response.body;
  return new Response(body, { status: response.status, statusText: response.statusText, headers });
}

/** `keep(promise)`: the fetch event's waitUntil, so the worker lives until the copy is stored (a
 * browser may end a worker once its answer is given: WebKit, a large wasm half written, and an
 * offline return visit has nothing to load). Called while respondWith still waits, as it must be. */
async function answer(request, keep) {
  const key = cacheKey(request.url, request.mode === "navigate");
  let response, store;
  try {
    response = await fetch(request);
    // Kept: whole, readable answers (same origin, or CORS from the data server), not the dev
    // server's internals (its endpoints under /__, which Vite's websocket client keeps trying).
    const url = new URL(request.url);
    if (response.status === 200 && (response.type === "basic" || response.type === "cors") && !url.pathname.startsWith("/__")) {
      store = response.clone();
    }
  } catch (e) {
    let cached = await caches.match(key, { cacheName: CACHE });
    // A page navigation: also its pretty key, and of the two the newer copy. (A page offline.ts precache
    // kept under /play.html, its URL after an offline answer, is never refreshed on Pages, where only /play
    // is; on a server without pretty URLs the .html key is the fresh one.) Answered under the URL asked
    // for, so the page still reads its ?exe= there.
    const pretty = request.mode === "navigate" ? prettyKey(key) : undefined;
    if (pretty) cached = newer(cached, await caches.match(pretty, { cacheName: CACHE }));
    if (cached) return isolated(cached);
    throw e;
  }
  // Outside the fetch's try: a waitUntil that throws (the event no longer extendable) only loses
  // the copy, never turns the fresh answer into a stale one or a first visit into a failure.
  if (store) {
    try {
      keep(caches.open(CACHE).then((cache) => cache.put(key, store)).catch(() => {}));
    } catch {}
  }
  return isolated(response);
}

self.addEventListener("fetch", (e) => {
  const r = e.request;
  if (r.method !== "GET") return;
  // (A Chrome DevTools quirk: such requests fail when a service worker answers them.)
  if (r.cache === "only-if-cached" && r.mode !== "same-origin") return;
  const url = new URL(r.url);
  if (url.protocol !== "http:" && url.protocol !== "https:") return;
  if (r.headers.has("range") || isGameFile(url)) return;
  // Another origin's files other than modules, wasm and indexes: game data (a data server or an
  // archive whose URLs may carry no ?v=), never kept here.
  if (url.origin !== self.location.origin && !/\.(wasm|js|mjs|json)$/.test(url.pathname)) return;
  e.respondWith(answer(r, (p) => e.waitUntil(p)));
});
