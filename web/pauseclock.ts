// The program's clock while the page pauses it (lifecycle.ts): one clock for all of the program's
// workers (worker.ts: the program's and its guest threads') and for the page's ticker (host.ts).
//
// The page holds the program's calls while it is hidden, and shifts the clock back at the resume
// by the time the program was stopped, so the game doesn't see the jump. Guest threads don't all
// stop when the program does: a thread that makes no call to the page runs on, and a worker
// blocked on a call still reads the clock (host/src/wasm.rs send_sync_buf looks once a second
// for its 10 s "no answer" report). A clock that ran on during the pause and was then shifted back
// would go backwards, and the worker's never-backwards clamp held it still after the resume for as
// long as it had read into the pause: up to the whole pause for a thread, 10 s for the program's
// worker (issue 2512: Hitman Blood Money at 10 fps with a still picture for 10 s after a tab
// switch). Each worker held by its own amount, the program's threads then disagreed about the
// time.
//
// So the clock stands still for every reader from the moment the program stops (the first call
// held) to the resume, and goes on from there at the resume. Windows has one clock for all of a
// process's threads: QueryPerformanceCounter, GetTickCount and timeGetTime never disagree between
// threads, nor go back (Wine: dlls/ntdll/unix/sync.c NtQueryPerformanceCounter, monotonic_counter;
// dlls/kernelbase/sync.c GetTickCount, user_shared_data's tick count; dlls/kernel32/sync.c
// timeGetTime, from the performance counter).
//
// The shared words (newClock):
//   [SHIFT]  whole ms the program has spent paused in all: a worker subtracts it from its time.
//   [FROZEN] 0 while running; while stopped, the page's performance.now() (whole ms) when the
//            program stopped, + 1.
//   [AT]     SHIFT when the program stopped: the stopped time is [FROZEN] - 1 less it, which stays
//            right while the resume adds to SHIFT.
// and the page's performance.timeOrigin (a float, written once before any worker starts), which
// turns [FROZEN] into a worker's time. The page adds to SHIFT before it clears FROZEN, and a
// reader loads FROZEN before SHIFT, so a reader that sees the clock running sees the new SHIFT.

export const SHIFT = 0;
export const FROZEN = 1;
export const AT = 2;
const WORDS = 4;

/** The shared clock words, with the page's time origin after them. */
export function newClock(pageOrigin: number = performance.timeOrigin): Int32Array {
  const buffer = new SharedArrayBuffer(WORDS * 4 + 8);
  new Float64Array(buffer, WORDS * 4, 1)[0] = pageOrigin;
  return new Int32Array(buffer, 0, WORDS);
}

/** The page's performance.timeOrigin, as newClock wrote it. */
export function pageOrigin(clock: Int32Array): number {
  return new Float64Array(clock.buffer, WORDS * 4, 1)[0]!;
}

/** The program's time (ms) for a reader whose own reading is `t` (ms from the program's time
 * origin, not yet less the pauses). `page`: the page's time origin less the program's. */
export function programTime(clock: Int32Array, t: number, page: number): number {
  const frozen = Atomics.load(clock, FROZEN);
  if (frozen) return page + frozen - 1 - Atomics.load(clock, AT);
  return t - Atomics.load(clock, SHIFT);
}

/** The page: the program stopped at `now` (the page's performance.now()); its clock stands still
 * from there. Returns the whole ms it counts from, for resume. */
export function freeze(clock: Int32Array, now: number): number {
  const since = Math.floor(now);
  Atomics.store(clock, AT, Atomics.load(clock, SHIFT));
  Atomics.store(clock, FROZEN, since + 1);
  return since;
}

/** The page: the program runs again at `now`; it was stopped from `since` (freeze's). Its clock
 * goes on from where it stood, for every reader. Returns the whole ms added to the shift. */
export function resume(clock: Int32Array, since: number, now: number): number {
  const stopped = Math.max(0, Math.floor(now - since));
  Atomics.add(clock, SHIFT, stopped);
  Atomics.store(clock, FROZEN, 0);
  Atomics.notify(clock, FROZEN);
  return stopped;
}

/** How a worker's read of the stopped clock waits: up to 1 ms, or until the resume's notify
 * ("timed-out", "ok"; "not-equal" when the clock has moved on from `frozen` already). */
export function waitStopped(clock: Int32Array, frozen: number): string {
  return Atomics.wait(clock, FROZEN, frozen, 1);
}

/** A worker's performance.now(): `now`, its own, made the program's time and never going back.
 * `own`: the worker's time origin less the program's (0 for the program's own worker). While the
 * clock stands still, each read also waits (`wait`: waitStopped) so that a thread looking at the
 * clock in a loop doesn't spin through the pause. */
export function pausedNow(
  clock: Int32Array,
  now: () => number,
  own: number,
  origin: number,
  wait: (clock: Int32Array, frozen: number) => unknown = waitStopped,
): () => number {
  const page = pageOrigin(clock) - origin;
  let last = 0;
  return () => {
    const t = programTime(clock, now() + own, page);
    const frozen = Atomics.load(clock, FROZEN);
    if (frozen) wait(clock, frozen);
    return (last = Math.max(last, t));
  };
}

// The page's running time (deusex-web issue 2619). A page-side wait that decides something for good
// (WebGPU draws or not, a lost device comes back or not, the program Resets or not) counts only the
// time the page ran: visible, the program not paused (lifecycle.ts), and not frozen. A frozen page (its
// browser process suspended, a throttled tab, a main thread blocked for a while) finds
// performance.now() jumped when it wakes, and its due timers fire at once, so a wall-clock timeout
// wins the race against whatever it waited for: a 357 s freeze as the page waited for WebGPU's
// read-back, then "no read-back in 5000 ms", and WebGL for the session. The wait checks every
// STEP_MS, and each check counts at most STEP_MS of the time since the last, so a jump counts as one
// step. The program's clock above stops only once the program has a call held (lifecycle.ts hold): a
// page frozen before the program starts, or between its calls, doesn't stop it, so these waits
// can't use it.

/** How often a running-time wait checks, and the most time one check counts (ms). */
export const STEP_MS = 250;

/** What a running-time wait reads: the page's clock, whether the page runs, and its timers (the
 * page's own: pageEnv; a test's moved by hand). */
export interface RunEnv {
  now(): number;
  running(): boolean;
  setInterval(f: () => void, ms: number): unknown;
  clearInterval(id: unknown): void;
}

/** Whether the page runs: visible, and the program not paused (lifecycle.ts, globalThis.pauseState:
 * the menu, a test harness). Without a document (a worker, node), visible. */
export function pageRunning(): boolean {
  const g = globalThis as any;
  return (g.document?.visibilityState ?? "visible") === "visible" && !(g.pauseState?.().paused ?? false);
}

/** The page's own clock, state and timers. */
export const pageEnv: RunEnv = {
  now: () => performance.now(),
  running: pageRunning,
  setInterval: (f, ms) => setInterval(f, ms),
  clearInterval: (id) => clearInterval(id as any),
};

/** The page's running time since it was made, counted at each check(). */
export class RunningTime {
  /** The running time counted so far (ms). */
  ran = 0;
  private last: number;

  constructor(private env: RunEnv) {
    this.last = env.now();
  }

  /** Counts the time since the last check (at most STEP_MS of it) if the page runs now. Returns the
   * running time so far. */
  check(): number {
    const now = this.env.now();
    if (this.env.running()) this.ran += Math.min(Math.max(0, now - this.last), STEP_MS);
    this.last = now;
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
