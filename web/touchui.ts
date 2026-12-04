// On-screen controls for touch-only devices (an iPad without keyboard, trackpad or gamepad):
// a thumb stick and buttons over the game, mapped onto its keyboard and mouse input as one layout
// per program (LAYOUTS). Touches outside the controls reach the game's canvas (host.ts), so a
// program without a layout (an RTS, say, where taps are clicks) shows nothing.
//
// Two modes, switched by the Mode chip (top right):
// - Play: the controls show; a drag on the game turns the view (mouse-look, `look` counts per
//   page pixel times the player's Look speed, ⋯ menu), a tap clicks (Deus Ex: fires in play,
//   picks in menus).
// - Mouse: the controls hide and touch is a mouse: the game's cursor goes under the finger, a tap
//   clicks there, a finger held still then moved drags (menus, conversations, the inventory).
// The page can't tell when the game shows a menu, so a button that opens one (`opens`: the
// inventory, the main menu) switches to Mouse; Back (closes it) and the Mode chip switch back.
//
// A Keyboard chip brings up the soft keyboard (a hidden text field) and types what it sends as
// the program's keys: names (Deus Ex's save names), codes on keypads, the console.

import type { PadAction, PadSink } from "./gamepad.js";

/** Where the controls' input goes: the program's keys and mouse buttons, as for a gamepad. While
 * the controls show, a second finger on the game doesn't send Escape (host.ts): a thumb that
 * misses the stick would open the menu, and Menu and Back do that. `touchLook` (host.ts
 * MessageQueue): counts per page pixel a finger on the game turns the view by, or undefined for
 * touch as a mouse; `look` turns the view by page pixels at that scale. */
export interface TouchSink extends PadSink {
  secondFingerEscape: boolean;
  touchLook: number | undefined;
  look(dx: number, dy: number): void;
}

/** A button: its label, what it does, where it sits. */
export interface TouchButton {
  label: string;
  /** While held (key, mouse button), or once per press (wheel). */
  action: PadAction;
  /** Its center, in thumbs (THUMB px) from the given corner of the safe area. */
  at: ["bl" | "br" | "tl" | "tr", number, number];
  /** A press toggles the key (crouch). */
  toggle?: boolean;
  /** Pressing it opens a menu: Mouse mode until Back or the Mode chip. */
  opens?: boolean;
  /** Bigger: the main actions under the right thumb. */
  big?: boolean;
  /** A finger on it that moves also turns the view (Fire: aim while firing). */
  aim?: boolean;
}

export interface TouchLayout {
  /** The left thumb's stick, as four keys (forward, back, left, right), pressed past a dead
   * zone. Within `walk` of the center the `walkKey` is held as well (a slower gait). */
  stick?: { keys: [string, string, string, string]; walkKey?: string; walk?: number };
  buttons: TouchButton[];
  /** A row of small keys along the top, below the page's ⋯ button (Deus Ex's belt slots: the game
   * draws its belt along the bottom). */
  strip?: { label: string; key: string }[];
  /** Back, shown in Mouse mode after a button opened a menu: the key that closes it. */
  back?: string;
  /** Play mode's mouse-look: the program's mouse counts per page pixel a finger moves, at Look
   * speed 1. Without it, a drag on the game moves the cursor in both modes. */
  look?: number;
  /** A Keyboard chip (the soft keyboard), for programs that take typed text. */
  keyboard?: boolean;
  /** The mode at start: Mouse for a program that starts in its menus (Deus Ex), else Play. */
  start?: "play" | "mouse";
}

