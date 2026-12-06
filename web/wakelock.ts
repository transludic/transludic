/** A screen wake lock while a game runs (Safari 16.4+, Chrome): without one an iPad dims and locks
 * after its Auto-Lock time, a minute or two of no touches, during a game driven by a gamepad, a
 * remote control or a long cutscene. Asked for at start; if refused (some browsers want a user
 * gesture first), again at the first tap, click or key; again whenever the page becomes visible
 * (the browser lets the lock go when the page is hidden); let go when the program ends.
 * ?nowakelock: none. */

type Sentinel = { released: boolean; release(): Promise<void>; addEventListener(type: "release", f: () => void): void };

export class WakeLock {
  private lock: Sentinel | undefined;
  private wanted = true;
  private retryOnGesture = false;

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

  private async request(why: string) {
    if (!this.wanted || document.visibilityState !== "visible" || (this.lock && !this.lock.released)) return;
    try {
      this.lock = (await (navigator as any).wakeLock.request("screen")) as Sentinel;
      this.lock.addEventListener("release", () => console.info("wake lock: released"));
      this.log(`wake lock: held (${why})`, { kind: "wakeLock", result: "held", why });
    } catch (e) {
      this.log(`wake lock: refused (${why}): ${e}`, { kind: "wakeLock", result: "refused", why, error: String(e) });
      if (!this.retryOnGesture) {
        this.retryOnGesture = true;
        const retry = () => {
          for (const t of ["pointerdown", "keydown"]) window.removeEventListener(t, retry, true);
          void this.request("gesture");
        };
        for (const t of ["pointerdown", "keydown"]) window.addEventListener(t, retry, true);
      }
    }
  }

  /** The program ended: the screen may sleep again. */
  release() {
    this.wanted = false;
    void this.lock?.release().catch(() => {});
    this.lock = undefined;
  }
}
