/** A screen wake lock while a game runs (Safari 16.4+, Chrome): without one an iPad dims and locks
 * after its Auto-Lock time, a minute or two of no touches, during a game driven by a gamepad, a
 * remote control or a long cutscene. Asked for at start; if refused (some browsers want a user
 * gesture first), again at each tap, click or key until held; again whenever the page becomes visible
 * (the browser lets the lock go when the page is hidden); let go when the program ends.
 * ?nowakelock: none. */

type Sentinel = { released: boolean; release(): Promise<void>; addEventListener(type: "release", f: () => void): void };

export class WakeLock {
  private lock: Sentinel | undefined;
  private wanted = true;
  private retryOnGesture = false;
  private refusedFor = new Set<string>();

  constructor(private log: (text: string, sample?: Record<string, unknown>) => void) {
    if (new URLSearchParams(location.search).has("nowakelock")) {
      this.wanted = false;
      return;
    }
    if (!("wakeLock" in navigator)) {
      log("wake lock: not supported by this browser", { kind: "wakeLock", result: "unsupported" });
      this.wanted = false;
      return;
    }
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "visible") void this.request("visible");
    });
    void this.request("start");
  }

  /** A request under way: one tap fires pointerup, touchend and click, one request for them. */
  private pending: Promise<void> | undefined;
  private request(why: string): Promise<void> {
    return (this.pending ??= this.ask(why).finally(() => (this.pending = undefined)));
  }
  /** The gesture listeners, while armed (removed when the lock is held, or released). */
  private disarm: (() => void) | undefined;

  private async ask(why: string) {
    if (!this.wanted || document.visibilityState !== "visible" || (this.lock && !this.lock.released)) return;
    try {
      this.lock = (await (navigator as any).wakeLock.request("screen")) as Sentinel;
      this.lock.addEventListener("release", () => console.info("wake lock: released"));
      this.log(`wake lock: held (${why})`, { kind: "wakeLock", result: "held", why });
    } catch (e) {
      // (Logged once per reason: a refusal at every tap would flood the log.)
      if (!this.refusedFor.has(why)) {
        this.refusedFor.add(why);
        this.log(`wake lock: refused (${why}): ${e}`, { kind: "wakeLock", result: "refused", why, error: String(e) });
      }
      // Again at each gesture until it's held: a tap's activation (pointerup, touchend, click:
      // pointerdown doesn't count as one for touch) or a key.
      if (!this.retryOnGesture) {
        this.retryOnGesture = true;
        const events = ["pointerup", "touchend", "click", "keydown"];
        const disarm = (this.disarm = () => {
          for (const t of events) window.removeEventListener(t, retry, true);
          // (So a later refusal, after the browser let the lock go, listens again: issue 967.)
          this.retryOnGesture = false;
          this.disarm = undefined;
        });
        const retry = () => {
          if (this.lock && !this.lock.released) return disarm();
          void this.request("gesture");
        };
        for (const t of events) window.addEventListener(t, retry, true);
      }
    }
  }

  /** The program ended: the screen may sleep again. */
  release() {
    this.wanted = false;
    this.disarm?.();
    void this.lock?.release().catch(() => {});
    this.lock = undefined;
  }
}
