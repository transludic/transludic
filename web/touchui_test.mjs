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
const { TouchControls, hasTouch, charKey, touchLayoutFor } = await import(join(dir, "touchui.mjs"));
// The same module built as a hosted page (HOSTED): layouts of programs not published there drop out.
const hostedDir = mkdtempSync(join(tmpdir(), "touchui-test-hosted-"));
writeFileSync(join(hostedDir, "touchui.mjs"), readFileSync(join(dir, "touchui.mjs"), "utf8"));
writeFileSync(join(hostedDir, "frames.mjs"), readFileSync(join(dir, "frames.mjs"), "utf8"));
writeFileSync(join(hostedDir, "config.mjs"), "export const HOSTED = true, SHIP_DUKE = false, SHIP_SC = false, SHIP_UT = false;\n");
const hosted = await import(join(hostedDir, "touchui.mjs"));
// And as a page that ships Duke (SHIP_DUKE).
const dukeDir = mkdtempSync(join(tmpdir(), "touchui-test-duke-"));
writeFileSync(join(dukeDir, "touchui.mjs"), readFileSync(join(dir, "touchui.mjs"), "utf8"));
writeFileSync(join(dukeDir, "frames.mjs"), readFileSync(join(dir, "frames.mjs"), "utf8"));
writeFileSync(join(dukeDir, "config.mjs"), "export const HOSTED = false, SHIP_DUKE = true, SHIP_SC = false, SHIP_UT = false;\n");
const withDuke = await import(join(dukeDir, "touchui.mjs"));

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

// Issue 968: a release still waiting from before everything was let go (the menu opened) let go
// of the same button held again after.
await test("a release waiting from before a release-all doesn't let go of a new hold", async () => {
  const { c, events } = controls();
  c.act({ mouse: 0 }, true);
  await sleep(10);
  c.act({ mouse: 0 }, false); // too soon (press: 80 ms): waits
  c.release(); // the menu opens: everything let go
  await sleep(10);
  c.act({ mouse: 0 }, true); // the menu closed, Fire held again
  await sleep(200);
  const mine = events.filter((e) => e[1] === "mouse0").map((e) => e[2]);
  assert(mine.at(-1) === true, `held again, but: ${mine.join()}`);
});

await test("two quick taps' chained release from before a release-all doesn't let go of a new hold", async () => {
  const { c, events } = controls();
  c.act({ mouse: 0 }, true);
  c.act({ mouse: 0 }, false); // waits
  c.act({ mouse: 0 }, true); // chained behind it
  c.act({ mouse: 0 }, false); // chained too
  c.release();
  await sleep(10);
  c.act({ mouse: 0 }, true);
  await sleep(300);
  const mine = events.filter((e) => e[1] === "mouse0").map((e) => e[2]);
  assert(mine.at(-1) === true, `held again, but: ${mine.join()}`);
});

// Issue 966: a soft keyboard step that threw stopped every key typed after it.
await test("a typed key whose step throws doesn't stop the keys after it", async () => {
  const { c, events } = controls();
  c.typing = Promise.resolve();
  const key = c.sink.key;
  let first = true;
  c.sink.key = (code, down) => {
    if (first) { first = false; throw new Error("a step that fails"); }
    key(code, down);
  };
  const error = console.error;
  console.error = () => {};
  c.typeKey("KeyA", false);
  c.typeKey("KeyB", false);
  await sleep(150);
  console.error = error;
  const typed = events.map((e) => `${e[1]}${e[2] ? "+" : "-"}`).join();
  assert(typed === "KeyA-,KeyB+,KeyB-", `typed: ${typed}`);
});

