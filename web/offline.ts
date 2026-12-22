// Offline play. A service worker (public/sw.js) keeps the page, its scripts, the programs' wasm
// and file indexes in the Cache API, answers from there when the network is gone, and gives its
// responses the cross-origin isolation headers (COOP/COEP) SharedArrayBuffer needs, also on a
// server that sends none (the dev server). It replaces coi-serviceworker.
//
// The game's files are kept in OPFS (opfs.ts), not here: "Download for offline" (menu.ts) has
// the file worker fetch all of the index into it, and caches the page's own files here too
// (precache), in case the service worker didn't see them load (the first visit on a server that
// isolates the page itself, before the worker took control).

import { exeBase, HOSTED, SHIP_RA, SHIP_UT, wasmBase } from "./config.js";

/** The Cache API cache sw.js keeps, shared with precache (keep the name in step). */
export const CACHE = "theseus-offline-v1";

/** The key sw.js stores a URL under: absolute, and for the page (a navigation to it) without its
 * query, since the page is the same page for every ?exe=...; any other URL keeps its query (a
 * module's ?v= or ?import from the dev server names a different file). */
export function cacheKey(url: string, page = false): string {
  const u = new URL(url, location.href);
  if (page) u.search = "";
  u.hash = "";
  return u.href;
}

/** Whether a URL is a game file (opfs.ts asks for them with ?v=<hash or size>), which goes to
 * OPFS and never into the cache. A program's split code modules (host.ts) are among its files:
 * .wasm with a hash. Keep in step with sw.js. */
export function isGameFile(url: string): boolean {
  const u = new URL(url, location.href);
  const v = u.searchParams.get("v");
  if (v !== null && /^[0-9a-f]{16}$/.test(v) && u.pathname.endsWith(".wasm")) return true;
  return v !== null && /^([0-9a-f]{16}|\d+)$/.test(v) && !/\.(js|mjs|ts|wasm|json|css|html|webmanifest)$/.test(u.pathname);
}

/** Why the service worker couldn't isolate the page (isolationProblem), if it couldn't. */
let swProblem: string | undefined;

function session(op: (s: Storage) => string | null | void): string | null | void {
  try {
    return op(sessionStorage);
  } catch {
    return null; // storage blocked
  }
}

/** Register the service worker. False: the page reloads so it's in control (and the page cross-
 * origin isolated); the caller stops. Otherwise true: the page is isolated, or it can't be
 * (isolationProblem says why; without service workers, an insecure origin, there's no worker). */
export async function registerServiceWorker(): Promise<boolean> {
  if (!("serviceWorker" in navigator)) {
    swProblem = "no service workers on this page; they need https";
    return true;
  }
  const sw = navigator.serviceWorker;
  try {
    await sw.register(new URL("./sw.js", document.baseURI), { scope: "./" });
  } catch (e) {
    console.warn(`service worker: ${e}`);
    swProblem = `registering it failed: ${e}`;
    return true;
  }
  // Decided by isolation, not by a controller: a worker can claim the page after it loaded, which
  // gives it a controller without making this load isolated.
  if (window.crossOriginIsolated) {
    session((s) => s.removeItem("theseus-sw-reload"));
    return true;
  }
  // Once: a page that still isn't isolated after it must not reload forever.
  if (session((s) => s.getItem("theseus-sw-reload"))) {
    session((s) => s.removeItem("theseus-sw-reload"));
    swProblem = sw.controller ? "the service worker runs, but the browser didn't isolate the page" : "the service worker didn't take control of the page";
    return true;
  }
  session((s) => s.setItem("theseus-sw-reload", "1"));
  if (session((s) => s.getItem("theseus-sw-reload")) !== "1") {
    // No storage to remember the attempt in: reloading could loop.
    swProblem = "the service worker didn't take control of the page, and the browser blocks this site's storage";
    return true;
  }
  // (ready can wait forever on a worker that fails to install: reload after a while anyway.)
  await Promise.race([sw.ready, new Promise((r) => setTimeout(r, 10000))]);
  location.reload();
  return false;
}

