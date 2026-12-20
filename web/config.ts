import { parseBackendMap } from "./d3d9backend.js";
// Build-time settings for a hosted build of the page (a static site: tools in deusex-web publish/,
// vite.host.config.js), from VITE_THESEUS_* variables. The dev server sets none of them, and then
// everything is as before: files from public/, modules from exe/, the test features on request.

/** A hosted build: only the programs it ships, no dev-server features (?telemetry, ?remote),
 * and a start screen (a tap, which also lets audio start on iOS) with download progress. */
export const HOSTED = import.meta.env.VITE_THESEUS_HOSTED === "1";
/** A hosted build served from any path (GitHub Pages: https://<user>.github.io/<repo>/): the
 * bases below are relative to the site's root, and the service worker (sw.js) makes the page
 * cross-origin isolated, since the server sends no COOP/COEP headers. */
export const RELATIVE = import.meta.env.VITE_THESEUS_RELATIVE === "1";
/** The site's root (RELATIVE): the parent of assets/, where vite puts every module of the build
 * (the pages' scripts and the workers'). A relative base resolved against the page's URL would do
 * on the page but not in a worker, whose own URL is under assets/. */
function siteRoot(): string {
  const here = import.meta.url; // (not inline: vite would take new URL(..., import.meta.url) for an asset)
  if (/\/assets\/[^/]+$/.test(new URL(here).pathname)) return new URL("../", here).href;
  return typeof document !== "undefined" ? document.baseURI : self.location.href;
}
function base(value: string | undefined): string | undefined {
  return value !== undefined && RELATIVE ? new URL(value, siteRoot()).href : value;
}
/** Where program file trees are (URL prefix, may be another origin, e.g. a storage bucket). */
export const DATA_BASE = base(import.meta.env.VITE_THESEUS_DATA) ?? "/";
/** Where their indexes are (index.json, and <tree>-first.json: what the first start downloads). */
export const INDEX_BASE = base(import.meta.env.VITE_THESEUS_INDEX) ?? "/";
/** Where the programs' JavaScript glue is: <EXE_BASE><prog>/<prog>.js. Unset: exe/ beside the
 * worker (the dev server). */
export const EXE_BASE = base(import.meta.env.VITE_THESEUS_EXE);
/** Where the programs' wasm modules are: <WASM_BASE><prog>_bg.wasm. Unset: beside the glue. */
export const WASM_BASE = base(import.meta.env.VITE_THESEUS_WASM);
/** The wasm modules' build (publish/build.py: a hash of the shipped modules), for telemetry. */
export const BUILD = import.meta.env.VITE_THESEUS_BUILD ?? "";
/** A hosted build's event beacon (publish/build.py --events-url; beacon.ts): the funnel's anonymous
 * counts (page_view, play, first_frame, ready, leave, gog_click) to the Worker's /v1/event. Empty
 * (the default, and every dev or local build without it): no beacon at all. */
export const EVENTS_URL = HOSTED && import.meta.env.VITE_THESEUS_EVENTS_URL ? (base(import.meta.env.VITE_THESEUS_EVENTS_URL) ?? "") : "";

/** A hosted build's telemetry endpoint (publish/build.py --telemetry-url; publish/cloudflare/):
 * crash and error reports from every visitor who hasn't opted out, frame statistics from a
 * fraction of sessions (TELEMETRY_FRAMES). Empty: no telemetry. The dev server's ?telemetry
 * posts to its own /__telemetry instead, as before (host.ts). */
export const TELEMETRY_URL = HOSTED && import.meta.env.VITE_THESEUS_TELEMETRY_URL ? (base(import.meta.env.VITE_THESEUS_TELEMETRY_URL) ?? "") : "";
/** The fraction of hosted sessions that also send frame statistics, marks and the program's log
 * (0 to 1; default 0.1). */
export const TELEMETRY_FRAMES = Number(import.meta.env.VITE_THESEUS_TELEMETRY_FRAMES ?? "0.1");

/** A hosted build's coverage variant (publish/build.py --coverage-exe-dir): the same programs
 * translated with tc's TC_COVERAGE=1 (a byte per translated block, set when it runs; a few percent
 * slower), served to COVERAGE_PERCENT of visitors with telemetry on, which post the blocks hit to
 * the telemetry server's /api/coverage (coverage.ts). The programs that have one; empty: none. */
export const COVERAGE_GAMES = HOSTED && TELEMETRY_URL ? (import.meta.env.VITE_THESEUS_COV_GAMES ?? "").split(",").filter(Boolean) : [];
export const COVERAGE_PERCENT = Number(import.meta.env.VITE_THESEUS_COV_PERCENT ?? "0");
/** The variant's modules' build id (the hash of its wasm), naming its merged coverage. */
export const COVERAGE_BUILD = import.meta.env.VITE_THESEUS_COV_BUILD ?? "";
const COV_EXE_BASE = base(import.meta.env.VITE_THESEUS_COV_EXE || undefined);
const COV_WASM_BASE = base(import.meta.env.VITE_THESEUS_COV_WASM || undefined);

/** Which build of the program this page (or worker) runs: "" the usual one, "cov" the coverage
 * variant. Set once by the page when it picks (host.ts), and by each worker from its start
 * message (worker.ts), so every URL of the program's glue and wasm agrees. */
let variant = "";
export function setVariant(v: string): void {
  variant = v === "cov" && COV_EXE_BASE && COV_WASM_BASE ? "cov" : "";
}
export function exeVariant(): string {
  return variant;
}
/** EXE_BASE and WASM_BASE for the variant running. */
export function exeBase(): string | undefined {
  return variant === "cov" ? COV_EXE_BASE : EXE_BASE;
}
export function wasmBase(): string | undefined {
  return variant === "cov" ? COV_WASM_BASE : WASM_BASE;
}
/** A LAN preview build: diagnostics posted to the preview server (diag.ts). */
export const DIAG = import.meta.env.VITE_THESEUS_DIAG === "1";
/** The programs a hosted build ships (comma-separated names, e.g. "rap_prog,utp_prog"). */
export const GAMES = (import.meta.env.VITE_THESEUS_GAMES ?? "").split(",").filter(Boolean);
/** The build's per-program Direct3D 9 backend preferences ("prog=gl,..."; publish/build.py's
 * GAMES[...]["d3d9_backend"]): d3d9backend.ts. */
export const D3D9_BACKENDS = parseBackendMap(import.meta.env.VITE_THESEUS_D3D9_BACKEND);
/** Whether the build has each game (always, outside a hosted build): constants, so a hosted build
 * leaves the others' entries out of its code. */
export const SHIP_RA = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_RA === "1";
export const SHIP_UT = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_UT === "1";
export const SHIP_DUKE = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_DUKE === "1";
export const SHIP_SC = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_SC === "1";
// The Crysis SP demo (cry_prog) in a hosted build: only a local/LAN preview build sets it (publish/build.py).
export const SHIP_CRYSIS = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_CRYSIS === "1";
