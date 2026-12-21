/** A lost GPU device or WebGL context (Chrome's GPU process crashed, a driver reset, the system
 * reclaiming a backgrounded tab's GPU): the page gets a new device and has the program rebuild
 * what it drew with, the way Direct3D 9 tells a program of a lost device; or, failing that,
 * reloads, and the game starts again from its own saves.
 *
 * The program's d3d9 registers a word (Host::word "d3d9Device", win32/winapi/src/d3d9/mod.rs
 * DEVICE_STATE) at CreateDevice. On a loss:
 * 1. The page stores DEVICE_LOST: TestCooperativeLevel and Present answer D3DERR_DEVICELOST, and
 *    every command buffer the worker sends from then on is dropped (`dropping`): its objects are
 *    the lost device's.
 * 2. `recreate` gets a new device (WebGPU: a new adapter and device, and a new player on the
 *    canvas) or the context back (WebGL: webglcontextrestored, the page's objects forgotten).
 * 3. The page stores DEVICE_NOT_RESET: TestCooperativeLevel answers D3DERR_DEVICENOTRESET; the
 *    program releases its D3DPOOL_DEFAULT resources and calls Reset, which makes d3d9's backend
 *    again (its managed resources come back from their guest copies) and stores DEVICE_OK.
 * The last resort, a short notice and a reload: a program with no such word (no Direct3D 9
 * device: an OpenGL game without the WebGL journal, d3d6), a device that can't be had again
 * within RECREATE_MS or, when it has a fallback, keeps being lost (more than MAX_LOSSES losses in
 * LOSS_WINDOW_MS; WebGPU: the reload falls back to WebGL; a loss with no fallback, such as a WebGL
 * context, keeps recovering in place), or a program that shows it
 * won't Reset: it polled (TestCooperativeLevel, Present) RESET_POLLS times since DEVICE_NOT_RESET
 * and RESET_MS of the page's running time passed (visible, not paused, not frozen: runningtime.ts
 * RunningTime). A program
 * that makes no d3d9 calls (paused, waiting for focus) is idle, not stuck: it's waited for. */

import { afterRunning, pageEnv, RunningTime, type RunEnv } from "./runningtime.js";

export const DEVICE_OK = 0;
export const DEVICE_LOST = 1;
export const DEVICE_NOT_RESET = 2;
/** The word: the state in its low byte; above it (the upper 24 bits), while DEVICE_NOT_RESET, the
 * program's polls since (d3d9 mod.rs note_poll). */
export const POLL = 1 << 8;
const stateOf = (word: Uint32Array) => Atomics.load(word, 0) & 0xff;
/** The word's name (Host::word). */
export const DEVICE_WORD = "d3d9Device";

export interface LossEnv {
  log(text: string): void;
  /** Show `notice` briefly, then load the page again, with `params` set in its URL. */
  reload(notice: string, params?: Record<string, string>): void;
  now(): number;
  /** Whether the program can run now (the page visible, not paused): the time it is given to
   * Reset counts only then. */
  running(): boolean;
  /** The page's hides so far (runningtime.ts hideCounter): no running time counts across one. */
  hides(): number;
  setInterval(f: () => void, ms: number): unknown;
  clearInterval(id: unknown): void;
  /** The times of this tab's recent reloads for a lost device (sessionStorage). */
  reloads: { get(): number[]; set(times: number[]): void };
}

export class GpuLoss {
  /** The page's running time a polling program has to Reset after the new device is ready... */
  static readonly RESET_MS = 10_000;
  /** ...and the polls (TestCooperativeLevel, Present) it makes meanwhile without one. */
  static readonly RESET_POLLS = 300;
  /** The page's running time (runningtime.ts afterRunning) to get a device or the context back. */
  static readonly RECREATE_MS = 15_000;
  /** More reloads than this within RELOAD_WINDOW_MS: stop, and say so. */
  static readonly MAX_RELOADS = 3;
  static readonly RELOAD_WINDOW_MS = 5 * 60_000;
  /** More losses than this within LOSS_WINDOW_MS: the device can't hold (each new one is lost
   * again within frames), so the page stops making new ones and reloads on its fallback (WebGPU:
   * WebGL). Only a loss that has a fallback counts: reloading a WebGL page would come back on WebGL
   * and only throw the session away. Headless Chrome on Linux lost every WebGPU device presenting to the canvas within
   * five frames (deusex-web issue 2212: 285 losses in one run, nothing drawn). */
  static readonly MAX_LOSSES = 3;
  static readonly LOSS_WINDOW_MS = 60_000;

