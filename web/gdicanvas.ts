// A GDI (2D) frame on a window whose canvas the page swapped for the GL one (issue 1143).
//
// The first gl_run (host.ts) replaces the window's canvas with a new one that holds the GL or
// WebGPU context for good: asking it for a 2D context gives null, and drawing the frame there
// threw "Cannot set properties of null (setting 'imageSmoothingEnabled')" (the HBM demo, after
// a Direct3D device's Release). So the page, which knows whether it swapped canvases, drops
// 2D frames once it has: a deliberate divergence (GDI drawn after a game's 3D isn't shown),
// logged once. A device made and released without presenting never swaps, so its window's
// GDI frames still show.

/** Whether a 2D frame may be drawn on `window`, the window's canvas, given the GL canvas
 * (undefined until the first gl_run). */
export function draws2d(window: unknown, glCanvas: unknown): boolean {
  return glCanvas === undefined || window !== glCanvas;
}

/** The message logged (once) when a 2D frame is dropped. */
export const DROPPED_2D =
  "faked: user32: GDI drawing on a window whose canvas holds the game's GL context: not shown (issue 1143)";
