// Offline checks of gdicanvas.ts (issue 1143): 2D frames are drawn on the window's canvas until
// the page swaps it for the GL canvas, and dropped after; a window whose 3D never presented
// (no GL canvas) keeps its 2D frames.
// Run: third_party/node22/bin/node web/gdicanvas_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "gdicanvas-test-"));
const { code } = await transformWithOxc(readFileSync(new URL("./gdicanvas.ts", import.meta.url), "utf8"), "gdicanvas.ts", { lang: "ts" });
writeFileSync(join(dir, "gdicanvas.js"), code);
const { draws2d, DROPPED_2D } = await import(join(dir, "gdicanvas.js"));

const canvas2d = { kind: "2d" };
const gl = { kind: "gl" };
// No GL canvas yet (a device made and released without presenting): 2D frames show.
assert.equal(draws2d(canvas2d, undefined), true);
assert.equal(draws2d(undefined, undefined), true);
// The window's canvas is the GL one: dropped.
assert.equal(draws2d(gl, gl), false);
// Another canvas than the GL one (not this page's layout, but not the GL context's): drawn.
assert.equal(draws2d(canvas2d, gl), true);
assert.match(DROPPED_2D, /^faked: user32: /);

// host.ts's render uses it before drawing a 2D frame.
const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
const render = host.slice(host.indexOf("  render(_window_id"), host.indexOf("  /** Called at the program's first frame"));
assert.match(render, /if \(!draws2d\(this\.window_, this\.glCanvas\)\)/);
console.log("gdicanvas: ok");
