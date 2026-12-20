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
// - the mouse speed is kept per program, and touch ignores it;
// - the first move after the pointer enters the game or the lock is released is a fresh reference (a
//   rebase, MouseTo flag 2), never a jump by the pointer's stale distance from where it was last seen;
//   and a move never homes (flag 1: for a DirectInput program a far move up and left, which turned
//   Halo's view by 70-200 px at every move after a rest), so an 8 px move after a rest is 8 px of
//   horizontal motion (issue 324).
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
  // (An init dictionary's own `type`, as an event passed for one has, isn't the event's type.)
  constructor(type, init = {}) { Object.assign(this, { timeStamp: performance.now(), ...init, type }); }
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
const docListeners = {};
globalThis.document = { pointerLockElement: null, addEventListener: (type, f) => (docListeners[type] ??= []).push(f), createElement: () => ({ style: {} }), hidden: false, hasFocus: () => true };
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
              if (sent.some((m) => m[3] & 1)) throw new Error(`a move homed: ${JSON.stringify(sent.find((m) => m[3] & 1))}`);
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

// A second button while another is held (issue 955): pointer events send it as a pointermove
// whose `button` names it; it reaches the game as that button's down and up.
for (const locked of [true, false]) {
  const mod = await load("");
  const p = page(mod, { scale: 1, locked, touchLook: false });
  const at = { clientX: 110.5, clientY: 120.5 };
  p.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at, button: 0, buttons: 1 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 2, buttons: 3 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 2, buttons: 1 }));
  p.canvas.onpointerup(new PointerEvent("pointerup", { ...at, button: 0, buttons: 0 }));
  await new Promise((ok) => setTimeout(ok, 100)); // (a short click's release waits a step)
  test(`${locked ? "locked" : "not locked"}: right pressed and released while left is held`, () => {
    const buttons = p.sent().filter((m) => m[0] === 2 || m[0] === 3).map((m) => [m[0], m[3] & 0xffff, m[3] >> 16]);
    // [down/up, the button (1 left, 4 right), the buttons held after it (host order: 1 left, 4 right)]
    eq(buttons, [[2, 1, 1], [2, 4, 5], [3, 4, 1], [3, 1, 0]], "button changes sent");
  });
  // Left let go while right is still held (left stayed down for good).
  const q = page(mod, { scale: 1, locked, touchLook: false });
  q.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at, button: 0, buttons: 1 }));
  q.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 2, buttons: 3 }));
  q.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 0, buttons: 2 }));
  q.canvas.onpointerup(new PointerEvent("pointerup", { ...at, button: 2, buttons: 0 }));
  await new Promise((ok) => setTimeout(ok, 100));
  test(`${locked ? "locked" : "not locked"}: left released while right is held`, () => {
    const buttons = q.sent().filter((m) => m[0] === 2 || m[0] === 3).map((m) => [m[0], m[3] & 0xffff, m[3] >> 16]);
    eq(buttons, [[2, 1, 1], [2, 4, 5], [3, 1, 4], [3, 4, 0]], "button changes sent");
  });
}

// A chorded release waits as a real release does (a quick second-button click isn't lost under
// ?fps), and a move whose `button` names a button that didn't change sends nothing.
{
  const mod = await load("");
  const p = page(mod, { scale: 1, locked: true, touchLook: false });
  const at = { clientX: 110.5, clientY: 120.5 };
  p.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at, button: 0, buttons: 1 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 0, buttons: 1, movementX: 3 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 2, buttons: 3 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at, button: 2, buttons: 1 }));
  const now = p.sent().filter((m) => m[0] === 2 || m[0] === 3).map((m) => [m[0], m[3] & 0xffff]);
  await new Promise((ok) => setTimeout(ok, 100));
  const later = p.sent().filter((m) => m[0] === 2 || m[0] === 3).map((m) => [m[0], m[3] & 0xffff]);
  test("a quick chorded click's release waits a step; an unchanged button sends nothing", () => {
    eq(now, [[2, 1], [2, 4]], "at once");
    eq(later, [[3, 4]], "a step later");
  });
}

// A short click's release waits a step (TOUCH_STEP_MS); input after it waits behind it, so a
// move after the click doesn't come while the button is still down (issue 965).
for (const locked of [true, false]) {
  const mod = await load("");
  const p = page(mod, { scale: 1, locked, touchLook: false });
  const at = (x) => ({ clientX: x, clientY: 120.5, movementX: 5, movementY: 0 });
  p.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at(110.5), button: 0, buttons: 1 }));
  p.canvas.onpointerup(new PointerEvent("pointerup", { ...at(110.5), button: 0, buttons: 0 }));
  p.canvas.onpointermove(new PointerEvent("pointermove", { ...at(150.5) }));
  p.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at(150.5), button: 0, buttons: 1 }));
  await new Promise((ok) => setTimeout(ok, 150));
  test(`${locked ? "locked" : "not locked"}: a quick click, a move and another press arrive in order`, () => {
    const kinds = p.sent().map((m) => ({ 2: "down", 3: "up", 7: "move", 8: "move" })[m[0]]).filter((k) => k);
    const order = kinds.filter((k, i) => k !== "move" || kinds[i - 1] !== "move");
    // (Without the lock a press first puts the game's cursor under the pointer: a move.)
    eq(order, locked ? ["down", "up", "move", "down"] : ["move", "down", "up", "move", "down"], "order");
  });
}