export const LAYOUTS: Record<string, TouchLayout> = {
  // Deus Ex, its default bindings (User.ini). The right thumb looks by dragging on the game and
  // fires with Fire (or a tap on the game); menus are tapped directly, in either mode.
  dxp_prog: {
    stick: { keys: ["KeyW", "KeyS", "KeyA", "KeyD"], walkKey: "ShiftLeft", walk: 0.6 },
    back: "Escape",
    look: 1.6,
    keyboard: true,
    start: "mouse",
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], big: true, aim: true }, // ParseLeftClick|Fire
      { label: "Use", action: { mouse: 2 }, at: ["br", 2.55, 0.8], big: true }, // ParseRightClick
      { label: "Jump", action: { key: "Space" }, at: ["br", 0.75, 2.75] },
      { label: "Crouch", action: { key: "KeyX" }, at: ["br", 2.15, 2.25], toggle: true }, // Duck
      { label: "Reload", action: { key: "Semicolon" }, at: ["br", 0.75, 4.05] },
      { label: "‹ Item", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // PrevBeltItem
      { label: "Item ›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // NextBeltItem
      { label: "Inventory", action: { key: "F1" }, at: ["tr", 0.75, 1.75], opens: true },
      { label: "Goals", action: { key: "F2" }, at: ["tr", 0.75, 2.95], opens: true },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true },
    ],
    // ActivateBelt 1-9, 0.
    strip: [..."1234567890"].map((d) => ({ label: d, key: `Digit${d}` })),
  },
  // Unreal Tournament, its default bindings (User.ini, [Engine.Input]). Dragging on the game
  // looks; Fire is a button, held to keep firing (UT's weapons fire while it is down).
  utp_prog: {
    stick: { keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"], walkKey: "ShiftLeft", walk: 0.6 },
    back: "Escape",
    buttons: [
      { label: "Fire", action: { mouse: 0 }, at: ["br", 1.1, 1.3], big: true },
      { label: "Alt", action: { mouse: 2 }, at: ["br", 2.5, 0.75] }, // AltFire
      { label: "Jump", action: { key: "Space" }, at: ["br", 0.75, 2.75] },
      { label: "Crouch", action: { key: "KeyC" }, at: ["br", 2.35, 2.2], toggle: true }, // Duck
      { label: "‹ Weapon", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // PrevWeapon
      { label: "Weapon ›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // NextWeapon
      { label: "Scores", action: { key: "F1" }, at: ["tr", 0.75, 1.75] },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true },
    ],
  },
  // Duke Nukem 3D (DOS), its default keys (DUKE3D.CFG). The arrows walk and turn; dragging on
  // the game turns (the mouse). Its menus are keyboard only, so the controls stay up in them:
  // the stick moves through a menu, Enter picks, Menu (Escape) backs out.
  duk_prog: {
    stick: { keys: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"], walkKey: "ShiftLeft", walk: 0.6 },
    buttons: [
      { label: "Fire", action: { key: "ControlLeft" }, at: ["br", 1.1, 1.3], big: true },
      { label: "Open", action: { key: "Space" }, at: ["br", 2.5, 0.75] },
      { label: "Jump", action: { key: "KeyA" }, at: ["br", 0.75, 2.75] },
      { label: "Crouch", action: { key: "KeyZ" }, at: ["br", 2.35, 2.2] },
      { label: "Kick", action: { key: "Backquote" }, at: ["br", 3.6, 1.6] },
      { label: "Enter", action: { key: "Enter" }, at: ["tr", 0.75, 1.75] },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75] },
    ],
  },
};

/** Look speed (a factor on the layout's `look`): ?looksens=, else the player's choice (⋯ menu),
 * else 1. */
const LOOK_KEY = "theseus-look-speed";
export function lookSpeed(): number {
  const param = Number(new URLSearchParams(location.search).get("looksens"));
  if (param > 0) return param;
  try {
    const v = Number(localStorage.getItem(LOOK_KEY));
    if (v > 0) return v;
  } catch {}
  return 1;
}
/** Look speed steps on the menu's slider. */
const LOOK_STEPS = [0.25, 0.35, 0.5, 0.7, 0.85, 1, 1.2, 1.4, 1.7, 2, 2.5, 3, 4];

/** Shortest press the program is sure to see (ms): a press and release in the same frame can be
 * lost under ?fps (host.ts TOUCH_STEP_MS spaces taps the same way). */
const MIN_PRESS_MS = 50;

/** Button size, CSS pixels (a thumb). */
const THUMB = 64;

