// Offline check of surfaces.ts (deusex-web issue 1916 and its review): create_surface answers
// before the WebGL presenter is made (WebGL's setup held the worker up to 150 ms in WebKit and
// Duke's sound ran dry); the surfaces asked for meanwhile, and every later one, keep the ids the
// program was given, also when the presenter's first setup failed and a later one succeeded (the
// presenter numbered from 1 and the program drew to a surface it didn't have: a black screen); a
// posted frame (wasm.rs post_indexed, fifth argument 1) is told from a waited one; and present.ts
// makes a surface with the id it is given.
// Run: third_party/node22/bin/node web/surfaces_test.mjs (needs web/node_modules or a vite on the
// module path: vite's oxc transform turns the TypeScript into JavaScript).
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { transformWithOxc } from "vite";

const dir = mkdtempSync(join(tmpdir(), "surfaces-test-"));
const ts = async (name) => {
  const src = readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8");
  writeFileSync(join(dir, `${name}.js`), (await transformWithOxc(src, `${name}.ts`, { lang: "ts" })).code);
};
await ts("surfaces");
await ts("present");
await ts("gamma"); // present.ts: the gamma ramp (gamma.ts)
writeFileSync(join(dir, "gpuloss.js"), "export function watchRestore() {} export function verifyWebGL() { return { ok: true }; }\n");
writeFileSync(join(dir, "screen.js"), 'export const SCALE = "sharp"; export function fit() { return [0, 0, 1, 1]; } export function setGameSize() {}\n');
writeFileSync(join(dir, "scalers.js"), "export const vertex = ''; export const sharp = '';\n");
writeFileSync(join(dir, "frames.js"), "export function frameShown() {} export function framesShown() { return 0; }\n");
const { Surfaces, isPostedFrame } = await import(join(dir, "surfaces.js"));
const { Presenter } = await import(join(dir, "present.js"));
const tick = () => new Promise((r) => setTimeout(r, 0));

// A presenter that records its surfaces by id.
class Fake {
  constructor() { this.ids = new Map(); this.next = 1; }
  createSurface(w, h, id = this.next) { this.next = Math.max(this.next, id + 1); this.ids.set(id, [w, h]); return id; }
  freeSurface(id) { this.ids.delete(id); }
}

// 1. The answer comes before the presenter is made; the surfaces asked for meanwhile are made
// with their ids once it is.
{
  let made = 0;
  const p = new Fake();
  const s = new Surfaces(() => (made++, p), (w, h) => ({ w, h }));
  assert.equal(s.create(320, 200, true), 1);
  assert.equal(made, 0, "the presenter is made after create_surface's answer");
  assert.equal(s.create(640, 480, true), 2);
  s.free(2);
  await tick();
  assert.equal(made, 1);
  assert.equal(s.presenter, p);
  assert.deepEqual([...p.ids.keys()], [1], "made with their ids (a surface freed meanwhile isn't)");
  assert.equal(s.create(64, 64, true), 3);
  assert.deepEqual([...p.ids.keys()], [1, 3]);
  assert.equal(made, 1, "made once");
}

// 2. The first setup fails (no WebGL yet: a lost GPU restoring on an iPad): a 2D canvas takes id
// 1. A later create_surface (a mode switch) tries again and succeeds: the presenter makes it with
// the program's id 2, not its own first id (1).
{
  let tries = 0;
  const p = new Fake();
  const s = new Surfaces(() => (tries++ === 0 ? undefined : p), (w, h) => ({ w, h }));
  assert.equal(s.create(320, 200, true), 1);
  await tick();
  assert.equal(s.presenter, undefined);
  assert.deepEqual([...s.canvases.keys()], [1]);
  const id = s.create(640, 480, true);
  await tick();
  assert.equal(s.presenter, p);
  assert.ok(p.ids.has(id), `the presenter has the program's surface ${id}`);
  assert.deepEqual(p.ids.get(id), [640, 480]);
  s.free(1);
  assert.equal(s.canvases.size, 0);
}

// 3. No presenter wanted (?2d, a GL game): canvases, numbered on.
{
  const s = new Surfaces(() => assert.fail("no presenter"), (w, h) => ({ w, h }));
  assert.equal(s.create(1, 1, false), 1);
  assert.equal(s.create(1, 1, false), 2);
  await tick();
  assert.deepEqual([...s.canvases.keys()], [1, 2]);
}

// 4. A posted frame isn't waited for; a set_indexed without the fifth argument is.
assert.equal(isPostedFrame({ func: "set_indexed", args: [1, 0, 64000, 0, 1] }), true);
assert.equal(isPostedFrame({ func: "set_indexed", args: [1, 0, 64000, 0] }), false);
assert.equal(isPostedFrame({ func: "show", args: [1, 0, 0, 0, 1] }), false);

// 5. present.ts makes a surface with the id it is given and numbers on past it.
{
  const gl = new Proxy({}, {
    get: (_, k) => (k === "getExtension" ? () => null : typeof k === "string" && /^[A-Z_0-9]+$/.test(k) ? 1 : () => ({})),
  });
  const canvas = { width: 0, height: 0, style: {}, addEventListener() {}, getContext: () => gl };
  globalThis.requestAnimationFrame = () => 0;
  const p = Presenter.create(canvas, () => {}, () => ({ ok: true, why: "" }));
  assert.ok(p);
  assert.equal(p.createSurface(320, 200, 5), 5);
  assert.ok(p.surfaces.has(5));
  assert.equal(p.createSurface(8, 8), 6);
}

// 6. host.ts goes through them.
const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
assert.match(host, /this\.surf\.create\(width, height,/);
assert.match(host, /const posted = isPostedFrame\(e\.data\)/);
assert.doesNotMatch(host, /nextSurface/, "one count of surface ids (surfaces.ts)");
console.log("surfaces_test: ok");
