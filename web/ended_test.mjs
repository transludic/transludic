// Offline checks of the ended screen (ended.ts): a quit shows its exit report under Details too, not
// only a failure (deusex-web issue 1858: the report says what ended the game: the exit code, its
// return addresses, the last window messages and the quit posted); no report, no Details.
// Run: third_party/node22/bin/node web/ended_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import assert from "node:assert/strict";

const dir = mkdtempSync(join(tmpdir(), "ended-test-"));
const src = readFileSync(new URL("./ended.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "ended.mjs"), (await transformWithOxc(src, "ended.ts", { lang: "ts" })).code);

// A minimal document: elements with children, text and listeners.
function element(tag) {
  return {
    tag, id: "", textContent: "", children: [],
    append(...c) { this.children.push(...c); },
    appendChild(c) { this.children.push(c); return c; },
    addEventListener() {},
  };
}
const all = (e) => [e, ...e.children.flatMap(all)];

// showEnded once per fresh copy of the module (it shows one screen per page).
let copies = 0;
async function ended(quit, detail) {
  const body = element("body");
  globalThis.document = { head: element("head"), body, getElementById: () => null, createElement: element };
  const { showEnded } = await import(`${join(dir, "ended.mjs")}?${copies++}`);
  showEnded(quit, detail);
  const screen = body.children.find((e) => e.id === "ended");
  assert.ok(screen, "no #ended screen");
  return all(screen);
}

const report = '{"kind":"exit","code":1,"msg":"ExitProcess(1)","last_msgs":["0x10001 0x1c 0x0 0x0"],"quit_posted":null}';
{
  const els = await ended(true, report);
  assert.equal(els.find((e) => e.tag === "h2")?.textContent, "The game has ended");
  assert.equal(els.find((e) => e.tag === "summary")?.textContent, "Details", "a quit's report isn't under Details");
  assert.equal(els.find((e) => e.tag === "pre")?.textContent, report);
}
{
  const els = await ended(false, report);
  assert.equal(els.find((e) => e.tag === "h2")?.textContent, "The game stopped unexpectedly");
  assert.equal(els.find((e) => e.tag === "pre")?.textContent, report);
}
{
  const els = await ended(true);
  assert.ok(!els.some((e) => e.tag === "details"), "Details without a report");
}
console.log("ended_test: ok");
