// Leaving the app: while the page is hidden (another tab or app in front, the screen locked, the
// page going into the back/forward cache), the program is paused and silent, and it resumes where
// it was when the page shows again.
//
// The program's worker never yields, so the page can't stop it directly. It stops at its next
// call that waits for the page instead: a frame (gl_run's buffer, render/set_pixels), polling
// input. The page holds the answers to those calls while paused (`hold`) and gives them when it
// resumes. The worker then waits in Atomics.wait and uses no CPU. A file read or a level load
// that is under way carries on to the next frame. A game that spins without drawing (Red Alert's
// menus) asks the page nothing until there's input: the page makes it look as if there is
// (onChange: host.ts bumps the worker's count of queued messages), so its next PeekMessage asks,
// and waits.
//
// The program's clock (performance.now() in its workers, which rdtsc, timeGetTime and the timers
// read) stands still from the first call held to the resume, for the program's worker and its
// threads alike, and is shifted back by that time, so the game doesn't see a jump (pauseclock.ts;
// a worker that never stopped sees no shift, never time going back). It is `clock`, a
// SharedArrayBuffer the workers read (worker.ts); the page's ticker reads it too.
//
// ?nopause: never pause (test harnesses whose pages may be hidden).
import { setAudioPaused } from "./audio.js";
import { freeze, newClock, resume, SHIFT } from "./pauseclock.js";

export class Pause {
  paused = false;
  /** The program's clock (pauseclock.ts): [SHIFT] is the whole ms it has spent paused. */
  readonly clock = newClock();
  /** Calls whose answers wait for the program to resume, in order. */
  private held: (() => void)[] = [];
  /** When the first call was held in this pause (the program stopped there, its clock with it);
   * -1: none yet. */
  private since = -1;
  /** Called as the program pauses (true) and before it resumes (false). */
  onChange: ((paused: boolean) => void) | undefined;
  private reasons = new Set<string>();

  /** `enabled`: false with ?nopause, which also leaves the program's clock alone (no shim in the
   * worker: the clock is the plain performance.now(), for performance comparisons); the menu still
   * pauses then, without a clock shift. */
  constructor(private log: (text: string) => void, readonly enabled = !new URLSearchParams(location.search).has("nopause")) {
    if (enabled) {
      const update = () => this.set("hidden", document.visibilityState === "hidden");
      document.addEventListener("visibilitychange", update);
      // The back/forward cache: pagehide without a visibility change in some browsers.
      window.addEventListener("pagehide", () => this.set("hidden", true));
      window.addEventListener("pageshow", update);
      // Chrome's page lifecycle (a frozen background tab).
      document.addEventListener("freeze", () => this.set("hidden", true));
      document.addEventListener("resume", update);
      update();
    }
    // For test harnesses: pause or resume by hand (globalThis.pauseGame(true)).
    (globalThis as any).pauseGame = (on: boolean) => this.set("test", on);
    (globalThis as any).pauseState = () => ({ paused: this.paused, pausedMs: this.clock[SHIFT], held: this.held.length });
  }

  /** Pause for `reason` (or stop pausing for it): the program runs while no reason holds it. */
  set(reason: string, on: boolean) {
    if (on) this.reasons.add(reason);
    else this.reasons.delete(reason);
    const paused = this.reasons.size > 0;
    if (paused === this.paused) return;
    this.paused = paused;
    setAudioPaused(paused);
    if (paused) {
      this.since = -1;
      this.log(`paused (${[...this.reasons].join(", ")})`);
      this.onChange?.(true);
      return;
    }
    this.onChange?.(false);
    // The clock first: the worker reads it as soon as an answer wakes it.
    const stopped = this.since < 0 ? 0 : this.enabled ? resume(this.clock, this.since, performance.now()) : Math.round(performance.now() - this.since);
    this.log(`resumed (the program was stopped ${stopped} ms)`);
    const held = this.held.splice(0);
    for (const answer of held) answer();
  }

  /** While paused, keep `answer` until the program resumes (true); else false: answer now.
   * `blocks`: the program waits for this answer (a call it waits on, a frame's buffer), so it
   * stopped here; a message it doesn't wait for (its log) leaves it running. */
  hold(answer: () => void, blocks: boolean): boolean {
    if (!this.paused) return false;
    if (blocks && this.since < 0) {
      // Every worker's clock stops here, not only this caller's (pauseclock.ts): a thread still
      // running, or a worker looking at the clock while it waits, sees no time pass either.
      this.since = this.enabled ? freeze(this.clock, performance.now()) : performance.now();
    }
    this.held.push(answer);
    return true;
  }
}