/** What to tell the player when the page isn't cross-origin isolated (SharedArrayBuffer needs it),
 * undefined when it is. */
export function isolationProblem(): string | undefined {
  if (window.crossOriginIsolated && typeof SharedArrayBuffer === "function") return undefined;
  if (window.crossOriginIsolated) return "This browser can't run these games: it has no SharedArrayBuffer (shared WebAssembly memory). Try a recent Chrome, Edge, Firefox or Safari.";
  return "This page couldn't start: it needs a service worker, and your browser blocked the service worker. " +
    "That happens in private windows and when a site may not store data: allow this site to store data (or leave " +
    "private browsing), then reload." + (swProblem ? ` (Details: ${swProblem}.)` : "");
}

/** Other URLs a program needs offline, by program (the hosted build's wasm and glue live
 * elsewhere: its config adds them here). */
export const offlineUrls: ((program: string) => string[])[] = [];

/** Put what the page and the program `name` load into the cache: the page, its scripts and
 * styles, the program's module and wasm, its index. What's there already is fetched again only if
 * the server has a newer one (an HTTP revalidation). Returns how many were cached. The page goes under
 * its own URL's key, which after an offline answer to /play.html is /play.html although Pages only ever
 * refreshes /play: sw.js answers such a navigation with the newer of the two (issue 2728). */
export async function precache(name: string, index: string | undefined): Promise<{ cached: number; failed: string[] }> {
  const urls = new Set<string>([location.href]);
  for (const e of performance.getEntriesByType("resource")) {
    const u = new URL(e.name);
    if (u.origin === location.origin && !isGameFile(e.name) && !u.pathname.startsWith("/__")) urls.add(e.name);
  }
  // The program's module and wasm: beside the worker on the dev server, where a hosted build's
  // config says otherwise (worker.ts).
  // (The variant this page runs, config.ts setVariant: a coverage build's own glue and wasm.)
  const [EXE_BASE, WASM_BASE] = [exeBase(), wasmBase()];
  urls.add(new URL(EXE_BASE ? `${EXE_BASE}${name}/${name}.js` : `./exe/${name}/${name}.js`, document.baseURI).href);
  urls.add(new URL(WASM_BASE ? `${WASM_BASE}${name}_bg.wasm` : `./exe/${name}/${name}_bg.wasm`, document.baseURI).href);
  if (index) urls.add(new URL(index, location.href).href);
  for (const link of document.querySelectorAll<HTMLLinkElement>('link[rel="manifest"], link[rel="apple-touch-icon"]')) urls.add(link.href);
  for (const more of offlineUrls) for (const u of more(name)) urls.add(new URL(u, location.href).href);
  const cache = await caches.open(CACHE);
  const failed: string[] = [];
  let cached = 0;
  await Promise.all([...urls].map(async (url) => {
    try {
      const response = await fetch(url, { cache: "no-cache" });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      await cache.put(cacheKey(url, url === location.href), response);
      cached++;
    } catch (e) {
      failed.push(`${url} (${e})`);
    }
  }));
  return { cached, failed };
}

/** Programs with a web app manifest (public/<name>.webmanifest): installed on the home screen,
 * each opens straight into its game. */
const APPS: Record<string, string> = {
  ...(HOSTED ? {} : { dxp_prog: "Deus Ex" }),
  ...(SHIP_RA ? { rap_prog: "Red Alert" } : {}),
  ...(SHIP_UT ? { utp_prog: "Unreal Tournament" } : {}),
};

/** Link the program's manifest and home screen icon (before the user adds the page to the home
 * screen, which reads them). */
export function linkManifest(name: string) {
  const title = APPS[name];
  if (!title) return;
  const add = (tag: string, attrs: Record<string, string>) => {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
    document.head.appendChild(el);
  };
  add("link", { rel: "manifest", href: `./${name}.webmanifest` });
  add("link", { rel: "apple-touch-icon", href: `./icons/${name}-180.png` });
  add("meta", { name: "apple-mobile-web-app-title", content: title });
  add("meta", { name: "theme-color", content: "#000000" });
  document.title = title;
}
