/** A program's window shown filling the page: its frames are drawn scaled into a canvas whose
 * pixels are the display's own (device pixels), rather than drawn at the game's size and
 * stretched by the browser, which smooths them (soft, worst on a high-density screen like an
 * iPad's). The canvas covers the page (index.html canvas.game); frames keep their shape,
 * centered, with black bars.
 *
 * The canvas's pixels are then not the game's, so input (host.ts canvasPos) and test harnesses
 * map positions through the game's size, kept on the canvas as data-width/data-height. */

/** The game's size for canvas positions: data-width/height, else the canvas's own (a canvas
 * shown at the game's size). */
export function gameSize(canvas: HTMLCanvasElement): [number, number] {
  const { width, height } = canvas.dataset;
  return width && height ? [Number(width), Number(height)] : [canvas.width, canvas.height];
}

/** Where the game's frame is on the page: its top left (client px), CSS px per game pixel, and
 * the game's size. The frame is letterboxed in the canvas's box, as drawn here or as
 * object-fit: contain shows a canvas at the game's size. */
export function frameBox(canvas: HTMLCanvasElement) {
  const [w, h] = gameSize(canvas);
  const r = canvas.getBoundingClientRect();
  const scale = Math.min(r.width / w, r.height / h);
  return { left: r.left + (r.width - w * scale) / 2, top: r.top + (r.height - h * scale) / 2, scale, w, h };
}

export function setGameSize(canvas: HTMLCanvasElement, width: number, height: number) {
  if (canvas.dataset["width"] !== String(width)) canvas.dataset["width"] = String(width);
  if (canvas.dataset["height"] !== String(height)) canvas.dataset["height"] = String(height);
}

/** Where a w×h frame goes in a W×H canvas: the largest rectangle of its shape, centered, in
 * whole pixels: [x, y, width, height] from the top left. */
export function fit(w: number, h: number, W: number, H: number): [number, number, number, number] {
  const scale = Math.min(W / w, H / h);
  const [dw, dh] = [Math.max(1, Math.round(w * scale)), Math.max(1, Math.round(h * scale))];
  return [Math.floor((W - dw) / 2), Math.floor((H - dh) / 2), dw, dh];
}

/** Keep the canvas's pixels at the device pixels it covers, calling `resized` after a change
 * (a change of size clears the canvas, so the caller draws its last frame again). */
export function trackDevicePixels(canvas: HTMLCanvasElement, resized: () => void) {
  const apply = (w: number, h: number) => {
    w = Math.max(1, Math.round(w));
    h = Math.max(1, Math.round(h));
    if (canvas.width === w && canvas.height === h) return;
    canvas.width = w;
    canvas.height = h;
    resized();
  };
  const measure = (exact?: ResizeObserverSize) => {
    // CSS pixels times the pixel ratio (Safari reports nothing else), or exactly the device
    // pixels where the browser reports them (Chrome) and they agree: with an emulated pixel
    // ratio (headless tests) Chrome reports CSS pixels there.
    const r = canvas.getBoundingClientRect();
    let [w, h] = [r.width * devicePixelRatio, r.height * devicePixelRatio];
    if (exact && Math.abs(exact.inlineSize - w) <= 1 && Math.abs(exact.blockSize - h) <= 1) {
      [w, h] = [exact.inlineSize, exact.blockSize];
    }
    apply(w, h);
  };
  // The device-pixel box where the browser has one: it changes with the pixel ratio too (the
  // window moved to a denser screen), which the CSS box doesn't (issue 972).
  const observer = new ResizeObserver(([entry]) => measure(entry?.devicePixelContentBoxSize?.[0]));
  try {
    observer.observe(canvas, { box: "device-pixel-content-box" });
    return;
  } catch {
    observer.observe(canvas);
  }
  // Else the pixel ratio itself (Safari: no device-pixel box): a query for the ratio now, again
  // for each new one.
  const watchRatio = () => {
    const query = window.matchMedia?.(`(resolution: ${devicePixelRatio}dppx)`);
    query?.addEventListener("change", () => (measure(), watchRatio()), { once: true });
  };
  watchRatio();
}

/** ?scale=: how frames are scaled to the screen. `sharp` (the default): nearest-neighbour to
 * the largest whole multiple that fits, then smoothly for the rest, so pixels stay crisp and
 * even (no shimmer as the picture scrolls). `pixel`: nearest-neighbour all the way. `smooth`:
 * bilinear. */
export const SCALE = new URLSearchParams(window.location.search).get("scale") ?? "sharp";

/** Draw `src` (a w×h canvas) into `dst`'s 2D context per SCALE (the others, which need WebGL,
 * draw as `sharp`). `big` is scratch: the frame at its whole multiple. */
export function draw2d(dst: HTMLCanvasElement, src: HTMLCanvasElement, big: HTMLCanvasElement) {
  const ctx = dst.getContext("2d", { alpha: false })!;
  const [w, h] = [src.width, src.height];
  const [x, y, dw, dh] = fit(w, h, dst.width, dst.height);
  const whole = Math.max(1, Math.floor(Math.min(dw / w, dh / h)));
  if (SCALE === "pixel" || SCALE === "smooth" || whole === 1 || (dw === whole * w && dh === whole * h)) {
    // One step: a whole multiple is nearest-neighbour exactly; below 2x sharp is bilinear.
    ctx.imageSmoothingEnabled = SCALE === "smooth" || (SCALE !== "pixel" && dw !== whole * w);
    ctx.drawImage(src, x, y, dw, dh);
    return;
  }
  if (big.width !== whole * w || big.height !== whole * h) [big.width, big.height] = [whole * w, whole * h];
  const bctx = big.getContext("2d", { alpha: false })!;
  bctx.imageSmoothingEnabled = false;
  bctx.drawImage(src, 0, 0, big.width, big.height);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "low"; // bilinear: the remaining factor is under 2
  ctx.drawImage(big, x, y, dw, dh);
}
