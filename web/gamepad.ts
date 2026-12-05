// Gamepads (the Gamepad API, polled each animation frame) mapped onto a program's existing
// keyboard and mouse input. Each program's layout is one table below (LAYOUTS); "default"
// applies to programs without their own.
//
// Buttons use the standard mapping's indices (an Xbox pad's names; PlayStation in brackets):
//   0 A [cross]  1 B [circle]  2 X [square]  3 Y [triangle]  4 LB  5 RB  6 LT  7 RT
//   8 Back/View [share]  9 Start/Menu [options]  10 left stick press  11 right stick press
//   12-15 d-pad up, down, left, right   16 home/guide
// Axes: 0/1 left stick x/y, 2/3 right stick x/y (y is positive downward).

import { HOSTED, SHIP_UT } from "./config.js";

/** What a button does while held (key, mouse button) or each time it is pressed (wheel). */
export type PadAction =
  | { key: string } // KeyboardEvent.code (see keys.ts), held while the button is
  | { mouse: 0 | 1 | 2 } // MouseEvent.button: 0 left, 1 middle, 2 right; held while the button is
  | { wheel: 1 | -1 } // one wheel notch per press: 1 away from the user ("up"), -1 toward
  | { nudge: [number, number] }; // the cursor moves this many pixels a frame while held

export interface PadLayout {
  buttons: Partial<Record<number, PadAction>>;
  /** The left stick as four keys (up, down, left, right), pressed past half-way. */
  move?: [string, string, string, string];
  /** The right stick as mouse motion: pixels a second at full tilt (it grows with the square
   * of the tilt, for fine aim near the center). */
  look?: number;
}

export const LAYOUTS: Record<string, PadLayout> = {
  // Deus Ex: its default bindings (System/User.ini, [Extension.InputExt]). The game can't be
  // told apart in menus and in play at this level, so A clicks in menus and, like RT, fires in
  // play.
  ...(HOSTED ? {} : { dxp_prog: {
    move: ["KeyW", "KeyS", "KeyA", "KeyD"], // MoveForward, MoveBackward, StrafeLeft, StrafeRight
    look: 900,
    buttons: {
      0: { mouse: 0 }, // A: left button (menus: click; play: ParseLeftClick|Fire)
      1: { key: "Space" }, // B: Jump
      2: { mouse: 2 }, // X: right button (ParseRightClick: use, pick up, open, talk)
      3: { key: "F1" }, // Y: ShowInventoryWindow
      4: { wheel: 1 }, // LB: PrevBeltItem (MouseWheelUp)
      5: { wheel: -1 }, // RB: NextBeltItem (MouseWheelDown)
      6: { key: "Semicolon" }, // LT: ReloadWeapon
      7: { mouse: 0 }, // RT: left button (Fire)
      8: { key: "F2" }, // Back: ShowGoalsWindow
      9: { key: "Escape" }, // Start: ShowMainMenu; closes menus
      10: { key: "KeyX" }, // left stick press: Duck, held
      11: { key: "BracketLeft" }, // right stick press: ToggleScope
      12: { nudge: [0, -2] }, // d-pad: move the cursor 2 pixels a frame (the game doesn't
      13: { nudge: [0, 2] }, //   accelerate steps that small): fine pointing in menus
      14: { nudge: [-2, 0] },
      15: { nudge: [2, 0] },
    },
  } }),
  // Unreal Tournament: its default bindings (System/User.ini, [Engine.Input]: the arrows move
  // and strafe, the mouse wheel switches weapons). As for Deus Ex, A clicks in menus and fires
  // in play.
  ...(SHIP_UT ? { utp_prog: {
    move: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"], // MoveForward/Backward, Strafe
    look: 900,
    buttons: {
      0: { mouse: 0 }, // A: left button (menus: click; play: Fire)
      1: { key: "Space" }, // B: Jump
      2: { mouse: 2 }, // X: right button (AltFire)
      3: { key: "F1" }, // Y: ShowScores
      4: { wheel: 1 }, // LB: PrevWeapon
      5: { wheel: -1 }, // RB: NextWeapon
      6: { mouse: 2 }, // LT: AltFire
      7: { mouse: 0 }, // RT: Fire
      8: { key: "F1" }, // Back: ShowScores
      9: { key: "Escape" }, // Start: ShowMenu; closes menus
      10: { key: "KeyC" }, // left stick press: Duck, held
      12: { nudge: [0, -2] }, // d-pad: fine cursor steps in menus
      13: { nudge: [0, 2] },
      14: { nudge: [-2, 0] },
      15: { nudge: [2, 0] },
    },
  } } : {}),
  default: {
    move: ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"],
    look: 900,
    buttons: {
      0: { mouse: 0 },
      1: { key: "Escape" },
      2: { key: "Space" },
      3: { key: "Enter" },
      6: { mouse: 2 },
      7: { mouse: 0 },
      9: { key: "Escape" },
      12: { nudge: [0, -2] },
      13: { nudge: [0, 2] },
      14: { nudge: [-2, 0] },
      15: { nudge: [2, 0] },
    },
  },
};

