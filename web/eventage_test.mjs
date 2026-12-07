// Offline checks of the input events' age (eventage.ts) and that the page sends it with each
// message (host.ts serializeMessage, the fifth word host/src/wasm.rs parse_message reads): a key
// the page takes late (its main thread busy) still carries when it happened.
// Run: third_party/node22/bin/node web/eventage_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "eventage-test-"));
const src = (name) => readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
writeFileSync(join(dir, "eventage.mjs"), (await transformWithOxc(src("eventage.ts"), "eventage.ts", { lang: "ts" })).code);
const { eventAge } = await import(join(dir, "eventage.mjs"));

// A keyup dispatched 1200 ms after it happened (the page's main thread was busy).
assert.equal(eventAge(5000, 6200), 1200);
assert.equal(eventAge(5000.4, 5100), 100); // whole ms
// Unknown, from the future (another clock), or absurd: 0, the host's "now".
assert.equal(eventAge(0, 0), 0);
assert.equal(eventAge(7000, 6000), 0);
assert.equal(eventAge(NaN, 6000), 0);
assert.equal(eventAge(undefined, 6000), 0);
assert.equal(eventAge(-1e9, 6000), 600_000);

// host.ts sends it as the fifth word of every message, and keeps its input log at four.
const host = src("host.ts");
assert.match(host, /const msg = \[\.\.\.this\.serializeEvent\(event\), eventAge\(event\.timeStamp, performance\.now\(\)\)\];/);
assert.match(host, /\.\.\.msg\.slice\(0, 4\)\]\);/);
// The host reads five words (host/src/wasm.rs).
const wasm = readFileSync(new URL("../host/src/wasm.rs", import.meta.url), "utf8");
assert.match(wasm, /fn parse_message\(buf: &\[i32; 5\], now: u32\)/);
assert.equal((wasm.match(/let mut buf = \[0i32; 5\];/g) ?? []).length, 2);
console.log("eventage_test: ok");