// A fast double click: down, up, down, up, each release a step after its press.
{
  const mod = await load("");
  const p = page(mod, { scale: 1, locked: true, touchLook: false });
  const at = { clientX: 110.5, clientY: 120.5 };
  for (let i = 0; i < 2; i++) {
    p.canvas.onpointerdown(new PointerEvent("pointerdown", { ...at, button: 0, buttons: 1 }));
    p.canvas.onpointerup(new PointerEvent("pointerup", { ...at, button: 0, buttons: 0 }));
  }
  await new Promise((ok) => setTimeout(ok, 200));
  test("a fast double click arrives down, up, down, up", () => {
    eq(p.sent().filter((m) => m[0] === 2 || m[0] === 3).map((m) => m[0]), [2, 3, 2, 3], "order");
  });
}

// A touch step that throws doesn't stop the ones after it (issue 966: the chain stayed rejected
// and touch input was dead until a reload).
{
  const mod = await load("");
  const p = page(mod, { scale: 1, locked: false, touchLook: false });
  let ran = false;
  const error = console.error;
  console.error = () => {};
  p.q.touch(() => { throw new Error("a step that fails"); }, 0);
  p.q.touch(() => (ran = true), 0);
  await new Promise((ok) => setTimeout(ok, 50));
  console.error = error;
  test("a touch step that throws: the next one still runs", () => eq(ran, true, "the next step ran"));
}