const STYLE = `
.touchui { position: fixed; inset: 0; z-index: 3; pointer-events: none; font: 600 11px/1.1 system-ui, -apple-system, sans-serif; letter-spacing: 0.06em; text-transform: uppercase; color: rgba(255,255,255,0.85); -webkit-user-select: none; user-select: none; -webkit-touch-callout: none; }
.touchui > * { pointer-events: auto; touch-action: none; position: absolute; box-sizing: border-box; }
.touchui .btn { width: ${THUMB}px; height: ${THUMB}px; margin: -${THUMB / 2}px; border-radius: 50%; display: flex; align-items: center; justify-content: center; text-align: center; background: rgba(10,14,20,0.32); border: 1.5px solid rgba(255,255,255,0.38); -webkit-backdrop-filter: blur(3px); backdrop-filter: blur(3px); transition: background 80ms, transform 80ms; }
.touchui .btn.long { font-size: 9px; letter-spacing: 0.02em; }
.touchui .btn.big { width: ${THUMB * 1.3}px; height: ${THUMB * 1.3}px; margin: -${THUMB * 0.65}px; font-size: 13px; }
.touchui .btn.down, .touchui .btn.on { background: rgba(255,255,255,0.32); transform: scale(0.94); }
.touchui .btn.on { border-color: rgba(140,200,255,0.9); }
.touchui .stick { width: ${THUMB * 2.2}px; height: ${THUMB * 2.2}px; margin: -${THUMB * 1.1}px; border-radius: 50%; background: rgba(10,14,20,0.22); border: 1.5px solid rgba(255,255,255,0.28); }
.touchui .stick::before { content: ""; position: absolute; inset: -${THUMB * 0.5}px; border-radius: 50%; }
.touchui .knob { position: absolute; left: 50%; top: 50%; width: ${THUMB * 0.9}px; height: ${THUMB * 0.9}px; margin: -${THUMB * 0.45}px; border-radius: 50%; background: rgba(255,255,255,0.28); border: 1.5px solid rgba(255,255,255,0.5); pointer-events: none; }
.touchui .chip { height: 32px; padding: 0 12px; border-radius: 16px; display: flex; align-items: center; background: rgba(10,14,20,0.45); border: 1px solid rgba(255,255,255,0.35); font-size: 10px; }
.touchui .chip.on { background: rgba(255,255,255,0.32); border-color: rgba(140,200,255,0.9); }
.touchui .strip { left: 50%; transform: translateX(-50%); top: calc(env(safe-area-inset-top) + 36px); display: flex; gap: 6px; }
.touchui .strip .key { position: static; width: 40px; height: 34px; border-radius: 8px; display: flex; align-items: center; justify-content: center; font-size: 14px; background: rgba(10,14,20,0.32); border: 1px solid rgba(255,255,255,0.3); }
.touchui .strip .key.down { background: rgba(255,255,255,0.32); }
.touchui.hidden > :not(.keep) { display: none; }
.touchui:not(.hidden) > .back { display: none; }
/* Mouse mode (a menu up): Back, Mode and Keyboard sit bottom left, clear of the game's menus
   (Deus Ex: its screens' tab bars and Exit are along the top). */
.touchui.hidden > .mode { top: auto !important; right: auto !important; left: calc(env(safe-area-inset-left) + ${THUMB * 0.25}px) !important; bottom: calc(env(safe-area-inset-bottom) + ${THUMB}px) !important; }
.touchui.hidden > .kbd { top: auto !important; right: auto !important; left: calc(env(safe-area-inset-left) + ${THUMB * 0.25}px) !important; bottom: calc(env(safe-area-inset-bottom) + ${THUMB * 1.7}px) !important; }
/* The soft keyboard's text field: focusable, not seen. 16px, or iOS zooms the page to it. */
.touchui-input { position: fixed; top: 0; left: 0; width: 1px; height: 1px; opacity: 0; font-size: 16px; border: 0; padding: 0; z-index: -1; }
`;

