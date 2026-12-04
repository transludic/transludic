// On-screen controls for touch-only devices (an iPad without keyboard, trackpad or gamepad):
// a thumb stick and a few buttons over the game, mapped onto its keyboard and mouse input as
// one layout per program (LAYOUTS). Touches outside the controls reach the game's canvas
// (host.ts: a drag looks or moves the cursor, a tap clicks), so a program without a layout
// (an RTS, say, where taps are clicks) shows nothing.
//
// The page can't tell when the game shows a menu, so the controls hide themselves when one of
// their buttons opens one (`opens`: the inventory, the main menu), leaving a Back button and a
// small toggle; the toggle shows or hides them by hand (for menus the game opens by itself).

import type { PadAction, PadSink } from "./gamepad.js";

/** Where the controls' input goes: the program's keys and mouse buttons, as for a gamepad. While
 * the controls show, a second finger on the game doesn't send Escape (host.ts): a thumb that
 * misses the stick would open the menu, and Menu and Back do that. */
export interface TouchSink extends PadSink {
  secondFingerEscape: boolean;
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
  /** Pressing it opens a menu: the controls hide until Back or the toggle. */
  opens?: boolean;
  /** Bigger: the main action under the right thumb. */
  big?: boolean;
}

export interface TouchLayout {
  /** The left thumb's stick, as four keys (forward, back, left, right), pressed past a dead
   * zone. Within `walk` of the center the `walkKey` is held as well (a slower gait). */
  stick?: { keys: [string, string, string, string]; walkKey?: string; walk?: number };
  buttons: TouchButton[];
  /** Back, shown while a menu one of the buttons opened is up: the key that closes it. */
  back?: string;
}

export const LAYOUTS: Record<string, TouchLayout> = {
  // Deus Ex, its default bindings (User.ini). The right thumb looks by dragging on the game
  // and fires (left click) by tapping it; menus are tapped directly.
  dxp_prog: {
    stick: { keys: ["KeyW", "KeyS", "KeyA", "KeyD"], walkKey: "ShiftLeft", walk: 0.6 },
    back: "Escape",
    buttons: [
      { label: "Use", action: { mouse: 2 }, at: ["br", 1.1, 1.3], big: true }, // ParseRightClick
      { label: "Jump", action: { key: "Space" }, at: ["br", 2.5, 0.75] },
      { label: "Crouch", action: { key: "KeyX" }, at: ["br", 0.75, 2.75], toggle: true }, // Duck
      { label: "Reload", action: { key: "Semicolon" }, at: ["br", 2.35, 2.2] },
      { label: "‹ Item", action: { wheel: 1 }, at: ["bl", 0.75, 3.35] }, // PrevBeltItem
      { label: "Item ›", action: { wheel: -1 }, at: ["bl", 1.95, 3.35] }, // NextBeltItem
      { label: "Inventory", action: { key: "F1" }, at: ["tr", 0.75, 1.75], opens: true },
      { label: "Goals", action: { key: "F2" }, at: ["tr", 0.75, 2.95], opens: true },
      { label: "Menu", action: { key: "Escape" }, at: ["tl", 0.75, 0.75], opens: true },
    ],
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
.touchui .chip { height: 28px; padding: 0 12px; border-radius: 14px; display: flex; align-items: center; background: rgba(10,14,20,0.4); border: 1px solid rgba(255,255,255,0.35); font-size: 10px; }
.touchui.hidden > :not(.keep) { display: none; }
.touchui:not(.hidden) > .back { display: none; }
/* With the controls hidden (a menu up), Back and the toggle sit bottom left, clear of the game's
   menus (Deus Ex: its screens' tab bars and Exit are along the top). */
.touchui.hidden > .toggle { top: auto !important; right: auto !important; left: calc(env(safe-area-inset-left) + ${THUMB * 0.25}px) !important; bottom: calc(env(safe-area-inset-bottom) + ${THUMB}px) !important; }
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

  private show() {
    if (this.root.isConnected) return;
    const style = document.createElement("style");
    style.textContent = STYLE;
    document.head.appendChild(style);
    this.root.className = "touchui";
    if (this.layout.stick) this.addStick(this.layout.stick);
    for (const b of this.layout.buttons) this.addButton(b);
    if (this.layout.back) {
      const back = this.chip("‹ Back", ["bl", 0.25, 0.3]);
      back.classList.add("keep", "back");
      this.press(back, () => {
        this.tap(this.layout.back!);
        this.root.classList.remove("hidden");
      });
    }
    const toggle = this.chip("Controls", ["tr", 0.25, 0.3]);
    toggle.classList.add("keep", "toggle");
    this.press(toggle, () => this.root.classList.toggle("hidden"));
    document.body.appendChild(this.root);
    this.sink.secondFingerEscape = false;
    // Whatever the controls hold is let go when the page can't see the fingers any more.
    window.addEventListener("blur", () => this.releaseAll());
    document.addEventListener("visibilitychange", () => document.hidden && this.releaseAll());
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
    el.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      el.setPointerCapture(e.pointerId);
      if (b.toggle) {
        const on = !el.classList.contains("on");
        el.classList.toggle("on", on);
        this.act(b.action, on);
      } else if (b.opens) {
        // A menu opens: the controls hide, so taps reach it.
        this.act(b.action, true);
        setTimeout(() => this.act(b.action, false), 40);
        this.root.classList.add("hidden");
      } else {
        el.classList.add("down");
        this.act(b.action, true);
      }
    });
    const up = () => {
      if (!el.classList.contains("down")) return;
      el.classList.remove("down");
      this.act(b.action, false);
    };
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
    el.addEventListener("lostpointercapture", up);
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
  }

  private act(action: PadAction, down: boolean) {
    if ("key" in action) this.hold(action.key, down);
    else if ("mouse" in action) this.sink.mouse(action.mouse, down);
    else if ("wheel" in action) {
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
    for (const el of this.root.querySelectorAll(".btn.down, .btn.on")) el.classList.remove("down", "on");
  }
}

/** The layout for a program (?exe=), if it has one. */
export function touchLayoutFor(program: string): TouchLayout | undefined {
  return LAYOUTS[program];
}
