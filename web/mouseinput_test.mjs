// Input fidelity: what a mouse's motion becomes on its way to the program (host.ts MessageQueue.listen,
// Host.serializeEvent: the words host/src/wasm.rs parse_message reads). Drives the page's own pointer
// handlers with pointer events for N device pixels of motion at devicePixelRatio 1, 1.5 and 2, on a
// game frame shown at several scales, with the pointer lock held and not held, and checks:
// - locked: the program gets the motion in CSS pixels (as a DPI-unaware Windows program gets the mouse)
//   times the mouse speed (mousespeed.ts: 0.5 unless the player chose another for this program),
//   whatever the canvas scale and DPR, and nothing else (code 7, MouseMotion);
// - not locked (?nolock, and a desktop browser before the first click, after Escape, or with the lock
//   refused): the game's cursor is put under the pointer, in game pixels (code 8, MouseTo), and a
//   button acts there; never a plain position (code 4), which programs that re-centre the cursor and
//   read motion from there (Deus Ex, Thief) took as the pointer's whole distance from the centre;
// - the touch controls' look speed (touchLook, lookShape) changes nothing a mouse sends;
// - the mouse speed is kept per program, and touch ignores it.
// Run: third_party/node22/bin/node web/mouseinput_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dir = mkdtempSync(join(tmpdir(), "mouseinput-test-"));
const src = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
let js = (await transformWithOxc(src, "host.ts", { lang: "ts" })).code;
// The page's own modules: stand-ins (the screen's frame box is the test's), every name imported.
const names = new Set();
js = js.replace(/^import\s*(\{[^}]*\}|\*\s*as\s+\w+|\w+)\s*from\s*"\.\/[^"]+";?\s*$/gm, (_, spec) => {
  if (spec.startsWith("*")) names.add(spec.split(/\s+/).pop());
  else for (const n of spec.replace(/[{}]/g, "").split(",")) if (n.trim()) names.add(n.trim().split(/\s+as\s+/).pop());
  return "";
});
const stubs = [...names].map((n) => `const ${n} = globalThis.__stubs[${JSON.stringify(n)}] ?? globalThis.__stub;`).join("\n");
// Not the page's start (main), and the two classes for the test.
const start = js.lastIndexOf("main().catch(");
if (start < 0) throw new Error("host.ts: main() call not found");
js = `${stubs}\n${js.slice(0, start)}\nif (false) ${js.slice(start)}\nexport { MessageQueue, Host };\n`;

// The real mouse speed (mousespeed.ts), with a localStorage of the test's.
const store = new Map();
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) };
writeFileSync(join(dir, "mousespeed.mjs"), (await transformWithOxc(readFileSync(new URL("./mousespeed.ts", import.meta.url), "utf8"), "mousespeed.ts", { lang: "ts" })).code);
let speedLoads = 0;
const speedModule = () => import(pathToFileURL(join(dir, "mousespeed.mjs")).href + `?${speedLoads++}`);

// The browser, as much as host.ts's top level and the pointer handlers use.
const stub = new Proxy(function () {}, { get: (t, k) => (k === Symbol.toPrimitive ? () => "" : stub), apply: () => stub, construct: () => stub });
globalThis.__stub = stub;
let box = { left: 0, top: 0, scale: 1, w: 640, h: 480 };
globalThis.__stubs = { frameBox: () => box, gameSize: () => [box.w, box.h], holdOrdersOn: () => true, eventAge: () => 0, HOSTED: false };
let speed;
class Ev {
  constructor(type, init = {}) { Object.assign(this, { type, timeStamp: performance.now(), ...init }); }
  preventDefault() {}
}
class PointerEvent extends Ev {
  constructor(type, init = {}) { super(type, { pointerType: "mouse", pointerId: 1, isPrimary: true, button: -1, buttons: 0, clientX: 0, clientY: 0, movementX: 0, movementY: 0, ...init }); }
}
class KeyboardEvent extends Ev {}
class CustomEvent extends Ev { constructor(type, init = {}) { super(type); this.detail = init.detail; } }
Object.assign(globalThis, { PointerEvent, KeyboardEvent, CustomEvent });
globalThis.window = globalThis;
globalThis.location = { search: "" };
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "Mozilla/5.0 (X11; Linux x86_64) Chrome/140", maxTouchPoints: 0 }, configurable: true });
globalThis.addEventListener = () => {};
globalThis.matchMedia = () => ({ matches: false, addEventListener() {} });
globalThis.devicePixelRatio = 1;
globalThis.document = { pointerLockElement: null, addEventListener() {}, createElement: () => ({ style: {} }), hidden: false, hasFocus: () => true };
globalThis.Element = class {};
Element.prototype.requestPointerLock = function () {};

