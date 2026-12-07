// Opt-in remote control (?remote), for testing on a device that can't be driven from the
// development machine (an iPad): the page asks the server that serves it for commands (the dev
// server's /__remote endpoints), feeds them to the program as this device's own input would be,
// and posts back what they return (a screenshot, statistics). Commands act on the program only,
// in its frame's pixels (the game's: screen.ts). Nothing happens without the parameter, and a
// server without the endpoints just answers the polls with errors, which are ignored.

import { frameBox } from "./screen.js";
import { framesShown, pressHeld } from "./frames.js";
import { readGuest, readWords } from "./guestmem.js";

/** Hold a press for `ms` and two frames shown (frames.ts): the program sees it at any frame rate. */
const held = (ms: number) => pressHeld(framesShown(), performance.now(), ms);

/** What the remote control needs from the page (host.ts). */
export interface RemoteHost {
  messageQueue: {
    cursorTo(x: number, y: number, home?: boolean): void;
    mouse(button: 0 | 1 | 2, down: boolean): void;
    key(code: string, down: boolean): void;
    wheel(notches: number): void;
    /** Relative mouse motion, as under pointer lock (mouse-look). */
    motion(dx: number, dy: number): void;
  };
  /** The next frame the program shows, as an image. */
  capture(): Promise<Shot>;
  /** The program's window (its canvas), for touches. */
  window_?: HTMLCanvasElement;
}

/** A finger going down, moving or lifting (the game's pixels), `ms` after the previous step.
 * `page`: at page point (x, y) instead (CSS px), on whatever is there: the on-screen controls
 * (touchui.ts), which sit over the game. */
type Touch = { type: "down" | "move" | "up"; id: number; x: number; y: number; ms?: number; page?: boolean };

export interface Shot {
  url: string;
  width: number;
  height: number;
}

type Command = { id: number } & (
  | { op: "move"; x: number; y: number }
  | { op: "click"; x: number; y: number; button?: 0 | 2 }
  | { op: "drag"; from: [number, number]; to: [number, number]; ms?: number }
  | { op: "key"; code: string; ms?: number; mods?: string[] }
  | { op: "wheel"; notches: number }
  | { op: "touch"; steps: Touch[] }
  | { op: "shot" }
  | { op: "stats" }
  | { op: "coverage" }
  | { op: "failures" }
  | { op: "audiotap"; from?: number; max?: number }
  | { op: "reload"; search?: string }
  // A route played as the program's own input (tools/bots/webnav.py): keys and buttons held
  // across ops, mouse-look motion, waits in the page (a batch of ops plays with page timing,
  // not the poll's), frames shown since `mark`, guest memory and the harness words.
  | { op: "keydown"; code: string }
  | { op: "keyup"; code: string }
  | { op: "mouse"; button?: 0 | 2; down: boolean }
  | { op: "look"; dx: number; dy: number }
  | { op: "wait"; ms: number }
  | { op: "mark" }
  | { op: "frames"; n: number; max_ms?: number }
  | { op: "mem"; addr: number; len: number }
  | { op: "words" }
);

const POLL_MS = 400;
/** How long a press lasts: more than a frame at the 60 fps cap, so the program sees it. */
const PRESS_MS = 80;

const sleep = (ms: number) => new Promise((ok) => setTimeout(ok, ms));

export class Remote {
  /** Frames shown at the last `mark` op. */
  private mark = 0;

  constructor(
    private readonly host: RemoteHost,
    private readonly base: string,
  ) {
    void this.poll();
  }

  private async poll(): Promise<never> {
    for (;;) {
      try {
        // Which program this page runs: with several tabs open, each takes only its own commands
        // (or ?remote=<name>'s, to tell apart pages running the same program).
        const params = new URLSearchParams(location.search);
        const exe = params.get("remote") || (params.get("exe") ?? "");
        const reply = await fetch(`${this.base}/next?exe=${encodeURIComponent(exe)}`, { cache: "no-store" });
        const commands: Command[] = reply.ok ? await reply.json() : [];
        for (const command of commands) await this.run(command);
      } catch {
        // The server restarted or the network dropped: try again at the next poll.
      }
      await sleep(POLL_MS);
    }
  }

  private async run(command: Command): Promise<void> {
    let ok = true;
    let data: unknown;
    try {
      data = await this.exec(command);
    } catch (e) {
      [ok, data] = [false, String(e)];
    }
    const body = JSON.stringify({ id: command.id, op: command.op, ok, data });
    await fetch(`${this.base}/result`, { method: "POST", body }).catch(() => {});
    if (command.op === "reload") {
      location.search = command.search ?? location.search;
    }
  }