  private word: Uint32Array | undefined;
  /** A loss being handled. */
  private handling = false;
  /** A loss that came while one was being handled (the new device lost too, or the context lost
   * again): handled as a new loss once the current one's handling ends, whatever its end. Without
   * it the program's Reset would succeed onto a dead device and draw nothing (issue 502). */
  private pending: [string, () => Promise<boolean>, Record<string, string> | undefined] | undefined;
  private reloading = false;
  /** The times of the losses handled lately (MAX_LOSSES). */
  private losses: number[] = [];
  /** How the last loss ended: "in-place", "reload" or "stopped" (globalThis.gpuRecovery). */
  outcome: string | undefined;

  constructor(private env: LossEnv) {}

  /** The program's state word (Host::word DEVICE_WORD). */
  attach(word: Uint32Array) {
    this.word = word;
  }

  /** Whether a command buffer from the worker is dropped: recorded for a lost device, or the page
   * is about to reload (frames drawn on a dead device would only look like a recovery). */
  dropping(): boolean {
    return this.reloading || (!!this.word && stateOf(this.word) !== DEVICE_OK);
  }

  /** `what` (e.g. "WebGPU device") was lost. `recreate` gets a new one: true when the page can draw
   * again; false (or a throw, or no answer in RECREATE_MS) when it can't. `fallback`: the URL
   * parameters the reload then sets (WebGPU: d3d9=gl). */
  async lost(what: string, recreate: () => Promise<boolean>, fallback?: Record<string, string>): Promise<void> {
    if (this.reloading) return;
    if (this.handling) {
      // The program is told now (TestCooperativeLevel, Present: D3DERR_DEVICELOST; its buffers are
      // dropped); the new recreate runs once this handling ends (`next`).
      if (this.word) Atomics.store(this.word, 0, DEVICE_LOST);
      this.env.log(`GPU recovery: the ${what} was lost again while the last loss was being handled`);
      this.pending = [what, recreate, fallback];
      return;
    }
    this.handling = true;
    const env = this.env;
    const start = env.now();
    const word = this.word;
    this.losses = [...this.losses.filter((t) => start - t < GpuLoss.LOSS_WINDOW_MS), start];
    if (fallback && this.losses.length > GpuLoss.MAX_LOSSES) {
      if (word) Atomics.store(word, 0, DEVICE_LOST);
      env.log(`GPU recovery: the ${what} was lost ${this.losses.length} times in ${GpuLoss.LOSS_WINDOW_MS / 1000} s: reloading`
        + (fallback ? ` (${Object.entries(fallback).map(([k, v]) => `${k}=${v}`).join(", ")})` : ""));
      return this.reload(`The ${what} keeps failing. Reloading the game...`, fallback);
    }
    if (!word) {
      env.log(`GPU recovery: the ${what} was lost, and the program has no Direct3D 9 device to rebuild: reloading`);
      return this.reload(`The ${what} was lost. Reloading the game...`);
    }
    Atomics.store(word, 0, DEVICE_LOST);
    env.log(`GPU recovery: the ${what} was lost: the program is told its device is lost`);
    let ok = false;
    try {
      // Running time, not the wall clock's: a page frozen meanwhile (issue 2619) would otherwise
      // reload onto its fallback as it wakes, before the answer that came with it.
      const timeout = afterRunning(env, GpuLoss.RECREATE_MS);
      try {
        ok = await Promise.race([recreate(), timeout.done.then(() => false)]);
      } finally {
        timeout.cancel();
      }
    } catch (e) {
      env.log(`GPU recovery: ${e}`);
    }
    if (!ok) {
      env.log(`GPU recovery: no new ${what} in ${Math.round(env.now() - start)} ms: reloading${fallback ? ` (${Object.entries(fallback).map(([k, v]) => `${k}=${v}`).join(", ")})` : ""}`);
      return this.reload(`The ${what} was lost and couldn't be made again. Reloading the game...`, fallback);
    }
    if (this.pending) return this.next();
    Atomics.store(word, 0, DEVICE_NOT_RESET);
    env.log(`GPU recovery: a new ${what} after ${Math.round(env.now() - start)} ms: waiting for the program's Reset`);
    await new Promise<void>((done) => {
      const running = new RunningTime(env);
      const id = env.setInterval(() => {
        const now = env.now();
        const ran = running.check();
        const v = Atomics.load(word, 0);
        const state = v & 0xff, polls = v >>> 8;
        if (this.pending) {
          // Lost again meanwhile: whatever the word says now (the program's Reset may have stored
          // DEVICE_OK onto the dead device), the new loss is handled.
          env.clearInterval(id);
          done();
          void this.next();
        } else if (state === DEVICE_OK) {
          env.clearInterval(id);
          this.handling = false;
          this.outcome = "in-place";
          env.log(`GPU recovery: in place: the program reset its device ${Math.round(now - start)} ms after the loss`);
          done();
        } else if (state === DEVICE_LOST) {
          // Lost again while waiting (a second loss is handled as a new one).
          env.clearInterval(id);
          this.handling = false;
          done();
        } else if (ran >= GpuLoss.RESET_MS && polls >= GpuLoss.RESET_POLLS) {
          env.clearInterval(id);
          env.log(`GPU recovery: the program polled its device ${polls} times in ${Math.round(ran)} ms of running time without a Reset: reloading`);
          this.reload(`The ${what} was lost. Reloading the game...`);
          done();
        }
      }, 100);
    });
  }

