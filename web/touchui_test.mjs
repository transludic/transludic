// Offline checks of the on-screen controls' press timing (touchui.ts act): a release that has
// to wait (MIN_PRESS_MS, frames) doesn't let go of a press that came after it.
// Run: third_party/node22/bin/node web/touchui_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

globalThis.location = { search: "" };
globalThis.window = Object.assign(globalThis, {
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  innerWidth: 1024, innerHeight: 768, addEventListener() {},
});
globalThis.screen = { width: 1024, height: 768 };
globalThis.localStorage = { getItem: () => null, setItem() {} };

const dir = mkdtempSync(join(tmpdir(), "touchui-test-"));
const ts = async (name) => (await transformWithOxc(readFileSync(new URL(`./${name}.ts`, import.meta.url), "utf8"), `${name}.ts`, { lang: "ts" })).code;
writeFileSync(join(dir, "touchui.mjs"), (await ts("touchui")).replace('"./frames.js"', '"./frames.mjs"').replace('"./config.js"', '"./config.mjs"'));
writeFileSync(join(dir, "frames.mjs"), await ts("frames"));
writeFileSync(join(dir, "config.mjs"), "export const HOSTED = false, SHIP_DUKE = false, SHIP_SC = false, SHIP_UT = false;\n");
const { TouchControls } = await import(join(dir, "touchui.mjs"));

const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));
/** The controls' press timing alone: act() on an object with only the state it uses. */
function controls() {
  const events = [];
  const c = Object.create(TouchControls.prototype);
  Object.assign(c, {
    layout: { press: 80 },
    pressedAt: new Map(), pressedFrame: new Map(), pendingAct: new Map(), actGen: 0,
    releaseStick() {}, root: { isConnected: true, querySelectorAll: () => [] }, latched: new Set(),
    held: new Map(), mouseHeld: new Set(),
    sink: { key: (code, down) => events.push([performance.now(), code, down]), mouse: (b, down) => events.push([performance.now(), `mouse${b}`, down]), wheel() {} },
  });
  return { c, events };
}

let failed = 0;
async function test(name, fn) {
  try {
    await fn();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}
function assert(c, what) { if (!c) throw new Error(what); }

for (const [what, action] of [["a mouse button", { mouse: 0 }], ["a key", { key: "Space" }]]) {
  await test(`${what} pressed again while its release waits is held for the second press's time`, async () => {
    const { c, events } = controls();
    const id = "key" in action ? action.key : `mouse${action.mouse}`;
    c.act(action, true);
    await sleep(10);
    c.act(action, false); // too soon (press: 80 ms): waits
    await sleep(10);
    c.act(action, true); // pressed again meanwhile
    await sleep(300); // (the second press still held)
    const mine = events.filter((e) => e[1] === id).map((e) => e[2]);
    assert(mine.join() === "true,false,true", `events: ${mine.join()}`);
    c.act(action, false);
    await sleep(200);
    const all = events.filter((e) => e[1] === id);
    assert(all.map((e) => e[2]).join() === "true,false,true,false", `then: ${all.map((e) => e[2]).join()}`);
    assert(all[3][0] - all[2][0] >= 75, `second press held ${Math.round(all[3][0] - all[2][0])} ms`);
  });
}

await test("a press queued behind a release is dropped when everything is let go (pause)", async () => {
  const { c, events } = controls();
  c.act({ mouse: 0 }, true);
  await sleep(10);
  c.act({ mouse: 0 }, false);
  await sleep(10);
  c.act({ mouse: 0 }, true); // queued behind the release
  c.release(); // the page pauses
  await sleep(300);
  const mine = events.filter((e) => e[1] === "mouse0").map((e) => e[2]);
  assert(mine.at(-1) === false, `ends ${mine.join()}`);
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
