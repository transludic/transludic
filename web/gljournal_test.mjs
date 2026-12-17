// Offline checks of the WebGL journal (gljournal.ts), what a lost context is made again from: a
// texture region updated again and again keeps only its latest update (issue 971: every partial
// update was kept until the journal overflowed and recovery was given up); updates elsewhere in
// the level, and in other levels, stay.
// Run: third_party/node22/bin/node web/gljournal_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

globalThis.location = { search: "" };
const dir = mkdtempSync(join(tmpdir(), "gljournal-test-"));
const src = readFileSync(new URL("./gljournal.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "gljournal.mjs"), (await transformWithOxc(src, "gljournal.ts", { lang: "ts" })).code);
const { GlJournal } = await import(join(dir, "gljournal.mjs"));

const TEXTURE_2D = 0x0de1;
/** Run webgl.ts commands (opcode first) through the journal. */
function note(j, ...cmds) {
  for (const c of cmds) {
    const u = Uint32Array.from(c);
    j.note(u, 0, u.length);
  }
}
/** TexSubImage2D of (x, y, w, h) at `level`, with 1 KB of texels. */
const sub = (level, x, y, w, h, fill = 0) => [29, TEXTURE_2D, level, x, y, w, h, 0x1908, 0x1401, 1024, ...new Array(256).fill(fill)];
/** The TexSubImage2D commands a replay holds, as [level, x, y, w, h, first texel word]. */
function subs(j) {
  const r = j.replay(), out = [];
  for (let i = 0; i < r.length; i++) {
    // (Each kept part: the bind before it, then its command.)
    if (r[i] === 25 && r[i + 1] === TEXTURE_2D && r[i + 3] === 29) out.push([r[i + 5], r[i + 6], r[i + 7], r[i + 8], r[i + 9], r[i + 13]]);
  }
  return out;
}

let failed = 0;
function test(name, fn) {
  try {
    fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}
const eq = (a, b, what) => {
  if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(`${what}: ${JSON.stringify(a)}, want ${JSON.stringify(b)}`);
};

function texture() {
  let overflowed = false;
  const j = new GlJournal(() => (overflowed = true));
  note(j, [23, 7], [25, TEXTURE_2D, 7], [28, TEXTURE_2D, 0, 0x1908, 256, 256, 0, 0x1908, 0x1401, 0]);
  return { j, overflowed: () => overflowed };
}

test("a region updated every frame keeps only its latest update", () => {
  const { j } = texture();
  for (let frame = 0; frame < 1000; frame++) note(j, sub(0, 64, 64, 64, 64, frame));
  const kept = subs(j);
  if (kept.length !== 1) throw new Error(`${kept.length} parts kept`);
  eq(kept, [[0, 64, 64, 64, 64, 999]], "the part kept");
  if (j.stats().MB > 0.1) throw new Error(`${j.stats().MB} MB kept`);
});

test("updates elsewhere, partly over, or in another level stay; one covering them replaces them", () => {
  const { j } = texture();
  note(j, sub(0, 0, 0, 16, 16, 1), sub(0, 100, 100, 16, 16, 2), sub(1, 0, 0, 8, 8, 3), sub(0, 8, 8, 16, 16, 4));
  eq(subs(j).map((s) => s[5]), [1, 2, 3, 4], "all kept (none inside a later one)");
  note(j, sub(0, 0, 0, 32, 32, 5));
  eq(subs(j).map((s) => s[5]), [2, 3, 5], "the two inside (0, 0, 32, 32) replaced");
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