  /** The end of a loss's handling with another loss pending: that one is handled now. */
  private next(): Promise<void> {
    this.handling = false;
    const p = this.pending;
    this.pending = undefined;
    return p ? this.lost(...p) : Promise.resolve();
  }

  /** The last resort: reload, unless this tab already did so MAX_RELOADS times lately. */
  private reload(notice: string, params?: Record<string, string>) {
    const env = this.env;
    this.reloading = true;
    const now = Date.now();
    const recent = env.reloads.get().filter((t) => now - t < GpuLoss.RELOAD_WINDOW_MS);
    if (recent.length >= GpuLoss.MAX_RELOADS) {
      this.outcome = "stopped";
      env.log(`GPU recovery: ${recent.length} reloads in ${GpuLoss.RELOAD_WINDOW_MS / 60_000} minutes: not reloading again`);
      env.reload("The graphics device keeps failing. Reload the page to try again.", undefined);
      return;
    }
    env.reloads.set([...recent, now]);
    this.outcome = "reload";
    env.reload(notice, params);
  }
}

/** Watch d3d9's WebGPU `device`: lost other than by destroy() (Chrome's GPU process crashed: the
 * adapter is gone too), ask for a new adapter and device (`request`: webgpu.ts requestGpu) and
 * hand it to `use` (a new player on the canvas), then the program rebuilds (GpuLoss.lost). A
 * device without the features the program was started with (THESEUS_WEBGPU_FEATURES) can't serve
 * it: the page then reloads on WebGL (?d3d9=gl). */
export function watchWebGpu(
  device: any,
  features: string[],
  request: (log: (text: string) => void) => Promise<{ device: any; features: string[]; lost: boolean } | undefined>,
  log: (text: string) => void,
  use: (device: any) => void,
  loss: GpuLoss = gpuLoss(),
  retryMs = 1000,
  verify: (device: any) => Promise<Verdict> = verifyWebGpu,
) {
  device.lost?.then((info: any) => {
    if (info?.reason === "destroyed") return;
    void loss.lost("WebGPU device", async () => {
      // Right after a crash the GPU process may still be starting: asked again for a while
      // (GpuLoss.RECREATE_MS bounds it).
      for (let i = 0; i < 10; i++) {
        const gpu = await request(log);
        if (gpu && !gpu.lost && features.every((f) => gpu.features.includes(f))) {
          // A device that can't draw (verifyWebGpu) is no recovery.
          const v = await verify(gpu.device);
          if (!v.ok) {
            log(`WebGPU: the new device doesn't draw (${v.why})`);
            return false;
          }
          use(gpu.device);
          watchWebGpu(gpu.device, features, request, log, use, loss, retryMs, verify);
          return true;
        }
        await new Promise((wake) => setTimeout(wake, retryMs));
      }
      return false;
    }, { d3d9: "gl" });
  });
}