// The controls show at once only on a touch screen: a coarse pointer without touch points (a desktop
// browser with a tablet or pen driver) leaves them for the first touch, so they never cover a mouse
// (issue 307).
// Issue 954: a backslash before ";" in the table escaped it, so every key after ] was one off.
await test("the soft keyboard's punctuation: each character is its own US key", async () => {
  const want = {
    "`": ["Backquote", false], "-": ["Minus", false], "=": ["Equal", false], "[": ["BracketLeft", false],
    "]": ["BracketRight", false], "\\": ["Backslash", false], ";": ["Semicolon", false], "'": ["Quote", false],
    ",": ["Comma", false], ".": ["Period", false], "/": ["Slash", false],
    "~": ["Backquote", true], "{": ["BracketLeft", true], "}": ["BracketRight", true], "|": ["Backslash", true],
    ":": ["Semicolon", true], '"': ["Quote", true], "<": ["Comma", true], ">": ["Period", true], "?": ["Slash", true],
    "’": ["Quote", false], "0": ["Digit0", false], ")": ["Digit0", true],
  };
  for (const [ch, key] of Object.entries(want)) {
    const got = charKey(ch);
    if (JSON.stringify(got) !== JSON.stringify(key)) throw new Error(`${JSON.stringify(ch)}: ${JSON.stringify(got)}, want ${JSON.stringify(key)}`);
  }
});

// The controls show at once only on a touch screen: a coarse pointer without touch points (a desktop
// browser with a tablet or pen driver) leaves them for the first touch, so they never cover a mouse
// (issue 307).
for (const [coarse, points, want] of [[true, 0, false], [true, 5, true], [false, 5, false], [false, 0, false]]) {
  await test(`controls at start: pointer coarse ${coarse}, ${points} touch points: ${want ? "shown" : "on first touch"}`, () => {
    const saved = [globalThis.matchMedia, Object.getOwnPropertyDescriptor(globalThis, "navigator"), globalThis.document];
    globalThis.document = { createElement: () => ({}) };
    globalThis.matchMedia = (q) => ({ matches: q === "(pointer: coarse)" ? coarse : false, addEventListener() {} });
    Object.defineProperty(globalThis, "navigator", { value: { maxTouchPoints: points }, configurable: true });
    let shown = false;
    const show = TouchControls.prototype.show;
    TouchControls.prototype.show = () => { shown = true; };
    try {
      assert(hasTouch() === points > 0, "hasTouch");
      new TouchControls({ buttons: [] }, {});
      assert(shown === want, `shown ${shown}`);
    } finally {
      TouchControls.prototype.show = show;
      globalThis.matchMedia = saved[0];
      if (saved[1]) Object.defineProperty(globalThis, "navigator", saved[1]);
      globalThis.document = saved[2];
    }
  });
}

await test("the Curse of Monkey Island demo: Skip is Escape, Inventory the right button, touch stays a mouse", async () => {
  const l = touchLayoutFor("comi_prog");
  assert(l, "a layout on the dev page");
  const by = Object.fromEntries(l.buttons.map((b) => [b.label, b.action]));
  assert(by.Skip?.key === "Escape", `Skip: ${JSON.stringify(by.Skip)}`);
  assert(by.Inventory?.mouse === 2, `Inventory: ${JSON.stringify(by.Inventory)}`);
  assert(l.buttons.length === 2, `buttons: ${l.buttons.map((b) => b.label)}`);
  // No stick and no look: a tap clicks, a finger held still holds the left button (the verb coin).
  assert(l.stick === undefined && l.look === undefined && l.lookStick === undefined, "no stick or look");
  assert(hosted.touchLayoutFor("comi_prog") === undefined, "not in a hosted build");
});

