// Build-time settings for a hosted build of the page (a static site: tools in deusex-web publish/,
// vite.host.config.js), from VITE_THESEUS_* variables. The dev server sets none of them, and then
// everything is as before: files from public/, modules from exe/, the test features on request.

/** A hosted build: only the programs it ships, no dev-server features (?telemetry, ?remote),
 * and a start screen (a tap, which also lets audio start on iOS) with download progress. */
export const HOSTED = import.meta.env.VITE_THESEUS_HOSTED === "1";
/** Where program file trees are (URL prefix, may be another origin, e.g. a storage bucket). */
export const DATA_BASE = import.meta.env.VITE_THESEUS_DATA ?? "/";
/** Where their indexes are (index.json, and <tree>-first.json: what the first start downloads). */
export const INDEX_BASE = import.meta.env.VITE_THESEUS_INDEX ?? "/";
/** Where the programs' JavaScript glue is: <EXE_BASE><prog>/<prog>.js. Unset: exe/ beside the
 * worker (the dev server). */
export const EXE_BASE = import.meta.env.VITE_THESEUS_EXE;
/** Where the programs' wasm modules are: <WASM_BASE><prog>_bg.wasm. Unset: beside the glue. */
export const WASM_BASE = import.meta.env.VITE_THESEUS_WASM;
/** A LAN preview build: diagnostics posted to the preview server (diag.ts). */
export const DIAG = import.meta.env.VITE_THESEUS_DIAG === "1";
/** The programs a hosted build ships (comma-separated names, e.g. "rap_prog,utp_prog"). */
export const GAMES = (import.meta.env.VITE_THESEUS_GAMES ?? "").split(",").filter(Boolean);
/** Whether the build has each game (always, outside a hosted build): constants, so a hosted build
 * leaves the others' entries out of its code. */
export const SHIP_RA = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_RA === "1";
export const SHIP_UT = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_UT === "1";
export const SHIP_DUKE = !HOSTED || import.meta.env.VITE_THESEUS_SHIP_DUKE === "1";