/** Where a control sits: `at` from its corner of the safe area. */
function place(el: HTMLElement, [corner, x, y]: TouchButton["at"]) {
  const h = corner[1] === "l" ? "left" : "right";
  const v = corner[0] === "t" ? "top" : "bottom";
  el.style[h] = `calc(env(safe-area-inset-${h}) + ${x * THUMB}px)`;
  el.style[v] = `calc(env(safe-area-inset-${v}) + ${y * THUMB}px)`;
}

/** The on-screen controls for a program, shown on the first touch on a touch device. */
export class TouchControls {
  private root = document.createElement("div");
  /** Keys held, counted (the stick and a button may hold the same key). */
  private held = new Map<string, number>();
  /** When each held action was pressed (performance.now()), for MIN_PRESS_MS. */
  private pressedAt = new Map<string, number>();
  private modeChip: HTMLElement | undefined;
  /** Mouse buttons the controls hold down. */
  private mouseHeld = new Set<0 | 1 | 2>();

  constructor(
    private layout: TouchLayout,
    private sink: TouchSink,
  ) {
    const param = new URLSearchParams(window.location.search).get("touchui");
    if (param === "0") return;
    const show = () => this.show();
    if (param === "1" || window.matchMedia("(pointer: coarse)").matches) show();
    else window.addEventListener("touchstart", show, { once: true, capture: true });
  }

  /** Play mode (controls, mouse-look) or Mouse mode (touch as a mouse). */
  get playing(): boolean {
    return this.root.isConnected && !this.root.classList.contains("hidden");
  }
  setPlaying(on: boolean) {
    if (!on) this.releaseAll();
    this.root.classList.toggle("hidden", !on);
    this.sink.touchLook = on && this.layout.look ? this.layout.look * lookSpeed() : undefined;
    if (this.modeChip) this.modeChip.textContent = on ? "Mode: Play" : "Mode: Mouse";
  }

  private show() {
    if (this.root.isConnected) return;
    const style = document.createElement("style");
    style.textContent = STYLE;
    document.head.appendChild(style);
    this.root.className = "touchui";
    if (this.layout.stick) this.addStick(this.layout.stick);
    for (const b of this.layout.buttons) this.addButton(b);
    if (this.layout.strip) this.addStrip(this.layout.strip);
    if (this.layout.back) {
      const back = this.chip("‹ Back", ["bl", 0.25, 0.3]);
      back.classList.add("keep", "back");
      this.press(back, () => {
        this.tap(this.layout.back!);
        this.setPlaying(true);
      });
    }
    this.modeChip = this.chip("", ["tr", 0.25, 0.3]);
    this.modeChip.classList.add("keep", "mode");
    this.press(this.modeChip, () => this.setPlaying(!this.playing));
    if (this.layout.keyboard) this.addKeyboard();
    document.body.appendChild(this.root);
    this.sink.secondFingerEscape = false;
    this.setPlaying(this.layout.start !== "mouse");
    // Whatever the controls hold is let go when the page can't see the fingers any more.
    window.addEventListener("blur", () => this.releaseAll());
    document.addEventListener("visibilitychange", () => document.hidden && this.releaseAll());
    // Look speed changed in the ⋯ menu.
    window.addEventListener("theseus-look-speed", () => this.playing && this.setPlaying(true));
    (globalThis as any).touchControls = this; // for tests
  }

  private chip(label: string, at: TouchButton["at"]): HTMLElement {
    const el = document.createElement("div");
    el.className = "chip";
    el.textContent = label;
    place(el, at);
    this.root.appendChild(el);
    return el;
  }