await test("the Oddworld: Abe's Oddysee demo: the arrows on the stick, Shift at its rim, keys held a frame", async () => {
  const l = touchLayoutFor("abe_prog");
  assert(l, "a layout on the dev page");
  assert(JSON.stringify(l.stick?.keys) === JSON.stringify(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]), `stick: ${JSON.stringify(l.stick)}`);
  assert(l.stick.runKey === "ShiftLeft" && l.stick.pulse === undefined, "Shift at the rim, no pulses");
  const by = Object.fromEntries(l.buttons.map((b) => [b.label, b.action]));
  const want = { Jump: "Space", Action: "ControlLeft", Throw: "KeyZ", Sneak: "AltLeft", Run: "ShiftLeft", Enter: "Enter", Menu: "Escape" };
  for (const [label, key] of Object.entries(want)) assert(by[label]?.key === key, `${label}: ${JSON.stringify(by[label])}`);
  // A tap must outlast a frame of the game's keyboard reads (GetKeyboardState once a frame).
  assert(l.press >= 100, `press ${l.press}`);
  assert(l.strip.map((k) => k.key).join() === "Digit1,Digit2,Digit3,Digit4,Digit5,Digit6,Digit7,Digit8,Digit0", "GameSpeak strip");
  assert(hosted.touchLayoutFor("abe_prog") === undefined, "not in a hosted build");
});

await test("the Oddworld: Abe's Exoddus demo: Abe's layout (the same engine and default keys), dev page only", async () => {
  const l = touchLayoutFor("exo_prog");
  assert(l, "a layout on the dev page");
  assert(JSON.stringify(l) === JSON.stringify(touchLayoutFor("abe_prog")), "the same layout as abe_prog");
  assert(hosted.touchLayoutFor("exo_prog") === undefined, "not in a hosted build");
});

