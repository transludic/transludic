// Offline checks of the 2D presenter (present.ts) when the browser's 3D is blocked for the site
// (Chrome, after its GPU process crashed twice): WebGL 2 that doesn't draw (gpuloss.ts
// verifyWebGL) gives no presenter, so the page draws on the 2D canvas, the window's canvas left
// without a WebGL context; one that draws gets the presenter, which also watches its context come
// back after a loss (watchRestore: else a reload, and the 2D canvas then).
// Run: third_party/node22/bin/node web/presentloss_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

globalThis.location = { search: "", href: "http://x/" };
const dir = mkdtempSync(join(tmpdir(), "presentloss-test-"));
for (const name of ["present", "gamma", "gpuloss", "runningtime"]) { // runningtime: gpuloss.ts imports it
  const { code } = await transformWithOxc(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"), `${name}.ts`, { lang: "ts" });
  writeFileSync(join(dir, `${name}.js`), code);
}
writeFileSync(join(dir, "screen.js"), 'export const SCALE = "sharp"; export function fit() { return [0, 0, 1, 1]; } export function setGameSize() {}\n');
writeFileSync(join(dir, "scalers.js"), "export const vertex = ''; export const sharp = '';\n");
const { Presenter } = await import(join(dir, "present.js"));

function canvas() {
  const listeners = {};
  const c = {
    listeners, asked: 0, width: 0, height: 0, style: {},
    addEventListener: (k, f) => (listeners[k] ??= []).push(f),
    getContext: () => {
      c.asked++;
      return new Proxy({}, { get: (_, k) => (k === "getExtension" ? () => null : typeof k === "string" && /^[A-Z_0-9]+$/.test(k) ? 1 : () => ({})) });
    },
  };
  return c;
}

// Blocked: no presenter, and the window's canvas never asked for WebGL (the 2D fallback needs it).
{
  const c = canvas();
  const p = Presenter.create(c, () => {}, () => ({ ok: false, why: "no WebGL 2 context: Web page caused context loss and was blocked" }));
  assert.equal(p, undefined);
  assert.equal(c.asked, 0, "the window's canvas stays free for the 2D canvas");
}

// Drawing: a presenter, whose lost context is watched for its return (its own handler and
// watchRestore's).
{
  const c = canvas();
  const p = Presenter.create(c, () => {}, () => ({ ok: true, why: "" }));
  assert.ok(p);
  assert.equal(c.listeners.webglcontextlost?.length, 2);
  assert.equal(c.listeners.webglcontextrestored?.length, 2);
}
console.log("presentloss_test: ok");
process.exit(0);