/** What `settle` resolves to when the promise was rejected. */
export const REJECTED: unique symbol = Symbol("rejected");
/** How long after a device promise's rejection its device may still turn out lost: Chrome rejects
 * pending popErrorScope ("Instance dropped") before it resolves `device.lost`. */
export const LOSS_GRACE_MS = 2000;
const quiet = new Set<string>();

/** A device promise (popErrorScope, mapAsync, getCompilationInfo, createRenderPipelineAsync...)
 * with its rejection handled: when the device is lost (or turns out to be within LOSS_GRACE_MS),
 * the rejection is the loss's, logged once per `what` at debug level, and recovery is GpuLoss's;
 * any other is reported (`report`). Resolves to the value, or REJECTED. Never rejects. */
export function settle<T>(p: Promise<T>, what: string, device: any, report: (text: string) => void): Promise<T | typeof REJECTED> {
  return (p as Promise<T | typeof REJECTED>).catch(async (e: unknown): Promise<typeof REJECTED> => {
    let lost = false;
    if (device?.lost) {
      let timer: unknown;
      lost = await Promise.race([
        Promise.resolve(device.lost).then(() => true),
        new Promise<boolean>((done) => (timer = setTimeout(() => done(false), LOSS_GRACE_MS))),
      ]);
      clearTimeout(timer as any);
    }
    if (lost) {
      if (!quiet.has(what)) {
        quiet.add(what);
        console.debug(`WebGPU: ${what} rejected with its device lost (recovery is the loss handler's): ${e}`);
      }
    } else {
      report(`WebGPU: ${what} failed: ${e}`);
    }
    return REJECTED;
  });
}

/** Unhandled promise rejections, page-wide: each a console line and a telemetry sample with a
 * signature (the error's name, its message without numbers, where it was thrown), so a new one
 * shows up in the reports instead of passing silently. */
export function watchRejections(sample: (s: { kind: string; [k: string]: unknown }) => void, target: { addEventListener(type: string, f: (e: any) => void): void } = globalThis as any) {
  target.addEventListener("unhandledrejection", (e: any) => {
    const r = e?.reason;
    const name = r?.name ?? typeof r;
    const message = String(r?.message ?? r).split("\n")[0]!.slice(0, 300);
    const at = String(r?.stack ?? "").split("\n").find((l: string) => /:\d+:\d+/.test(l))?.trim().replace(/^at /, "").slice(0, 200) ?? "";
    const signature = `${name}: ${message.replace(/\d+/g, "N")}${at ? ` @ ${at.replace(/:\d+:\d+(\)?)$/, "$1")}` : ""}`;
    console.warn(`unhandled rejection: ${signature}`);
    sample({ kind: "unhandledrejection", signature, name, message, at });
  });
}

/** A 3D backend's check before it's declared ready (at boot, and so after a recovery's reload):
 * Chrome turns 3D off for a site whose pages lost the GPU twice in a short time (its domain
 * blocking): then requestAdapter answers null, and getContext("webgl2") null with a
 * webglcontextcreationerror "Web page caused context loss and was blocked"; a game started on
 * that draws nothing (a white canvas). A context that can be made must also clear a small target
 * to a known colour and read it back, and not be lost. */
export interface Verdict {
  ok: boolean;
  why: string;
}

