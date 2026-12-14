/**
 * Wheel events in Windows' units (deusex-web issue 1796): WHEEL_DELTA (120) a notch, as
 * WM_MOUSEWHEEL counts them. A browser's one click is about 100 px (Chrome; Chrome's own
 * wheelDelta makes that 120), 3 lines (Firefox's line mode) or a page; each becomes one notch,
 * where 40 px a notch made one click 2-3. Small deltas (a trackpad's) add up to notches.
 */
export const WHEEL_DELTA = 120;
/** Units per pixel, line and page (WheelEvent.deltaMode 0, 1, 2). */
const UNITS = [1.2, WHEEL_DELTA / 3, WHEEL_DELTA];

export class WheelNotches {
  private units = 0;

  /** Whole notches for one wheel event (positive: toward the user, as deltaY). */
  take(deltaY: number, deltaMode: number): number {
    this.units += deltaY * (UNITS[deltaMode] ?? 1.2);
    const notches = Math.trunc(this.units / WHEEL_DELTA);
    this.units -= notches * WHEEL_DELTA;
    return notches;
  }
}
