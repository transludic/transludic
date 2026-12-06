/** Frames the program has shown (GL frames run by the page, and 2D frames drawn), counted by
 * host.ts. A program that polls its input once a frame (DirectInput's GetDeviceState) has polled
 * at least once between two frames shown, however slowly it draws: an iPad drawing Blood Money's
 * missions at a few frames a second missed taps and buttons released after a fixed 40-150 ms. */
export function framesShown(): number {
  const g = globalThis as any;
  return (g.glFrames ?? 0) + (g.renderStats?.frames ?? 0);
}

/** When the last frame was shown, and the interval between frames, smoothed (ms). */
let lastFrameAt = -Infinity;
let interval = Infinity;

/** host.ts: a frame was shown. */
export function frameShown() {
  const now = performance.now();
  const dt = now - lastFrameAt;
  lastFrameAt = now;
  interval = Number.isFinite(interval) && Number.isFinite(dt) ? interval * 0.8 + dt * 0.2 : dt;
}

/** The program draws frames continuously (at least one a second, the last within two intervals):
 * only then does a press wait for frames. A program that draws only when something changes (a
 * still menu) gets its release after the press's time alone. */
function animating(now: number): boolean {
  return interval < 1000 && now - lastFrameAt < Math.max(2 * interval, 250);
}

/** Whether a release now would wait for frames (the program draws continuously). */
export function framesAwaited(): boolean {
  return animating(performance.now());
}

/** How long a press may wait for frames before it's let go anyway (a program loading, or
 * showing no frames at all, still gets the release). */
const FRAMES_WAIT_MAX_MS = 2000;

/** Resolve once `ms` have passed and FRAMES frames were shown since `since` (framesShown() at
 * the press) if the program is drawing continuously, or FRAMES_WAIT_MAX_MS after `start` (`ms`
 * if longer). */
export function pressHeld(since: number, start: number, ms: number): Promise<void> {
  return new Promise((ok) => {
    const check = () => {
      const now = performance.now();
      const framed = framesShown() - since >= FRAMES || !animating(now);
      if ((now - start >= ms && framed) || now - start >= Math.max(ms, FRAMES_WAIT_MAX_MS)) ok();
      else setTimeout(check, Math.max(8, Math.min(16, start + ms - now)));
    };
    check();
  });
}

/** Frames shown that a press lasts at least: two, so the program polled in between. */
export const FRAMES = 2;