  /** `fn` on each press of `el` (a finger landing on it). */
  private press(el: HTMLElement, fn: () => void) {
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      e.stopPropagation();
      fn();
    });
  }

  private addButton(b: TouchButton) {
    const el = document.createElement("div");
    el.className = `btn${b.big ? " big" : ""}${b.label.length > 7 ? " long" : ""}`;
    el.textContent = b.label;
    place(el, b.at);
    this.root.appendChild(el);
    let finger: number | undefined;
    let at: [number, number] = [0, 0];
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      el.setPointerCapture(e.pointerId);
      if (b.toggle) {
        const on = !el.classList.contains("on");
        el.classList.toggle("on", on);
        this.act(b.action, on);
      } else if (b.opens) {
        // A menu opens: Mouse mode, so taps reach it (first: switching lets go of what is held).
        this.setPlaying(false);
        this.act(b.action, true);
        this.act(b.action, false);
      } else {
        el.classList.add("down");
        this.act(b.action, true);
        [finger, at] = [e.pointerId, [e.clientX, e.clientY]];
      }
    });
    if (b.aim) {
      el.addEventListener("pointermove", (e) => {
        if (e.pointerId !== finger || this.sink.touchLook === undefined) return;
        this.sink.look(e.clientX - at[0], e.clientY - at[1]);
        at = [e.clientX, e.clientY];
      });
    }
    const up = () => {
      finger = undefined;
      if (!el.classList.contains("down")) return;
      el.classList.remove("down");
      this.act(b.action, false);
    };
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
    el.addEventListener("lostpointercapture", up);
  }

  private addStrip(keys: NonNullable<TouchLayout["strip"]>) {
    const row = document.createElement("div");
    row.className = "strip";
    for (const k of keys) {
      const el = document.createElement("div");
      el.className = "key";
      el.textContent = k.label;
      el.addEventListener("pointerdown", (e) => {
        e.preventDefault();
        el.classList.add("down");
        this.act({ key: k.key }, true);
        this.act({ key: k.key }, false);
        setTimeout(() => el.classList.remove("down"), 120);
      });
      row.appendChild(el);
    }
    this.root.appendChild(row);
  }

  private addStick(stick: NonNullable<TouchLayout["stick"]>) {
    const base = document.createElement("div");
    base.className = "stick";
    const knob = document.createElement("div");
    knob.className = "knob";
    base.appendChild(knob);
    place(base, ["bl", 1.6, 1.6]);
    this.root.appendChild(base);
    const radius = THUMB * 1.1;
    let finger: number | undefined;
    let pressed = new Set<string>();
    const set = (keys: Set<string>) => {
      for (const k of pressed) if (!keys.has(k)) this.hold(k, false);
      for (const k of keys) if (!pressed.has(k)) this.hold(k, true);
      pressed = keys;
    };
    const move = (e: PointerEvent) => {
      const r = base.getBoundingClientRect();
      let [x, y] = [(e.clientX - r.left - r.width / 2) / radius, (e.clientY - r.top - r.height / 2) / radius];
      const m = Math.hypot(x, y);
      if (m > 1) [x, y] = [x / m, y / m];
      knob.style.transform = `translate(${x * radius}px, ${y * radius}px)`;
      // Past the dead zone, the keys for each direction the stick leans in (diagonals too).
      const keys = new Set<string>();
      const lean = 0.35;
      const [fwd, back, left, right] = stick.keys;
      if (y < -lean) keys.add(fwd);
      if (y > lean) keys.add(back);
      if (x < -lean) keys.add(left);
      if (x > lean) keys.add(right);
      if (keys.size && stick.walkKey && Math.min(m, 1) < (stick.walk ?? 0)) keys.add(stick.walkKey);
      set(keys);
    };
    base.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      if (finger !== undefined) return;
      finger = e.pointerId;
      base.setPointerCapture(e.pointerId);
      move(e);
    });
    base.addEventListener("pointermove", (e) => {
      if (e.pointerId === finger) move(e);
    });
    const up = (e: PointerEvent) => {
      if (e.pointerId !== finger) return;
      finger = undefined;
      knob.style.transform = "";
      set(new Set());
    };
    base.addEventListener("pointerup", up);
    base.addEventListener("pointercancel", up);
    base.addEventListener("lostpointercapture", up);
    this.releaseStick = () => {
      finger = undefined;
      knob.style.transform = "";
      pressed = new Set();
    };
  }
  private releaseStick = () => {};

  /** The soft keyboard: a chip that focuses a hidden text field (iOS shows its keyboard only for
   * a field focused from a tap: `click`, not pointerdown), whose input becomes the program's
   * keys. Soft keyboards' keydown events may carry no `code`, so text is taken from beforeinput
   * (characters, deletions, line breaks); the field's own key events don't reach the page's
   * keyboard handler (host.ts listenKeys), which would send them twice. */
  private addKeyboard() {
    const chip = this.chip("Keyboard", ["tr", 2.4, 0.3]);
    chip.classList.add("keep", "kbd");
    const input = document.createElement("input");
    Object.assign(input, { type: "text", className: "touchui-input", autocomplete: "off", spellcheck: false, enterKeyHint: "done" });
    input.setAttribute("autocorrect", "off");
    input.setAttribute("autocapitalize", "off");
    input.setAttribute("aria-label", "Keyboard input for the game");
    // A character always in the field, so Backspace has something to delete (and fires).
    const SENTINEL = " ";
    const reset = () => {
      input.value = SENTINEL;
      input.setSelectionRange(1, 1);
    };
    chip.addEventListener("pointerdown", (e) => {
      e.preventDefault(); // (Keeps the field's focus: pointerdown elsewhere would blur it.)
      e.stopPropagation();
    });
    chip.addEventListener("click", () => {
      if (document.activeElement === input) return input.blur();
      reset();
      input.focus();
    });
    input.addEventListener("focus", () => chip.classList.add("on"));
    input.addEventListener("blur", () => chip.classList.remove("on"));
    for (const type of ["keydown", "keyup"]) {
      input.addEventListener(type, (ev) => {
        const e = ev as KeyboardEvent;
        e.stopPropagation();
        // Keys that make no text go straight through (a hardware keyboard, or the soft keyboard's
        // Return); text comes from beforeinput.
        const special = SPECIAL_KEYS[e.key];
        if (!special) return;
        e.preventDefault();
        if (e.type === "keydown") this.typeKey(special, false);
        // Return or Escape ends the entry (a name, a code): the soft keyboard goes away.
        if (e.key === "Escape" || e.key === "Enter") input.blur();
      });
    }
    input.addEventListener("beforeinput", (e) => {
      e.preventDefault();
      if (e.inputType === "deleteContentBackward") this.typeKey("Backspace", false);
      else if (e.inputType === "insertLineBreak" || e.inputType === "insertParagraph") {
        this.typeKey("Enter", false);
        input.blur();
      }
      else if (e.data) for (const ch of e.data) this.typeChar(ch);
      reset();
    });
    // (Should a browser ignore preventDefault on beforeinput (composition), text arrives here.)
    input.addEventListener("input", () => {
      const text = input.value.slice(SENTINEL.length);
      if (text) for (const ch of text) this.typeChar(ch);
      reset();
    });
    document.body.appendChild(input);
    (globalThis as any).touchKeyboard = input; // for tests
  }

  /** Typed keys, in order, each step after the last (shift, key down, key up). */
  private typing: Promise<void> = Promise.resolve();
  private typeKey(code: string, shift: boolean) {
    const step = (fn: () => void, ms: number) =>
      (this.typing = this.typing.then(() => new Promise((ok) => setTimeout(() => (fn(), ok()), ms))));
    if (shift) step(() => this.sink.key("ShiftLeft", true), 0);
    step(() => this.sink.key(code, true), 10);
    step(() => this.sink.key(code, false), 20);
    if (shift) step(() => this.sink.key("ShiftLeft", false), 10);
  }
  private typeChar(ch: string) {
    const k = charKey(ch);
    if (k) this.typeKey(k[0], k[1]);
  }

  private act(action: PadAction, down: boolean) {
    const id = "key" in action ? action.key : "mouse" in action ? `mouse${action.mouse}` : "";
    if (!down && id) {
      // At least MIN_PRESS_MS down, so the program sees the press.
      const held = performance.now() - (this.pressedAt.get(id) ?? 0);
      if (held < MIN_PRESS_MS) {
        setTimeout(() => this.act(action, false), MIN_PRESS_MS - held);
        return;
      }
    }
    if (down && id) this.pressedAt.set(id, performance.now());
    if ("key" in action) this.hold(action.key, down);
    else if ("mouse" in action) {
      if (down) this.mouseHeld.add(action.mouse);
      else this.mouseHeld.delete(action.mouse);
      this.sink.mouse(action.mouse, down);
    } else if ("wheel" in action) {
      if (down) this.sink.wheel(action.wheel);
    }
  }

  /** A key held by the controls; only the first press and last release reach the program. */
  private hold(code: string, down: boolean) {
    const n = (this.held.get(code) ?? 0) + (down ? 1 : -1);
    if (n > 0) this.held.set(code, n);
    else this.held.delete(code);
    if (n === (down ? 1 : 0)) this.sink.key(code, down);
  }

  /** A key pressed and released. */
  private tap(code: string) {
    this.sink.key(code, true);
    setTimeout(() => this.sink.key(code, false), 40);
  }

  private releaseAll() {
    for (const code of this.held.keys()) this.sink.key(code, false);
    this.held.clear();
    this.releaseStick();
    for (const button of this.mouseHeld) this.sink.mouse(button, false);
    this.mouseHeld.clear();
    for (const el of this.root.querySelectorAll(".btn.down, .btn.on")) el.classList.remove("down", "on");
  }
}