  private async exec(c: Command): Promise<unknown> {
    const q = this.host.messageQueue;
    switch (c.op) {
      case "move":
        q.cursorTo(c.x, c.y);
        return;
      case "click": {
        const button = c.button ?? 0;
        q.cursorTo(c.x, c.y);
        await held(PRESS_MS);
        q.mouse(button, true);
        await held(PRESS_MS);
        q.mouse(button, false);
        return;
      }
      case "drag": {
        const steps = 10;
        q.cursorTo(...c.from);
        await sleep(PRESS_MS);
        q.mouse(0, true);
        for (let i = 1; i <= steps; i++) {
          await sleep((c.ms ?? 500) / steps);
          const t = i / steps;
          q.cursorTo(c.from[0] + (c.to[0] - c.from[0]) * t, c.from[1] + (c.to[1] - c.from[1]) * t, false);
        }
        await sleep(PRESS_MS);
        q.mouse(0, false);
        return;
      }
      case "key": {
        // Modifiers (ControlLeft, ShiftLeft...) held around the key: a chord like Ctrl+1.
        const mods = c.mods ?? [];
        for (const m of mods) q.key(m, true);
        if (mods.length) await sleep(PRESS_MS);
        q.key(c.code, true);
        await held(c.ms ?? PRESS_MS);
        q.key(c.code, false);
        for (const m of [...mods].reverse()) q.key(m, false);
        return;
      }
      case "wheel":
        q.wheel(c.notches);
        return;
      case "touch": {
        // As the fingers' pointer events, through the page's own touch handling (host.ts).
        const canvas = this.host.window_;
        if (!canvas) throw new Error("no window yet");
        const down = new Set<number>();
        const onPage = new Map<number, Element>();
        for (const t of c.steps) {
          await sleep(t.ms ?? 0);
          // The game's pixel (t.x, t.y) on the page: the frame is letterboxed in its canvas.
          const box = frameBox(canvas);
          const type = { down: "pointerdown", move: "pointermove", up: "pointerup" }[t.type];
          if (t.type === "down") down.add(t.id);
          const [clientX, clientY] = t.page ? [t.x, t.y] : [box.left + (t.x + 0.5) * box.scale, box.top + (t.y + 0.5) * box.scale];
          // (A finger on a control stays on it, as with pointer capture.)
          if (t.page && t.type === "down") onPage.set(t.id, document.elementFromPoint(clientX, clientY) ?? canvas);
          const target = (t.page && onPage.get(t.id)) || canvas;
          target.dispatchEvent(
            new PointerEvent(type, {
              pointerId: 100 + t.id,
              pointerType: "touch",
              isPrimary: t.id === Math.min(...down),
              clientX,
              clientY,
              buttons: t.type === "up" ? 0 : 1,
              bubbles: true,
            }),
          );
          if (t.type === "up") down.delete(t.id);
        }
        return;
      }
      case "shot":
        return await Promise.race([
          this.host.capture(),
          sleep(5000).then(() => Promise.reject(new Error("no frame within 5 s"))),
        ]);
      case "stats": {
        const g = globalThis as any;
        return {
          url: location.href,
          visibility: document.visibilityState,
          viewport: [innerWidth, innerHeight],
          files: g.fileStats,
          audio: g.audioStats,
          frames: g.renderStats,
          wasmMB: g.theseusMemoryMB?.(),
          failures: g.theseusFailures?.length,
        };
      }
      // Test runs (testrun.ts): a coverage build's blocks run so far (null in other builds), and
      // the program's failures.
      case "coverage":
        return (globalThis as any).theseusCoverage?.() ?? null;
      case "failures":
        return (globalThis as any).theseusFailures ?? [];
      // ?audiotap: the page's own audio output from block `from` (at most `max` blocks of 8192
      // frames: a result stays under the server's 16 MB), to check what a device actually played.
      case "audiotap": {
        const tap = (globalThis as any).__audioTap;
        if (!tap) return null;
        const max = c.max ?? 200;
        const part = tap(c.from ?? 0, max);
        return { ...part, more: part.blocks === max };
      }
      case "reload":
        return; // after the result is posted (run)
      case "keydown":
      case "keyup":
        q.key(c.code, c.op === "keydown");
        return;
      case "mouse":
        q.mouse(c.button ?? 0, c.down);
        return;
      case "look":
        q.motion(c.dx, c.dy);
        return;
      case "wait":
        await sleep(c.ms);
        return;
      case "mark":
        this.mark = framesShown();
        return this.mark;
      case "frames": {
        // Frames shown since the mark (at most max_ms of waiting): what a native bot step counts.
        const end = performance.now() + (c.max_ms ?? 10000);
        while (framesShown() < this.mark + c.n && performance.now() < end) await sleep(10);
        return framesShown() - this.mark;
      }
      case "mem":
        return readGuest(globalThis, c.addr, c.len);
      case "words":
        return readWords(globalThis);
    }
  }
}
