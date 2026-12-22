// The page's running time (deusex-web issue 2619). A page-side wait that decides something for good
// (WebGPU draws or not, a lost device comes back or not, the program Resets or not) counts only the
// time the page was visible, the program not paused (lifecycle.ts), and not frozen. (Under ?nopause a
// hidden page's program runs on; its hidden time still doesn't count.) A frozen page (its
// browser process suspended, a throttled tab, a main thread blocked for a while) finds
// performance.now() jumped when it wakes, and its due timers fire at once, so a wall-clock timeout
// wins the race against whatever it waited for: a 357 s freeze as the page waited for WebGPU's
// read-back, then "no read-back in 5000 ms", and WebGL for the session.
//
// The wait checks every STEP_MS, and each check counts at most STEP_MS of the time since the last,
// so a jump counts as one step. That step counts at the next check, not its own: the answer the page
// waited for may come with the wake, just after the due timers (deusex-web issue 2667: a freeze in a
// wait's last STEP_MS decided "no read-back" before it), so a deadline the step reaches is decided a
// check later. A step counts only if the page ran at both of its checks: the first
// check after the page shows again (a hidden tab's interval is throttled to a second or more) counts
// none of the hidden time. Nor does a step across a hide that no check saw: a hidden tab may run no
// timers at all (Safari; Chrome's intensive throttling, its back/forward cache), so the checks before
// and after it both find the page running; a hide count (hideCounter) breaks that step. A pause no
// check saw (the program paused and resumed between two checks, the page visible) isn't seen: its step
// counts, at most STEP_MS. Nor is a freeze no hide marked (a main thread blocked while visible): its
// jump counts a whole STEP_MS for next to no time run (a wait of 1000 ms can end after 750 ms of
// real running time, the jump's STEP_MS counted for the frozen ~0 ms). So a running-time wait can
// end late, and early by at most STEP_MS for each unseen pause or freeze in it.
//
// Not the program's clock (pauseclock.ts): that one stops only once the program has a call held while
// paused (lifecycle.ts hold), so a page frozen while visible, before the program starts or between
// its calls, doesn't stop it.

/** How often a running-time wait checks, and the most time one check counts (ms). */
export const STEP_MS = 250;

/** What a running-time wait reads: the page's clock, whether the page runs, and its timers (the
 * page's own: pageEnv; a test's moved by hand). */
export interface RunEnv {
  now(): number;
  running(): boolean;
  /** How many times the page has gone hidden so far (hideCounter): a step across a hide doesn't count. */
  hides(): number;
  setInterval(f: () => void, ms: number): unknown;
  clearInterval(id: unknown): void;
}

/** Whether the page runs: visible, and the program not paused (lifecycle.ts, globalThis.pauseState:
 * the menu, a test harness). Without a document (a worker, node), visible. */
export function pageRunning(): boolean {
  const g = globalThis as any;
  return (g.document?.visibilityState ?? "visible") === "visible" && !(g.pauseState?.().paused ?? false);
}

/** Counts the page's hides: `doc`'s visibilitychange to hidden and its freeze (Chrome's page
 * lifecycle), `win`'s pagehide (the back/forward cache). Without them (a worker, node), none. */
export function hideCounter(doc: any, win: any): () => number {
  let n = 0;
  doc?.addEventListener?.("visibilitychange", () => {
    if (doc.visibilityState === "hidden") n++;
  });
  doc?.addEventListener?.("freeze", () => n++);
  win?.addEventListener?.("pagehide", () => n++);
  return () => n;
}

/** The page's hides since this module loaded (with the page: gpuloss.ts imports it). */
export const pageHides: () => number = hideCounter((globalThis as any).document, globalThis);

/** The page's own clock, state and timers. */
export const pageEnv: RunEnv = {
  now: () => performance.now(),
  running: pageRunning,
  hides: pageHides,
  setInterval: (f, ms) => setInterval(f, ms),
  clearInterval: (id) => clearInterval(id as any),
};

/** The page's running time since it was made, counted at each check(). */
export class RunningTime {
  /** The running time counted so far (ms). */
  ran = 0;
  private last: number;
  private wasRunning: boolean;
  private hides: number;
  /** A capped step's STEP_MS, counted at the next check. */
  private owed = 0;

  constructor(private env: RunEnv) {
    this.last = env.now();
    this.wasRunning = env.running();
    this.hides = env.hides();
  }

  /** Counts the time since the last check (at most STEP_MS of it) if the page ran at both checks and
   * didn't go hidden between them; a step longer than STEP_MS (a jump: the page frozen, its timers
   * held back) counts at the next check. Returns the running time so far. */
  check(): number {
    const now = this.env.now();
    const running = this.env.running();
    const hides = this.env.hides();
    this.ran += this.owed;
    this.owed = 0;
    if (this.wasRunning && running && hides === this.hides) {
      const step = Math.max(0, now - this.last);
      if (step > STEP_MS) this.owed = STEP_MS;
      else this.ran += step;
    }
    this.last = now;
    this.wasRunning = running;
    this.hides = hides;
    return this.ran;
  }
}

/** `done` resolves once `ms` of the page's running time has passed (checked every STEP_MS).
 * `cancel` stops the wait; `done` then never resolves. */
export function afterRunning(env: RunEnv, ms: number): { done: Promise<void>; cancel(): void } {
  let id: unknown;
  const done = new Promise<void>((ok) => {
    const ran = new RunningTime(env);
    id = env.setInterval(() => {
      if (ran.check() < ms) return;
      env.clearInterval(id);
      ok();
    }, STEP_MS);
  });
  return { done, cancel: () => env.clearInterval(id) };
}