/** Keys (KeyboardEvent.key) the soft keyboard's field passes on as they are. */
const SPECIAL_KEYS: Record<string, string> = {
  Enter: "Enter", Escape: "Escape", Tab: "Tab", ArrowUp: "ArrowUp", ArrowDown: "ArrowDown",
  ArrowLeft: "ArrowLeft", ArrowRight: "ArrowRight", Home: "Home", End: "End", Delete: "Delete",
};

/** A character as a key on a US keyboard (KeyboardEvent.code) and whether Shift is held: the
 * program makes characters from keys and the Shift state (user32 char_for_key). */
const UNSHIFTED = "`1234567890-=[]\;',./";
const SHIFTED = "~!@#$%^&*()_+{}|:\"<>?";
const CODES = ["Backquote", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Digit0",
  "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Comma", "Period", "Slash"];
export function charKey(ch: string): [string, boolean] | undefined {
  if (/^[a-z]$/.test(ch)) return [`Key${ch.toUpperCase()}`, false];
  if (/^[A-Z]$/.test(ch)) return [`Key${ch}`, true];
  if (ch === " ") return ["Space", false];
  if (ch === "\n") return ["Enter", false];
  // (Typographic quotes and dashes iOS substitutes, as their plain forms.)
  const plain = ({ "‘": "'", "’": "'", "“": '"', "”": '"', "–": "-", "—": "-" } as Record<string, string>)[ch] ?? ch;
  let i = UNSHIFTED.indexOf(plain);
  if (i >= 0) return [CODES[i]!, false];
  i = SHIFTED.indexOf(plain);
  if (i >= 0) return [CODES[i]!, true];
  return undefined;
}

