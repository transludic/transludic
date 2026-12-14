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

  /** Whole notches for one wheel event (positive: toward the user, as deltaY). A `discrete` one
   * (a mouse wheel's click, see discreteWheel) is at least one notch: Firefox may report one click
   * as ~57 px, under half a notch. */
  take(deltaY: number, deltaMode: number, discrete = false): number {
    this.units += deltaY * (UNITS[deltaMode] ?? 1.2);
    let notches = Math.trunc(this.units / WHEEL_DELTA);
    if (discrete && !notches && deltaY) {
      notches = Math.sign(deltaY);
      this.units = 0;
    }
    this.units -= notches * WHEEL_DELTA;
    return notches;
  }
}

/** Whether a wheel event is a mouse wheel's click rather than a trackpad's smooth scroll: lines or
 * pages (`mode`, read before deltaY: Firefox reports lines only to a page that asks for deltaMode
 * first), or Chrome's legacy wheelDeltaY in whole notches (120 a click). */
export function discreteWheel(e: { deltaY: number; wheelDeltaY?: number }, mode: number): boolean {
  if (mode !== 0) return true;
  const legacy = e.wheelDeltaY ?? 0;
  return legacy !== 0 && legacy % WHEEL_DELTA === 0;
}
