// Offline play. A service worker (public/sw.js) keeps the page, its scripts, the programs' wasm
// and file indexes in the Cache API, answers from there when the network is gone, and gives its
// responses the cross-origin isolation headers (COOP/COEP) SharedArrayBuffer needs, also on a
// server that sends none (the dev server). It replaces coi-serviceworker.
//
// The game's files are kept in OPFS (opfs.ts), not here: "Download for offline" (menu.ts) has
// the file worker fetch all of the index into it, and caches the page's own files here too
// (precache), in case the service worker didn't see them load (the first visit on a server that
// isolates the page itself, before the worker took control).

import { EXE_BASE, HOSTED, SHIP_RA, SHIP_UT, WASM_BASE } from "./config.js";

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
 * OPFS and never into the cache. Keep in step with sw.js. */
export function isGameFile(url: string): boolean {
  const u = new URL(url, location.href);
  const v = u.searchParams.get("v");
  return v !== null && /^([0-9a-f]{16}|\d+)$/.test(v) && !/\.(js|mjs|ts|wasm|json|css|html|webmanifest)$/.test(u.pathname);
}

/** Register the service worker. False: the page reloads so it's in control (and the page cross-
 * origin isolated); the caller stops. Without service workers (an insecure origin), true. */
export async function registerServiceWorker(): Promise<boolean> {
  if (!("serviceWorker" in navigator)) return true;
  const sw = navigator.serviceWorker;
  try {
    await sw.register(new URL("./sw.js", document.baseURI), { scope: "./" });
  } catch (e) {
    console.warn(`service worker: ${e}`);
    return true;
  }
  if (window.crossOriginIsolated || sw.controller) {
    sessionStorage.removeItem("theseus-sw-reload");
    return true;
  }
  // Once: a page that still isn't isolated after it must not reload forever.
  if (sessionStorage.getItem("theseus-sw-reload")) return true;
  sessionStorage.setItem("theseus-sw-reload", "1");
  await sw.ready;
  location.reload();
  return false;
}

/** Other URLs a program needs offline, by program (the hosted build's wasm and glue live
 * elsewhere: its config adds them here). */
export const offlineUrls: ((program: string) => string[])[] = [];

/** Put what the page and the program `name` load into the cache: the page, its scripts and
 * styles, the program's module and wasm, its index. What's there already is fetched again only if
 * the server has a newer one (an HTTP revalidation). Returns how many were cached. */
export async function precache(name: string, index: string | undefined): Promise<{ cached: number; failed: string[] }> {
  const urls = new Set<string>([location.href]);
  for (const e of performance.getEntriesByType("resource")) {
    const u = new URL(e.name);
    if (u.origin === location.origin && !isGameFile(e.name) && !u.pathname.startsWith("/__")) urls.add(e.name);
  }
  // The program's module and wasm: beside the worker on the dev server, where a hosted build's
  // config says otherwise (worker.ts).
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