/** The Look speed slider for the page's menu (menu.ts), for a program whose layout looks. */
export function lookSetting(program: string): HTMLElement | undefined {
  if (!LAYOUTS[program]?.look) return undefined;
  const wrap = document.createElement("label");
  wrap.className = "setting";
  const name = document.createElement("span");
  const slider = document.createElement("input");
  Object.assign(slider, { type: "range", min: "0", max: String(LOOK_STEPS.length - 1), step: "1" });
  const nearest = (v: number) => LOOK_STEPS.reduce((b, s, i) => (Math.abs(s - v) < Math.abs(LOOK_STEPS[b]! - v) ? i : b), 0);
  slider.value = String(nearest(lookSpeed()));
  const label = () => (name.textContent = `Touch look speed: ${LOOK_STEPS[Number(slider.value)]}×`);
  label();
  slider.addEventListener("input", () => {
    label();
    try {
      localStorage.setItem(LOOK_KEY, String(LOOK_STEPS[Number(slider.value)]));
    } catch {}
    window.dispatchEvent(new Event("theseus-look-speed"));
  });
  wrap.append(name, slider);
  return wrap;
}

/** The layout for a program (?exe=), if it has one. */
export function touchLayoutFor(program: string): TouchLayout | undefined {
  return LAYOUTS[program];
}
