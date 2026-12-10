// Offline checks of the screen wake lock (wakelock.ts): refused at start, it is asked for again at
// the next gesture; let go by the browser (an app switch) and refused again when the page shows,
// the next gesture asks again too (issue 967: the gesture listeners were never added again).
// Run: third_party/node22/bin/node web/wakelock_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const listeners = new Map();
const on = (map) => (type, f) => (map.get(type) ?? map.set(type, new Set()).get(type)).add(f);
const off = (map) => (type, f) => map.get(type)?.delete(f);
const fire = async (map, type) => {
  for (const f of [...(map.get(type) ?? [])]) f();
  await new Promise((ok) => setTimeout(ok, 0));
};
const docListeners = new Map();
globalThis.location = { search: "" };
globalThis.window = { addEventListener: on(listeners), removeEventListener: off(listeners) };
globalThis.document = { visibilityState: "visible", addEventListener: on(docListeners) };
let grant = false, requests = 0, current;
Object.defineProperty(globalThis, "navigator", {
  value: {
    wakeLock: {
      request: async () => {
        requests++;
        if (!grant) throw new Error("NotAllowedError");
        return (current = { released: false, release: async () => {}, addEventListener() {} });
      },
    },
  },
  configurable: true,
});

const dir = mkdtempSync(join(tmpdir(), "wakelock-test-"));
const src = readFileSync(new URL("./wakelock.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "wakelock.mjs"), (await transformWithOxc(src, "wakelock.ts", { lang: "ts" })).code);
const { WakeLock } = await import(join(dir, "wakelock.mjs"));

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

await test("refused, held at a tap, let go and refused again: the next tap asks again", async () => {
  new WakeLock(() => {});
  await new Promise((ok) => setTimeout(ok, 0));
  assert(requests === 1 && !current, "refused at start");
  grant = true;
  await fire(listeners, "pointerup");
  assert(current && !current.released, "held after a tap");
  await fire(listeners, "pointerup"); // (the tap after: the listeners go)
  // An app switch: the browser lets it go; back, the request is refused again.
  current.released = true;
  grant = false;
  await fire(docListeners, "visibilitychange");
  const before = requests;
  grant = true;
  await fire(listeners, "pointerup");
  assert(requests === before + 1, `a tap after the second refusal asked ${requests - before} times`);
  assert(!current.released, "held again");
});

await test("one tap (pointerup, touchend, click) makes one request", async () => {
  current.released = true;
  grant = false;
  await fire(docListeners, "visibilitychange");
  const before = requests;
  for (const t of ["pointerup", "touchend", "click"]) for (const f of [...(listeners.get(t) ?? [])]) f();
  await new Promise((ok) => setTimeout(ok, 0));
  assert(requests === before + 1, `${requests - before} requests`);
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
