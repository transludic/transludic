// Offline checks of the program module's load (modload.ts, used by worker.ts): a download that
// breaks partway is fetched again (issue 1153), a bad module or a 404 fails at once, and the
// retries stop after MODULE_TRIES.
// Run: third_party/node22/bin/node web/modload_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "modload-test-"));
const src = readFileSync(new URL("./modload.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "modload.mjs"), (await transformWithOxc(src, "modload.ts", { lang: "ts" })).code);
const { loadModule, brokenDownload, MODULE_TRIES } = await import(join(dir, "modload.mjs"));

const broken = new TypeError("WebAssembly compilation aborted: Network error: Failed to read from a ReadableStream.");
const run = async (failures) => {
  let fetches = 0, inits = 0;
  const logs = [];
  const r = await loadModule(
    async () => ++fetches,
    async (n) => { inits++; if (failures[n - 1]) throw failures[n - 1]; return `ok ${n}`; },
    (t) => logs.push(t), MODULE_TRIES, () => 0,
  ).catch((e) => e);
  return { r, fetches, inits, logs };
};

// Chrome's mid-stream failure, then a good download.
let t = await run([broken]);
assert.equal(t.r, "ok 2", "fetched again after a broken stream");
assert.equal(t.fetches, 2);
assert.equal(t.logs.length, 1);

// A module that doesn't compile: no retry.
const bad = new WebAssembly.CompileError("bad magic");
t = await run([bad]);
assert.equal(t.r, bad);
assert.equal(t.fetches, 1, "a bad module isn't fetched again");

// A 404 (worker.ts: `HTTP 404`): no retry; a 503: retried.
t = await run([new Error("x_bg.wasm: HTTP 404")]);
assert.equal(t.fetches, 1);
t = await run([new Error("x_bg.wasm: HTTP 503")]);
assert.equal(t.r, "ok 2");

// Broken every time: MODULE_TRIES attempts, then the error.
t = await run(new Array(10).fill(broken));
assert.equal(t.r, broken);
assert.equal(t.fetches, MODULE_TRIES);

// The kinds.
assert.ok(brokenDownload(new TypeError("Failed to fetch")));
assert.ok(brokenDownload(new TypeError("Response body loading was aborted")));
assert.ok(!brokenDownload(new WebAssembly.LinkError("import missing")));
assert.ok(!brokenDownload(new RangeError("out of memory")));
console.log("modload_test: ok");
