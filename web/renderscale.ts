// The resolution OpenGL games draw at (THESEUS_GL_SCALE, opengl32's render.rs): k times the
// program's own, for a sharper picture on a high-DPI screen. Chosen at start, in this order:
// - ?res=k or ?res=native (the screen's device pixels: the largest whole k that fits, at most 4);
// - the player's choice in the ⋯ menu (1×, 2×, 3×, Screen; remembered per program);
// - automatic (?res=auto, the default on iPads and iPhones): the screen's pixels when
//   devicePixelRatio is 2 or more (Deus Ex's 640x480 at 3× on any iPad in landscape, 4× on a
//   12.9-inch one), else 1×; lowered by a step for later starts when frames were measured slow
//   (watch below). Elsewhere the default is 1×, as before, so desktop runs and benchmarks don't
//   change.
// The program reads the scale once, so a change applies when it next starts.

/** An iPad or iPhone (iPadOS Safari presents itself as a Mac; its touch points give it away). */
const APPLE_MOBILE =
  /iPad|iPhone/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);

const choiceKey = (program: string) => `theseus-res-${program}`;
const autoKey = (program: string) => `theseus-res-auto-${program}`;
const get = (key: string) => {
  try {
    return localStorage.getItem(key) ?? undefined;
  } catch {
    return undefined;
  }
};
const set = (key: string, value: string | undefined) => {
  try {
    if (value === undefined) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {}
};

export interface RenderScale {
  /** THESEUS_GL_SCALE's value, or undefined for 1×. */
  env: string | undefined;
  /** Where it came from: "param", "choice", "auto" or "default". */
  from: string;
  /** Automatic: a later start may lower it (see watch). */
  auto: boolean;
}

/** The scale for `program` at this start. */
export function renderScale(program: string, params: URLSearchParams): RenderScale {
  const native = () => {
    const [w, h] = [innerWidth, innerHeight].map((v) => Math.round(v * devicePixelRatio));
    return `${w}x${h}`;
  };
  const param = params.get("res");
  if (param && param !== "auto") return { env: param === "native" ? native() : param, from: "param", auto: false };
  const choice = get(choiceKey(program));
  if (!param && choice && choice !== "auto") return { env: choice === "native" ? native() : choice, from: "choice", auto: false };
  if (param !== "auto" && !APPLE_MOBILE) return { env: undefined, from: "default", auto: false };
  // Automatic: a step-down measured before, else the screen's pixels on a high-DPI screen: the
  // whole screen in its current orientation, not the page's size now (Safari's bars, before the
  // first tap enters full screen, would cost a step on a 1024x768 iPad).
  const lowered = Number(get(autoKey(program)));
  if (lowered >= 1) return { env: String(lowered), from: "auto", auto: true };
  const [long, short] = [Math.max(screen.width, screen.height), Math.min(screen.width, screen.height)];
  const [w, h] = (innerWidth >= innerHeight ? [long, short] : [short, long]).map((v) => Math.round(v * devicePixelRatio));
  return { env: devicePixelRatio >= 2 ? `${w}x${h}` : undefined, from: "auto", auto: true };
}

/** The menu's choices (menu.ts): [value, label]. */
export const SCALE_CHOICES: [string, string][] = [["auto", "Automatic"], ["1", "1×"], ["2", "2×"], ["3", "3×"], ["native", "Screen"]];
export function scaleChoice(program: string): string {
  return get(choiceKey(program)) ?? "auto";
}
export function setScaleChoice(program: string, value: string) {
  set(choiceKey(program), value === "auto" ? undefined : value);
  // A new choice starts the automatic measurement over.
  set(autoKey(program), undefined);
}

/** Frame statistics windows: WINDOW_MS long; frames further apart than LOAD_MS are a level
 * loading (not drawing), and left out. */
const WINDOW_MS = 10_000;
const LOAD_MS = 100;
const SKIP_MS = 20_000;
/** Slow windows in a row before the scale steps down. */
const SLOW_WINDOWS = 3;

/** Watches frames at an automatic scale (`fps`: the page's frame cap, 0 for none): when the frame
 * interval misses the cap by 20% at the median for SLOW_WINDOWS windows in a row while the
 * program's own time fits in 70% of it, so the time goes to drawing the frame's pixels, the next
 * start draws at one step less. The program's time is the worker's work on the frame plus its waits
 * inside the program, for another of its threads or a timeout (host/src/frameclock.rs FrameTimes):
 * those aren't the GPU's either (issue 2739). Returns the per-frame hook; a module built before
 * `guestWaitMs` leaves it undefined. */
export function watchScale(program: string, fps: number, canvas: () => HTMLCanvasElement | undefined, log: (text: string) => void) {
  if (fps <= 0) return undefined;
  const target = 1000 / fps;
  let start = 0, windowStart = 0, last = 0, slow = 0, done = false;
  let intervals: number[] = [], work: number[] = [];
  const median = (v: number[]) => [...v].sort((a, b) => a - b)[v.length >> 1] ?? 0;
  return (workerMs: number | undefined, guestWaitMs?: number) => {
    const now = performance.now();
    if (done) return;
    if (!start) [start, windowStart] = [now, now + SKIP_MS];
    if (last && now - last < LOAD_MS && now > windowStart) {
      intervals.push(now - last);
      const programMs = (workerMs ?? 0) + (guestWaitMs ?? 0);
      if (programMs > 0) work.push(programMs);
    }
    last = now;
    if (now - windowStart < WINDOW_MS || intervals.length < 50) return;
    const [p50, w50] = [median(intervals), median(work)];
    const gpuBound = p50 > target * 1.2 && (!work.length || w50 < target * 0.7);
    slow = gpuBound ? slow + 1 : 0;
    [intervals, work, windowStart] = [[], [], now];
    if (slow < SLOW_WINDOWS) return;
    done = true;
    const c = canvas();
    const k = c && c.dataset.width ? Math.round(c.width / Number(c.dataset.width)) : 1;
    if (k <= 1) return;
    set(autoKey(program), String(k - 1));
    log(`render scale: frames take ${p50.toFixed(1)} ms at ${k}× (program ${w50.toFixed(1)} ms); the next start draws at ${k - 1}×`);
  };
}