// A mouse press without pointer lock captures the pointer (issue 956): the release reaches the
// game wherever the pointer is let go (over the menu button, a touch chip), not stuck down.
{
  const mod = await load("?nolock");
  for (const locked of [false, true]) {
    test(`a mouse press ${locked ? "under pointer lock doesn't capture" : "without pointer lock captures the pointer"}`, () => {
      const p = page(mod, { scale: 1, locked, touchLook: false });
      const captured = [];
      p.canvas.setPointerCapture = (id) => captured.push(id);
      p.canvas.onpointerdown(new PointerEvent("pointerdown", { clientX: 50, clientY: 50, button: 0, buttons: 1, pointerId: 7 }));
      eq(captured, locked ? [] : [7], "captured");
    });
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

let drive, at;
// The first move after entry or the lock's release: no jump. A model of the host's side
// (user32 MessageQueue::cursor_to and rebase for a program reading DirectInput's relative motion, as
// Halo does): a rebase moves the cursor with no motion, a MouseTo without homing by the distance, and a
// homing MouseTo first pins the cursor far up and left.
{
  const mod = await load("");
  drive = (sent, state) => {
    for (const m of sent) {
      if (m[0] !== 8) continue;
      const [, x, y, flags] = m;
      if (flags & 2) [state.x, state.y] = [x, y];
      else if (flags & 1) { state.motion[1] += -4000 + y; [state.x, state.y] = [x, y]; }
      else if (state.x !== undefined) { state.motion[0] += x - state.x; state.motion[1] += y - state.y; [state.x, state.y] = [x, y]; }
      else [state.x, state.y] = [x, y];
    }
  };
  at = (p, gx, gy, buttons = 0) => p.canvas.onpointermove(new PointerEvent("pointermove", { clientX: box.left + (gx + 0.5) * box.scale, clientY: box.top + (gy + 0.5) * box.scale, buttons }));
  for (const [what, between] of [
    ["the pointer re-enters the game elsewhere", (p) => p.canvas.onpointerenter?.(new PointerEvent("pointerenter"))],
    ["the pointer lock was released", (p) => {
      // (Not by Escape, as the page sees it: no Escape for the game to serialize here.)
      p.q.listenKeys();
      const hasFocus = document.hasFocus;
      document.hasFocus = () => false;
      for (const f of docListeners.pointerlockchange ?? []) f();
      document.hasFocus = hasFocus;
    }],
  ]) {
    await (async () => {
      const p = page(mod, { scale: 2, locked: false, touchLook: false });
      const state = { motion: [0, 0] };
      // The game starts: the first move is a rebase.
      at(p, 50, 50);
      let first = p.sent();
      test(`${what}: the game's first move is a rebase`, () => eq(first.map((m) => m[3]), [2], "MouseTo flags"));
      drive(first, state);
      at(p, 60, 50);
      drive(p.sent(), state);
      await between(p);
      // The pointer comes back far away (it left the canvas, or was on the start screen), then moves 5.
      at(p, 500, 400);
      at(p, 505, 400);
      const sent = p.sent();
      drive(sent, state);
      test(`${what}: no jump, only the pointer's own motion`, () => {
        eq(sent.map((m) => m[3]), [2, 0], "MouseTo flags");
        eq(state.motion, [15, 0], "motion the program sees");
      });
    })();
  }
}

// A rest is not stale: the pointer's moves after it are motion as before, never a homing (HALO_MOUSE:
// one 8 px move after each rest turned Halo's view by 70-200 px, up as well).
{
  const mod = await load("");
  const p = page(mod, { scale: 2, locked: false, touchLook: false });
  const state = { motion: [0, 0] };
  at(p, 320, 240);
  drive(p.sent(), state);
  for (let i = 1; i <= 4; i++) {
    await new Promise((ok) => setTimeout(ok, 600));
    at(p, 320 + 4 * i, 240); // 8 CSS px at scale 2
  }
  const sent = p.sent();
  drive(sent, state);
  test("moves after rests: plain motion, no homing, no vertical", () => {
    eq(sent.map((m) => m[3]), [0, 0, 0, 0], "MouseTo flags");
    eq(state.motion, [16, 0], "motion the program sees");
  });
}

// A click homes the game's cursor only the first time after its position went stale (a rebase):
// later clicks while the pointer moves on don't (a homing turns a 3D view; Halo fired with an
// iPad's trackpad). Issue 331. (?touchstep=0: a click's release goes at once, so what follows it
// isn't held behind it, issue 965, and the checks can look right away.)
{
  const mod = await load("?touchstep=0");
  const p = page(mod, { scale: 2, locked: false, touchLook: false });
  const click = (gx, gy) => {
    const [x, y] = [box.left + (gx + 0.5) * box.scale, box.top + (gy + 0.5) * box.scale];
    p.canvas.onpointerdown(new PointerEvent("pointerdown", { clientX: x, clientY: y, button: 0, buttons: 1 }));
    p.canvas.onpointerup(new PointerEvent("pointerup", { clientX: x, clientY: y, button: 0, buttons: 0 }));
  };
  const flags = () => p.sent().filter((m) => m[0] === 8).map((m) => m[3]);
  at(p, 100, 100);
  at(p, 110, 100);
  test("click after a rebase: homed", () => {
    flags();
    click(110, 100);
    eq(flags(), [1], "MouseTo flags");
  });
  test("moves and clicks after it: none homed", () => {
    at(p, 120, 100);
    click(120, 100);
    at(p, 130, 104);
    click(130, 104);
    eq(flags(), [0, 0, 0, 0], "MouseTo flags");
  });
  test("after the pointer re-entered: a rebase, then the next click homes again", () => {
    p.canvas.onpointerenter(new PointerEvent("pointerenter"));
    at(p, 300, 200);
    at(p, 304, 200);
    click(304, 200);
    eq(flags(), [2, 0, 1], "MouseTo flags");
  });
}

// The homing checks above at the default step: a click's release waits, and what follows waits
// behind it, then the same flags.
{
  const mod = await load("");
  const p = page(mod, { scale: 2, locked: false, touchLook: false });
  const click = async (gx, gy) => {
    const [x, y] = [box.left + (gx + 0.5) * box.scale, box.top + (gy + 0.5) * box.scale];
    p.canvas.onpointerdown(new PointerEvent("pointerdown", { clientX: x, clientY: y, button: 0, buttons: 1 }));
    p.canvas.onpointerup(new PointerEvent("pointerup", { clientX: x, clientY: y, button: 0, buttons: 0 }));
    await new Promise((ok) => setTimeout(ok, 80));
  };
  const flags = () => p.sent().filter((m) => m[0] === 8).map((m) => m[3]);
  at(p, 100, 100);
  at(p, 110, 100);
  await click(110, 100);
  const first = flags();
  at(p, 120, 100);
  await click(120, 100);
  at(p, 130, 104);
  await click(130, 104);
  const later = flags();
  test("at the default step: the click after a rebase homes, later ones don't", () => {
    eq(first.at(-1), 1, "the first click");
    eq(later, [0, 0, 0, 0], "moves and clicks after it");
  });
}

// Issue 1793: the GL canvas replacing the locked 2D canvas (gl_run's replaceWith) ends the lock;
// that loss is not the player's Escape, so the game gets none. A loss with the canvas still on
// the page (the browser took Escape) still sends one.
{
  const mod = await load("");
  const escapes = (removed) => {
    const p = page(mod, { scale: 2, locked: false, touchLook: false });
    p.q.listenKeys();
    p.canvas.isConnected = true;
    document.pointerLockElement = p.canvas;
    for (const f of docListeners.pointerlockchange ?? []) f();
    if (removed) p.canvas.isConnected = false;
    document.pointerLockElement = null;
    for (const f of docListeners.pointerlockchange ?? []) f();
    const out = [];
    for (let e; (e = p.q.poll());) if (e.code === "Escape") out.push(e.type);
    docListeners.pointerlockchange = [];
    return out;
  };
  test("a lock lost to the canvas swap sends no Escape (issue 1793)", () => eq(escapes(true), [], "Escape events"));
  test("a lock lost to Escape still sends one", () => eq(escapes(false), ["keydown", "keyup"], "Escape events"));
}

if (failed) {
  console.log(`mouseinput_test: ${failed} failed`);
  process.exit(1);
}
console.log("mouseinput_test: ok");
