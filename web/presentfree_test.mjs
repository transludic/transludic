// Offline check of present.ts freeSurface (deusex-web issue 1792): a released DirectDraw surface's
// textures and framebuffer are deleted on the page (they were kept for the session: a game making
// and releasing offscreen surfaces grew GPU memory until iPad Safari killed the tab). The surface
// shown keeps its texture until another is shown.
// Run: third_party/node22/bin/node web/presentfree_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const dir = mkdtempSync(join(tmpdir(), "presentfree-test-"));
const src = readFileSync(new URL("./present.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "present.js"), (await transformWithOxc(src, "present.ts", { lang: "ts" })).code);
writeFileSync(join(dir, "gamma.js"), (await transformWithOxc(readFileSync(new URL("./gamma.ts", import.meta.url), "utf8"), "gamma.ts", { lang: "ts" })).code);
writeFileSync(join(dir, "gpuloss.js"), "export function watchRestore() {} export function verifyWebGL() { return { ok: true }; }\n");
writeFileSync(join(dir, "screen.js"), 'export const SCALE = "sharp"; export function fit() { return [0, 0, 1, 1]; } export function setGameSize() {}\n');
writeFileSync(join(dir, "scalers.js"), "export const vertex = ''; export const sharp = '';\n");
writeFileSync(join(dir, "frames.js"), "export function frameShown() {} export function framesShown() { return 0; }\n");
const { Presenter } = await import(join(dir, "present.js"));

// A WebGL2 context that counts live textures and framebuffers.
const live = { tex: new Set(), fb: new Set() };
let n = 0, uploads = 0;
const gl = new Proxy({}, {
  get: (_, k) => {
    if (k === "getExtension") return () => null;
    if (k === "texSubImage2D") return () => uploads++;
    if (k === "createTexture") return () => { const t = { t: ++n }; live.tex.add(t); return t; };
    if (k === "deleteTexture") return (t) => live.tex.delete(t);
    if (k === "createFramebuffer") return () => { const f = { f: ++n }; live.fb.add(f); return f; };
    if (k === "deleteFramebuffer") return (f) => live.fb.delete(f);
    return typeof k === "string" && /^[A-Z_0-9]+$/.test(k) ? 1 : () => ({});
  },
});
const canvas = { width: 0, height: 0, style: {}, addEventListener() {}, getContext: () => gl };
globalThis.requestAnimationFrame = () => 0;
const p = Presenter.create(canvas, () => {}, () => ({ ok: true, why: "" }));
assert.ok(p);
const base = [live.tex.size, live.fb.size];
const a = p.createSurface(320, 200);
const b = p.createSurface(64, 64);
assert.deepEqual([live.tex.size, live.fb.size], [base[0] + 2, base[1] + 2]);
p.freeSurface(b);
assert.deepEqual([live.tex.size, live.fb.size], [base[0] + 1, base[1] + 1], "a released surface's texture and framebuffer are deleted");
// The surface shown is kept until another is shown (a resize draws it again), with its last
// pixels still to upload (set, shown and released before the display's next refresh).
p.setRgba(a, new Uint8Array(320 * 200 * 4));
p.show(a);
p.freeSurface(a);
assert.equal(p.stale.size, 1, "the shown surface's last pixels dropped");
assert.deepEqual([live.tex.size, live.fb.size], [base[0] + 1, base[1] + 1], "the shown surface kept");
const c = p.createSurface(32, 32);
p.show(c);
assert.deepEqual([live.tex.size, live.fb.size], [base[0] + 1, base[1] + 1], "freed once another is shown");
p.freeSurface(12345); // unknown: nothing
// Pixels or a show for a surface already released (another thread's worker freed it first): ignored.
p.setRgba(b, new Uint8Array(64 * 64 * 4));
p.setIndexed(b, new Uint8Array(64 * 64), new Uint8Array(1024));
p.show(b);
assert.equal(p.shown, p.surfaces.get(c), "an unknown id's show replaced the shown surface");
// host.ts's 2D path ignores them too (no surfaces.get(...)! left).
assert.doesNotMatch(readFileSync(new URL("./host.ts", import.meta.url), "utf8"), /surfaces\.get\([^)]*\)!/);
assert.doesNotMatch(src, /surfaces\.get\([^)]*\)!/);

// A lost context's restore remakes the retired surface (released, still shown) too, with its last
// pixels: the screen isn't black after it.
const d = p.createSurface(16, 16);
p.setRgba(d, new Uint8Array(16 * 16 * 4));
p.show(d);
p.freeSurface(d);
p.flush();
const before = p.retired[1].rgba.tex;
uploads = 0;
p.restore();
assert.ok(p.retired, "the retired surface dropped");
assert.notEqual(p.retired[1].rgba.tex, before, "the retired surface's texture not made again");
assert.equal(uploads, 1, "the retired surface's pixels not uploaded again after restore");
assert.ok(live.tex.has(p.retired[1].rgba.tex), "the retired surface has no texture after restore");
console.log("presentfree_test: ok");
