// SPDX-License-Identifier: Apache-2.0
// Offline check that globalThis.shownFrame gives the frame as the display shows it, through the
// gamma ramp, whatever draws the canvas (host.ts; deusex-web issue 3329): GL's and WebGPU's canvas
// has the ramp in it already, the 2D presenter's surface and the 2D canvas don't, and none may get
// it twice. The method is host.ts's own text, run on stand-ins for the page.
// Run: third_party/node22/bin/node web/gamma_shownframe_test.mjs (needs web/node_modules, as gamma_test.mjs)
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "gamma-shown-test-"));
const read = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
const method = read("host.ts").match(/\n  shownFrame = .*?\n  };\n/s)?.[0];
assert.ok(method, "host.ts has shownFrame");
const host = `import { setGammaTable, shownPixels } from "./gamma.js";\nexport { setGammaTable };\nexport class Host {${method}}\n`;
for (const [name, text] of [["gamma", read("gamma.ts")], ["host", host]]) {
  writeFileSync(join(dir, `${name}.js`), (await transformWithOxc(text, `${name}.ts`, { lang: "ts" })).code);
}
writeFileSync(join(dir, "package.json"), '{"type":"module"}\n');
const { Host, setGammaTable } = await import(join(dir, "host.js"));

/** Red inverted, green halved, blue as it is. */
const table = new Uint8Array(768);
for (let i = 0; i < 256; i++) [table[i], table[256 + i], table[512 + i]] = [255 - i, i >> 1, i];
const DRAWN = [0, 0, 0, 255, 10, 20, 30, 255];
const TONED = [255, 0, 0, 255, 245, 10, 30, 255];

/** A 2 x 1 canvas of `px`; each read is a copy, as getImageData's is. */
const canvas = (px) => ({ width: 2, height: 1, getContext: () => ({ getImageData: () => ({ data: new Uint8ClampedArray(px) }) }) });
const page = (fields) => Object.assign(new Host(), fields);
/** What the page holds, without a ramp and with one: for GL the canvas as the ramp's pass left it. */
const pages = {
  "2D canvas": () => page({ shown: canvas(DRAWN) }),
  "2D presenter": () => page({ presenter: { readShown: () => ({ w: 2, h: 1, rgba: new Uint8Array(DRAWN) }) } }),
  "GL or WebGPU": (ramp) => page({ glCanvas: {}, glShown: canvas(ramp ? TONED : DRAWN) }),
};
for (const [name, make] of Object.entries(pages)) {
  for (const ramp of [undefined, table]) {
    setGammaTable(ramp);
    const p = make(ramp);
    for (let again = 0; again < 2; again++) {
      const f = p.shownFrame();
      assert.deepEqual([f.w, f.h, ...f.rgba], [2, 1, ...(ramp ? TONED : DRAWN)], `${name}, ${ramp ? "a" : "no"} ramp, read ${again + 1}`);
    }
  }
}
// Nothing shown yet: no frame, ramp or not.
assert.equal(page({}).shownFrame(), undefined);
assert.equal(page({ presenter: { readShown: () => undefined } }).shownFrame(), undefined);
console.log("gamma_shownframe_test: ok");