await test("the translated DOS demos: a layout each on the dev page, none hosted; their games' keys", async () => {
  const progs = ["sam_prog", "ihnm_prog", "foa_prog", "gk1_prog", "xcm_prog", "sw_prog", "ewj_prog", "ssk_prog"];
  for (const p of progs) {
    const l = touchLayoutFor(p);
    assert(l, `${p}: a layout on the dev page`);
    assert(hosted.touchLayoutFor(p) === undefined, `${p}: not in a hosted build`);
    const keys = l.buttons.map((b) => b.action?.key ?? `mouse${b.action?.mouse}`);
    // Every demo can answer a prompt and leave a screen by touch alone.
    assert(keys.includes("Escape"), `${p}: Escape (${keys})`);
    assert(keys.includes("Enter"), `${p}: Enter (${keys})`);
  }
  const by = (p) => Object.fromEntries(touchLayoutFor(p).buttons.map((b) => [b.label, b.action]));
  // The point-and-click ones: no stick and no look (a tap is a click where the finger is); the
  // right button where the game cycles its cursor with it; presses outlast a slow game's frame.
  for (const p of ["sam_prog", "ihnm_prog", "foa_prog", "gk1_prog", "xcm_prog"]) {
    const l = touchLayoutFor(p);
    assert(!l.stick && !l.look, `${p}: touch is the mouse`);
    assert(l.press >= 100, `${p}: press ${l.press}`);
  }
  assert(by("sam_prog").Cursor?.mouse === 2 && by("gk1_prog").Cursor?.mouse === 2, "Cursor: the right button");
  // Shadow Warrior: the Build engine's defaults (SW.CFG), as Duke's.
  const sw = touchLayoutFor("sw_prog");
  assert(JSON.stringify(sw.stick.keys) === JSON.stringify(["ArrowUp", "ArrowDown", "Comma", "Period"]), `sw stick ${JSON.stringify(sw.stick)}`);
  assert(JSON.stringify(sw.stick.turn) === JSON.stringify(["ArrowLeft", "ArrowRight"]) && sw.stick.runKey === "ShiftLeft", "sw turn/run");
  assert(sw.look > 0 && sw.lookY === 0, "sw: a drag turns, its vertical part dropped (the mouse's Y walks)");
  // A landing finger homes the dos driver's motion counters (issue 1667), which the Build engine
  // turns by: Play mode's taps stay put (host.ts lookTapsMove false).
  assert(sw.playTapsStay === true, "sw: taps don't move the (turning) mouse");
  assert(withDuke.touchLayoutFor("duk_prog")?.playTapsStay === true, "duke: taps don't move the (turning) mouse");
  const swk = by("sw_prog");
  for (const [label, key] of Object.entries({ Fire: "ControlLeft", Open: "Space", Jump: "KeyA", Crouch: "KeyZ", "Weapon ›": "Quote", Map: "Tab" }))
    assert(swk[label]?.key === key, `sw ${label}: ${JSON.stringify(swk[label])}`);
  assert(sw.strip.map((k) => k.key).join() === "Digit1,Digit2,Digit3,Digit4,Digit5,Digit6,Digit7,Digit8,Digit9,Digit0", "sw weapons strip");
  // Earthworm Jim (README): the arrows, Ctrl jumps, Alt fires, Shift whips.
  const ewj = touchLayoutFor("ewj_prog");
  assert(JSON.stringify(ewj.stick.keys) === JSON.stringify(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"]) && !ewj.look, "ewj stick");
  const ek = by("ewj_prog");
  for (const [label, key] of Object.entries({ Jump: "ControlLeft", Fire: "AltLeft", Whip: "ShiftLeft", Pause: "KeyP" }))
    assert(ek[label]?.key === key, `ewj ${label}: ${JSON.stringify(ek[label])}`);
  // System Shock (SSHELP.TXT): S/X walk and back, A/D turn, Enter fires; the mouse is a cursor.
  const ssk = touchLayoutFor("ssk_prog");
  assert(JSON.stringify(ssk.stick.keys) === JSON.stringify(["KeyS", "KeyX", "KeyA", "KeyD"]) && !ssk.look && ssk.keyboard, "ssk stick, no look, keyboard");
  const sk = by("ssk_prog");
  for (const [label, key] of Object.entries({ Fire: "Enter", Jump: "Space", Crouch: "KeyG", Stand: "KeyT", "‹ Step": "KeyZ", "Step ›": "KeyC", Weapon: "Tab" }))
    assert(sk[label]?.key === key, `ssk ${label}: ${JSON.stringify(sk[label])}`);
});

// Issue 1690: setPointerCapture throws for a pointer the browser can't find (WebKit's synthetic
// test pointers: "The object can not be found here."). The sticks still engage: the throw came
// after `finger` was set and before `home`/`origin`, leaving the stick dead.
const thrown = [];
function fakeDom() {
  const made = [];
  const elem = () => {
    const listeners = {};
    const classes = new Set();
    const e = {
      style: {}, children: [], className: "",
      classList: { add: (c) => classes.add(c), remove: (c) => classes.delete(c), toggle: (c, on) => (on ? classes.add(c) : classes.delete(c)), contains: (c) => classes.has(c) },
      appendChild(c) { this.children.push(c); return c; },
      addEventListener(t, f) { (listeners[t] ??= []).push(f); },
      getBoundingClientRect: () => ({ left: 100, top: 500, width: 120, height: 120 }),
      setPointerCapture() { throw new Error("The object can not be found here."); },
      releasePointerCapture() { throw new Error("The object can not be found here."); },
      // As a browser dispatches: a listener's throw is reported, not passed to the dispatcher.
      fire(type, ev) {
        for (const f of listeners[type] ?? []) {
          try { f({ type, preventDefault() {}, currentTarget: e, ...ev }); } catch (err) { thrown.push(err); }
        }
      },
    };
    made.push(e);
    return e;
  };
  globalThis.document = { createElement: elem, querySelector: () => null };
  return { made, root: elem() };
}
await test("the stick engages when setPointerCapture throws (issue 1690)", async () => {
  const { made, root } = fakeDom();
  const keys = [];
  const c = Object.create(TouchControls.prototype);
  Object.assign(c, { root, held: new Map(), layout: {}, sink: { key: (code, down) => keys.push([code, down]) } });
  c.addStick({ keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"] });
  const base = made.find((e) => e.className === "stick");
  const knob = made.find((e) => e.className === "knob");
  base.fire("pointerdown", { pointerId: 7, clientX: 160, clientY: 560 });
  assert(base.classList.contains("active"), "base not active after pointerdown");
  base.fire("pointermove", { pointerId: 7, clientX: 260, clientY: 560 }); // lean right
  await sleep(20); // (the axis presses from a timer)
  assert(/translate\((?!0px)/.test(knob.style.transform ?? ""), `knob: ${knob.style.transform}`);
  assert(keys.some(([k, d]) => k === "ArrowRight" && d), `keys: ${JSON.stringify(keys)}`);
  base.fire("pointerup", { pointerId: 7, clientX: 260, clientY: 560 });
  await sleep(150); // (a press lasts at least MIN_PRESS_MS)
  assert(keys.some(([k, d]) => k === "ArrowRight" && !d), `released: ${JSON.stringify(keys)}`);
  delete globalThis.document;
});
await test("the look stick engages when setPointerCapture throws (issue 1690)", async () => {
  const { made, root } = fakeDom();
  let rafs = 0;
  globalThis.requestAnimationFrame = () => ++rafs;
  globalThis.cancelAnimationFrame = () => {};
  const c = Object.create(TouchControls.prototype);
  Object.assign(c, { root, held: new Map(), layout: { lookStick: true }, sink: { key() {}, look() {}, touchLook: 1 } });
  c.addLookStick();
  const zone = made.find((e) => e.className === "zone look");
  const base = made.find((e) => e.className === "stick look");
  zone.fire("pointerdown", { pointerId: 9, clientX: 800, clientY: 500 });
  assert(base.classList.contains("active"), "look base not active");
  assert(rafs > 0, "no look frame requested");
  delete globalThis.document;
  delete globalThis.requestAnimationFrame;
  delete globalThis.cancelAnimationFrame;
});

await test("two fingers on one key button: the key goes up at the last finger's lift (issue 1791)", async () => {
  const { made, root } = fakeDom();
  const keys = [];
  const c = Object.create(TouchControls.prototype);
  Object.assign(c, {
    root, held: new Map(), layout: { press: 0 }, buttonEls: [], latched: new Map(),
    pressedAt: new Map(), pressedFrame: new Map(), pendingAct: new Map(), actGen: 0,
    sink: { key: (code, down) => keys.push([code, down]) },
  });
  c.addButton({ label: "Fire", at: ["bl", 0, 0], action: { key: "ControlLeft" } });
  const btn = made.find((e) => e.textContent === "Fire");
  for (const [type, id] of [["pointerdown", 1], ["pointerdown", 2], ["pointerup", 1], ["lostpointercapture", 1]]) {
    btn.fire(type, { pointerId: id, clientX: 10, clientY: 10 });
    await sleep(60);
  }
  assert(keys.map((k) => k[1]).join() === "true", `held by finger 2: ${JSON.stringify(keys)}`);
  btn.fire("pointerup", { pointerId: 2, clientX: 10, clientY: 10 });
  btn.fire("lostpointercapture", { pointerId: 2, clientX: 10, clientY: 10 });
  await sleep(150);
  assert(keys.map((k) => k[1]).join() === "true,false", `after both lifts: ${JSON.stringify(keys)}`);
  assert(c.held.size === 0, `still held: ${[...c.held.keys()]}`);
  assert(!btn.classList.contains("down"), "button still down");
  delete globalThis.document;
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
await test("the counter-cursor DOS demos opt in on the page (deusex-web issue 1691)", async () => {
  // Sam & Max and Fate of Atlantis draw their cursor from the int 33h motion counters (000Bh), so a
  // tap lands the cursor only when the program's page env sets THESEUS_DOS_COUNTER_CURSOR=1.
  const host = readFileSync(new URL("./host.ts", import.meta.url), "utf8");
  for (const p of ["sam_prog", "foa_prog"]) {
    const line = host.split("\n").find((l) => l.includes(`["${p}",`));
    assert(line, `${p}: a PROGRAMS entry`);
    assert(line.includes('["THESEUS_DOS_COUNTER_CURSOR", "1"]'), `${p}: the counter-cursor opt-in (${line.trim()})`);
  }
});

// A failure fails the run (the gate runs this file by its exit status).
if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