/** WebGL 2: a 4x4 canvas cleared to a known colour and read back. */
export function verifyWebGL(make: () => HTMLCanvasElement = () => document.createElement("canvas")): Verdict {
  try {
    const c = make();
    c.width = c.height = 4;
    let creation = "";
    c.addEventListener("webglcontextcreationerror", (e: any) => (creation = e.statusMessage || "creation error"));
    const gl = c.getContext("webgl2", { preserveDrawingBuffer: true });
    if (!gl) return { ok: false, why: `no WebGL 2 context${creation ? `: ${creation}` : ""}` };
    if (gl.isContextLost()) return { ok: false, why: "the WebGL 2 context is lost when made" };
    gl.clearColor(0.2, 0.4, 0.6, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    const px = new Uint8Array(4);
    gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
    const ok = close(px, [51, 102, 153, 255]) && !gl.isContextLost();
    gl.getExtension("WEBGL_lose_context")?.loseContext();
    return ok ? { ok, why: "" } : { ok, why: `WebGL 2 read back ${[...px].join(",")}, not the colour cleared` };
  } catch (e) {
    return { ok: false, why: `WebGL 2: ${e}` };
  }
}

/** WebGPU: a 4x4 texture cleared by a render pass, copied out and read back within `ms` of the page's
 * running time (runningtime.ts: not while it is hidden, paused or frozen). A page frozen while it
 * waits (its browser process suspended, a blocked main thread) gets the read-back when it wakes, and
 * the read-back decides (deusex-web issue 2619: a wall-clock 5 s ran out across a 357 s freeze, and
 * the session ran on WebGL). `env`: the page's clock and timers (tests: their own). */
export async function verifyWebGpu(device: any, ms = 5000, env: RunEnv = pageEnv): Promise<Verdict> {
  let budget: { done: Promise<void>; cancel(): void } | undefined;
  try {
    const G = (globalThis as any).GPUTextureUsage ?? { COPY_SRC: 1, RENDER_ATTACHMENT: 16 };
    const B = (globalThis as any).GPUBufferUsage ?? { MAP_READ: 1, COPY_DST: 8 };
    const tex = device.createTexture({ size: [4, 4, 1], format: "rgba8unorm", usage: G.RENDER_ATTACHMENT | G.COPY_SRC, label: "verify" });
    const buf = device.createBuffer({ size: 256 * 4, usage: B.MAP_READ | B.COPY_DST, label: "verify" });
    const enc = device.createCommandEncoder();
    enc.beginRenderPass({ colorAttachments: [{ view: tex.createView(), loadOp: "clear", storeOp: "store", clearValue: { r: 0.2, g: 0.4, b: 0.6, a: 1 } }] }).end();
    enc.copyTextureToBuffer({ texture: tex }, { buffer: buf, bytesPerRow: 256 }, [4, 4, 1]);
    device.queue.submit([enc.finish()]);
    const start = env.now();
    budget = afterRunning(env, ms);
    const mapped = await Promise.race([
      settle(buf.mapAsync((globalThis as any).GPUMapMode?.READ ?? 1), "mapAsync (verify)", device, () => {}),
      budget.done.then(() => "timeout" as const),
    ]);
    if (mapped === "timeout") return { ok: false, why: `WebGPU: no read-back in ${ms} ms of the page's running time (${Math.round(env.now() - start)} ms in all)` };
    if (mapped === REJECTED) return { ok: false, why: "WebGPU: the read-back failed" };
    const px = new Uint8Array(buf.getMappedRange()).slice(0, 4);
    buf.unmap();
    buf.destroy();
    tex.destroy();
    return close(px, [51, 102, 153, 255]) ? { ok: true, why: "" } : { ok: false, why: `WebGPU read back ${[...px].join(",")}, not the colour cleared` };
  } catch (e) {
    return { ok: false, why: `WebGPU: ${e}` };
  } finally {
    budget?.cancel();
  }
}

function close(px: ArrayLike<number>, want: number[]): boolean {
  return want.every((v, i) => Math.abs((px[i] ?? -99) - v) <= 2);
}

/** The page's telemetry, for `showGpuBlocked` called where there's none at hand (host.ts sets it). */
let gpuSample: ((s: { kind: string; [k: string]: unknown }) => void) | undefined;
export function setGpuTelemetry(sample: (s: { kind: string; [k: string]: unknown }) => void) {
  gpuSample = sample;
}

/** How long a lost WebGL context may take to come back (webglcontextrestored) before the page
 * reloads, in the page's running time (runningtime.ts): Chrome restores one in about a second after
 * its GPU process restarts, and never while it blocks 3D for the site. */
export const RESTORE_MS = 10_000;

/** A WebGL context that restores itself (present.ts, webgl.ts with its journal): lost and not
 * back within `ms`, the last resort (GpuLoss.lost: such programs have no Direct3D 9 device to
 * rebuild, so a reload, with a notice). After it a blocked browser gets no context: the page
 * then draws 2D programs on a 2D canvas, and says so for 3D ones (showGpuBlocked). */
export function watchRestore(
  canvas: { addEventListener(type: string, f: (e: any) => void): void },
  what: string,
  ms = RESTORE_MS,
  timeout: () => void = () => void gpuLoss().lost(what, async () => false),
  env: RunEnv = pageEnv,
) {
  // Running time (issue 2619): a context lost while the page was hidden or frozen (a tab in the
  // background, its GPU memory reclaimed) comes back as it shows or wakes, before the wall clock's
  // 10 s would have reloaded the game.
  let wait: { done: Promise<void>; cancel(): void } | undefined;
  canvas.addEventListener("webglcontextlost", () => {
    wait?.cancel();
    wait = afterRunning(env, ms);
    void wait.done.then(() => {
      console.warn(`GPU recovery: the ${what} didn't come back in ${ms} ms of the page's running time`);
      timeout();
    });
  });
  canvas.addEventListener("webglcontextrestored", () => wait?.cancel());
}

/** No 3D backend works: say so over the page, once, with telemetry `gpu-blocked`; no reload (one
 * wouldn't help, and the reload guard would only end here again). */
export function showGpuBlocked(why: string, sample = gpuSample ?? (() => {}), doc: Document = document) {
  if (doc.getElementById("gpu-blocked")) return;
  console.warn(`GPU: no 3D graphics (${why}): the game can't draw`);
  sample({ kind: "gpu-blocked", why });
  const note = doc.createElement("div");
  note.id = "gpu-blocked";
  note.setAttribute("role", "alert");
  note.textContent = "Your browser has turned off 3D graphics for this site after repeated graphics crashes. " +
    "Restart the browser to continue (reloading the page yourself may be enough).";
  note.style.cssText = "position:fixed;left:50%;top:40%;transform:translate(-50%,-50%);z-index:1001;" +
    "padding:20px 28px;border-radius:8px;background:rgba(0,0,0,.9);color:#fff;font:18px system-ui,sans-serif;max-width:80vw;text-align:center";
  doc.body.appendChild(note);
}

/** The page's: a notice over the game, then the reload. */
function browserEnv(): LossEnv {
  const KEY = "gpuLossReloads";
  return {
    log: (text) => console.warn(text),
    reload(notice, params) {
      const note = document.createElement("div");
      note.textContent = notice;
      note.setAttribute("role", "status");
      note.style.cssText = "position:fixed;left:50%;top:40%;transform:translate(-50%,-50%);z-index:1000;" +
        "padding:16px 24px;border-radius:8px;background:rgba(0,0,0,.85);color:#fff;font:16px system-ui,sans-serif;max-width:80vw;text-align:center";
      document.body.appendChild(note);
      // ("keeps failing": no params and no reload.)
      if (notice.startsWith("The graphics device keeps failing")) return;
      setTimeout(() => {
        const url = new URL(location.href);
        for (const [k, v] of Object.entries(params ?? {})) url.searchParams.set(k, v);
        location.replace(url.href);
      }, 1500);
    },
    ...pageEnv, // the page's clock, running state, hides and timers (runningtime.ts)
    reloads: {
      get() {
        try {
          return JSON.parse(sessionStorage.getItem(KEY) ?? "[]");
        } catch {
          return [];
        }
      },
      set(times) {
        try {
          sessionStorage.setItem(KEY, JSON.stringify(times));
        } catch {}
      },
    },
  };
}

let instance: GpuLoss | undefined;

/** The page's one GpuLoss (made at first use: tests make their own). */
export function gpuLoss(): GpuLoss {
  if (!instance) {
    instance = new GpuLoss(browserEnv());
    (globalThis as any).gpuRecovery = () => instance?.outcome;
  }
  return instance;
}