/** host.ts as loaded with this query string (its URL switches are read once, at load). */
let loads = 0;
async function load(search) {
  location.search = search;
  speed = await speedModule();
  Object.assign(globalThis.__stubs, { mouseSpeed: speed.mouseSpeed, setMouseProgram: speed.setMouseProgram, mouseSlider: speed.mouseSlider });
  const file = join(dir, `host-${loads++}.mjs`);
  writeFileSync(file, js);
  return import(pathToFileURL(file).href);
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

/** A page with the game's frame at `scale` CSS px per game pixel and a mouse on it. */
function page(mod, { scale, locked, touchLook }) {
  box = { left: 10, top: 20, scale, w: 640, h: 480 };
  const canvas = { style: {}, width: 640, height: 480 };
  document.pointerLockElement = locked ? canvas : null;
  const q = new mod.MessageQueue();
  q.listen(canvas);
  if (touchLook) {
    // The touch controls in Play mode, with the look speed turned up (touchui.ts setPlaying).
    q.touchLook = 4;
    q.lookShape = (dx, dy) => [dx * 3, dy * 3];
  }
  const host = Object.assign(Object.create(mod.Host.prototype), { window_: canvas, motionRest: [0, 0] });
  const sent = () => {
    const out = [];
    for (let e; (e = q.poll());) out.push(host.serializeEvent(e));
    return out;
  };
  return { canvas, q, sent };
}

/** The mouse moves `device` device pixels right and `device / 2` down in `steps` events, starting
 * over game pixel (100, 100), at devicePixelRatio `dpr`: the browser reports CSS pixels (positions and
 * movementX/Y, fractional where the device pixel is), as Chrome and Firefox do. */
function move(p, { dpr, scale, device, steps }) {
  const [x0, y0] = [box.left + 100.5 * scale, box.top + 100.5 * scale];
  let [x, y] = [x0, y0];
  for (let i = 1; i <= steps; i++) {
    const [nx, ny] = [x0 + (device * i) / steps / dpr, y0 + (device / 2) * i / steps / dpr];
    p.canvas.onpointermove(new PointerEvent("pointermove", { clientX: nx, clientY: ny, movementX: nx - x, movementY: ny - y }));
    [x, y] = [nx, ny];
  }
  return [x, y];
}
const gamePixel = (x, y) => [Math.floor((x - box.left) / box.scale), Math.floor((y - box.top) / box.scale)];

for (const [search, lockable] of [["", true], ["?nolock", false]]) {
  const mod = await load(search);
  for (const dpr of [1, 1.5, 2]) {
    for (const scale of [1, 5 / 3, 2.25]) {
      for (const locked of lockable ? [true, false] : [false]) {
        for (const touchLook of [false, true]) {
          const what = `${search || "lock-capable"} dpr ${dpr} scale ${scale.toFixed(2)} ${locked ? "locked" : "not locked"}${touchLook ? " touch look 4x" : ""}`;
          test(`${what}: 240 device px of motion`, () => {
            const p = page(mod, { scale, locked, touchLook });
            const [x, y] = move(p, { dpr, scale, device: 240, steps: 24 });
            const sent = p.sent();
            if (locked) {
              eq([...new Set(sent.map((m) => m[0]))], [7], "codes sent");
              const sum = sent.reduce((a, m) => [a[0] + m[1], a[1] + m[2]], [0, 0]);
              // CSS px times the mouse speed (whole pixels; the fraction left waits for the next move).
              const k = speed.MOUSE_SPEED_DEFAULT;
              eq(sum, [Math.trunc((240 / dpr) * k + 1e-9), Math.trunc((120 / dpr) * k + 1e-9)], "motion sent");
            } else {
              const codes = new Set(sent.map((m) => m[0]));
              if (codes.has(4)) throw new Error(`a plain position (code 4) went to the program: ${JSON.stringify(sent.find((m) => m[0] === 4))}`);
              eq([...codes], [8], "codes sent");
              const last = sent[sent.length - 1];
              eq([last[1], last[2]], gamePixel(x, y), "the game's cursor ends under the pointer");
            }
          });
          test(`${what}: a click`, () => {
            const p = page(mod, { scale, locked, touchLook });
            const [x, y] = [box.left + 300.5 * scale, box.top + 200.5 * scale];
            p.canvas.onpointerdown(new PointerEvent("pointerdown", { clientX: x, clientY: y, button: 0, buttons: 1 }));
            const sent = p.sent();
            const down = sent.find((m) => m[0] === 2);
            if (!down) throw new Error(`no button down sent: ${JSON.stringify(sent)}`);
            // Where the guest's cursor is (host::AT_CURSOR), which is put under the pointer first
            // when the lock isn't held.
            eq([down[1], down[2]], [-1, -1], "button position");
            if (!locked) eq(sent.filter((m) => m[0] === 8).map((m) => [m[1], m[2]]), [gamePixel(x, y)], "the cursor put under the pointer");
            else eq(sent.filter((m) => m[0] !== 2), [], "nothing else");
          });
        }
      }
    }
  }
}

// The mouse speed: the default, the player's choice per program, ?mousespeed=; touch ignores it.
{
  const mod = await load("");
  test("the default mouse speed is 0.5", () => eq(speed.mouseSpeed(), 0.5, "speed"));
  test("a mouse speed chosen for one program applies to it, not to another", () => {
    speed.setMouseProgram("dxd_prog");
    speed.setMouseSpeed(1.5);
    speed.setMouseProgram("th2_prog");
    eq(speed.mouseSpeed(), 0.5, "th2_prog's speed");
    speed.setMouseProgram("dxd_prog");
    eq(speed.mouseSpeed(), 1.5, "dxd_prog's speed");
    const p = page(mod, { scale: 2, locked: true, touchLook: false });
    move(p, { dpr: 1, scale: 2, device: 100, steps: 10 });
    eq(p.sent().reduce((a, m) => [a[0] + m[1], a[1] + m[2]], [0, 0]), [150, 75], "motion sent at 1.5");
    store.clear();
    speed.setMouseProgram("dxd_prog");
  });
  test("touch looking ignores the mouse speed", () => {
    speed.setMouseSpeed(0.1);
    const p = page(mod, { scale: 2, locked: false, touchLook: true });
    p.q.look(40, 0);
    eq(p.sent().reduce((a, m) => a + (m[0] === 7 ? m[1] : 0), 0), 160, "touch look motion (4x)");
    store.clear();
    speed.setMouseProgram("dxd_prog");
  });
}
{
  await load("?mousespeed=2");
  test("?mousespeed= overrides the setting", () => eq(speed.mouseSpeed(), 2, "speed"));
}

if (failed) {
  console.log(`mouseinput_test: ${failed} failed`);
  process.exit(1);
}
console.log("mouseinput_test: ok");