/** How a pad's input reaches the program: the page's message queue. */
export interface PadSink {
  key(code: string, down: boolean): void;
  mouse(button: 0 | 1 | 2, down: boolean): void;
  wheel(notches: number): void;
  motion(dx: number, dy: number): void;
}

const DEAD_ZONE = 0.2;
const PRESSED = 0.5; // a trigger or stick counts as pressed past this
const RELEASED = 0.4; // ... and released below this

/** Polls the gamepads each animation frame while one is connected. */
export class Gamepads {
  /** What each pad action holds, by a name ("key KeyW", "mouse 0"), counted across pads and
   * buttons: two buttons may hold the same key. */
  private held = new Map<string, number>();
  /** Per pad: which buttons and stick directions are pressed. */
  private pressed = new Map<number, Set<string>>();
  /** Fractional motion carried to the next frame. */
  private carry: [number, number] = [0, 0];
  private last = 0;
  private running = false;

  constructor(
    private layout: PadLayout,
    private sink: PadSink,
  ) {
    if (!("getGamepads" in navigator)) return;
    window.addEventListener("gamepadconnected", () => this.start());
    window.addEventListener("gamepaddisconnected", (e) => this.release((e as GamepadEvent).gamepad.index));
    // Whatever a pad holds is let go when the page can't see the pad any more.
    window.addEventListener("blur", () => this.releaseAll());
    document.addEventListener("visibilitychange", () => document.hidden && this.releaseAll());
    // A pad may already be connected (pages only see one after a button press).
    if (navigator.getGamepads().some((p) => p)) this.start();
  }

  private start() {
    if (this.running) return;
    this.running = true;
    this.last = performance.now();
    const frame = (now: number) => {
      const pads = navigator.getGamepads().filter((p): p is Gamepad => !!p && p.connected);
      if (!pads.length) {
        this.running = false;
        this.releaseAll();
        return;
      }
      const dt = Math.min((now - this.last) / 1000, 0.1);
      this.last = now;
      for (const pad of pads) this.poll(pad, dt);
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  }

  private poll(pad: Gamepad, dt: number) {
    const was = this.pressed.get(pad.index) ?? new Set<string>();
    const now = new Set<string>();
    const on = (name: string, value: number) => {
      if (value >= PRESSED || (was.has(name) && value >= RELEASED)) now.add(name);
    };
    pad.buttons.forEach((b, i) => on(`b${i}`, b.pressed ? Math.max(b.value, PRESSED) : b.value));
    const [lx = 0, ly = 0, rx = 0, ry = 0] = pad.axes;
    if (this.layout.move) {
      on("up", -ly);
      on("down", ly);
      on("left", -lx);
      on("right", lx);
    }
    this.pressed.set(pad.index, now);

    let [mx, my] = [0, 0];
    for (const name of new Set([...was, ...now])) {
      const action = this.action(name);
      if (!action) continue;
      const down = now.has(name);
      if ("nudge" in action) {
        if (down) [mx, my] = [mx + action.nudge[0], my + action.nudge[1]];
      } else if (down !== was.has(name)) {
        this.act(action, down);
      }
    }

    // The right stick: motion growing with the square of the tilt past the dead zone.
    const tilt = Math.hypot(rx, ry);
    if (this.layout.look && tilt > DEAD_ZONE) {
      const speed = (this.layout.look * ((Math.min(tilt, 1) - DEAD_ZONE) / (1 - DEAD_ZONE)) ** 2) / tilt;
      [mx, my] = [mx + rx * speed * dt, my + ry * speed * dt];
    }
    mx += this.carry[0];
    my += this.carry[1];
    const [ix, iy] = [Math.trunc(mx), Math.trunc(my)];
    this.carry = [mx - ix, my - iy];
    if (ix || iy) this.sink.motion(ix, iy);
  }

  private action(name: string): PadAction | undefined {
    const move = this.layout.move;
    const dir = ["up", "down", "left", "right"].indexOf(name);
    if (dir >= 0) return move && { key: move[dir]! };
    return this.layout.buttons[Number(name.slice(1))];
  }

  private act(action: PadAction, down: boolean) {
    if ("wheel" in action) {
      if (down) this.sink.wheel(action.wheel);
      return;
    }
    if ("nudge" in action) return;
    const name = "key" in action ? `key ${action.key}` : `mouse ${action.mouse}`;
    const count = (this.held.get(name) ?? 0) + (down ? 1 : -1);
    if (count > 0) this.held.set(name, count);
    else this.held.delete(name);
    // Only the first press and the last release reach the program.
    if (count !== (down ? 1 : 0)) return;
    if ("key" in action) this.sink.key(action.key, down);
    else this.sink.mouse(action.mouse, down);
  }

  private release(index: number) {
    const was = this.pressed.get(index);
    this.pressed.delete(index);
    for (const name of was ?? []) {
      const action = this.action(name);
      if (action) this.act(action, false);
    }
  }

  private releaseAll() {
    for (const index of [...this.pressed.keys()]) this.release(index);
    this.carry = [0, 0];
  }
}

/** The layout for a program (?exe=), or the default one. */
export function layoutFor(program: string): PadLayout {
  return LAYOUTS[program] ?? LAYOUTS.default!;
}
