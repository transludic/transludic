// Opt-in telemetry (?telemetry): the page's own measurements, posted to the server that serves
// the page, which can keep them (the dev server's /__telemetry appends them to a file). For
// measuring on devices with no debugger to attach, such as an iPad. Nothing is sent without the
// parameter, and a server without the endpoint just ignores the posts.

type Sample = Record<string, unknown>;

/** Every SUMMARY_MS: frame statistics, the program's log since the last one, and a post. */
const SUMMARY_MS = 5000;

export class Telemetry {
  private queue: Sample[] = [];
  private readonly session = Math.random().toString(36).slice(2, 10);
  /** Frame-to-frame intervals and the page's time per frame (drawing or replaying GL), in ms. */
  private intervals: number[] = [];
  private pageMs: number[] = [];
  /** The program's own work per frame in the worker, less its waits (host/src/wasm.rs). */
  private workerMs: number[] = [];
  private lastFrame = 0;
  private log = "";
  private wasmMemory: WebAssembly.Memory | undefined;
  /** What the page knows about the game when its frames stop (host.ts). */
  stall: (() => Record<string, unknown>) | undefined;
  /** The program's signs of life besides frames (host.ts heartbeat_counter): a static screen,
   * not a stall. */
  heartbeat: (() => number) | undefined;
  private lastBeat = 0;
  /** The watchdog worker (watchdog.ts): it reports a blocked main thread, which can't. */
  private watchdog: Worker | undefined;

  constructor(private readonly url: string) {
    this.push({
      kind: "start",
      ua: navigator.userAgent,
      dpr: devicePixelRatio,
      screen: [screen.width, screen.height],
      viewport: [innerWidth, innerHeight],
      cores: navigator.hardwareConcurrency,
      isolated: crossOriginIsolated,
      params: location.search,
      // Since navigation started, so the first marks include the page's own loading.
      loadedMs: Math.round(performance.now()),
    });
    addEventListener("error", (e) => this.push({ kind: "error", message: String(e.message), at: `${e.filename}:${e.lineno}` }));
    addEventListener("unhandledrejection", (e) => this.push({ kind: "error", message: String(e.reason) }));
    // A hidden tab's timers and frames slow down: mark it, so those windows aren't misread.
    document.addEventListener("visibilitychange", () => this.push({ kind: "visibility", state: document.visibilityState }));
    // Page zoom and resizes (rotation, Safari's bars): what the player actually sees.
    const viewport = () => {
      const v = visualViewport;
      this.push({ kind: "viewport", inner: [innerWidth, innerHeight], ...(v ? { scale: +v.scale.toFixed(3), visible: [Math.round(v.width), Math.round(v.height)], offset: [Math.round(v.offsetLeft), Math.round(v.offsetTop)] } : {}) });
    };
    visualViewport?.addEventListener("resize", viewport);
    addEventListener("resize", viewport);
    navigator.storage?.estimate?.().then((s) => this.push({ kind: "storage", usage: s.usage, quota: s.quota }));
    setInterval(() => this.summarize(), SUMMARY_MS);
    try {
      this.watchdog = new Worker(new URL("./watchdog.js", import.meta.url), { type: "module" });
      this.watchdog.postMessage({ init: { url: new URL(url, location.href).href, session: this.session, origin: performance.timeOrigin } });
      const beat = () => this.watchdog?.postMessage({ beat: performance.now(), visible: document.visibilityState === "visible" });
      beat();
      setInterval(beat, 1000);
      document.addEventListener("visibilitychange", beat);
    } catch {
      // No watchdog: the page's own reports only.
    }
    // The last window, when the tab goes away (sendBeacon survives the page closing).
    addEventListener("pagehide", () => {
      this.summarize(false);
      this.post(true);
    });
  }

  /** A point on the start-up timeline (`ms`, if given, is a duration measured elsewhere). */
  mark(name: string, ms?: number): void {
    this.push({ kind: "mark", name, ...(ms === undefined ? {} : { ms: Math.round(ms) }) });
  }

  /** The guest threads' latest-call slots (host.ts last_calls), for the watchdog to read. */
  threads(buffer: ArrayBufferLike, addr: number, slots: number): void {
    if (buffer instanceof SharedArrayBuffer) this.watchdog?.postMessage({ threads: { buffer, addr, slots } });
  }

  /** The program's memory, whose size each summary reports. */
  memory(memory: WebAssembly.Memory): void {
    this.wasmMemory = memory;
  }

  /** A failure the page handled, with what it was doing. */
  error(message: string, detail?: Record<string, unknown>): void {
    this.push({ kind: "error", message, ...detail });
    this.post(false);
  }

  /** A sample of the caller's own (testrun.ts), posted with the next batch, or now with `post`. */
  sample(sample: Sample, post = false): void {
    this.push(sample);
    if (post) void this.post(false);
  }

  /** Post what is queued now, and wait for the server to take it. */
  async flush(): Promise<void> {
    await this.post(false);
  }

  /** Text the program logged (the page's console). */
  write(text: string): void {
    this.log += text;
    if (this.log.length > 65536) this.log = this.log.slice(-32768);
  }

  /** A frame reached the screen; `pageMs` is what drawing it cost the page, `workerMs` what
   * computing it cost the worker, if the program reports it. */
  frame(pageMs: number, workerMs?: number): void {
    if (workerMs !== undefined && workerMs > 0) this.workerMs.push(workerMs);
    const now = performance.now();
    if (this.lastFrame) this.intervals.push(now - this.lastFrame);
    else {
      this.mark("first-frame");
      this.push({ kind: "memory", at: "first-frame", ...this.memoryStats() });
    }
    this.lastFrame = now;
    this.pageMs.push(pageMs);
  }

  private summarize(post = true): void {
    const n = this.intervals.length;
    // Signs of life since the last window (an unchanged frame, the message loop): the program is
    // alive on a static screen.
    const beat = this.heartbeat?.() ?? 0;
    const alive = beat !== this.lastBeat;
    this.lastBeat = beat;
    if (!n && this.lastFrame && document.visibilityState === "visible") {
      // No frame for a whole window while the page shows: the game is stuck, waiting or loading
      // ("stall"), or alive but not presenting ("static": its message loop runs; a menu that
      // draws nothing new, or a screen that stopped updating). Both with what the page knows, so
      // a quiet window is never an empty one.
      this.push({ kind: alive ? "static" : "stall", sinceFrameMs: Math.round(performance.now() - this.lastFrame), ...this.stall?.() });
    }
    if (n) {
      const sorted = [...this.intervals].sort((a, b) => a - b);
      const at = (q: number) => +sorted[Math.min(n - 1, Math.floor(q * n))].toFixed(1);
      const sum = this.intervals.reduce((a, b) => a + b, 0);
      this.push({
        kind: "frames",
        frames: n,
        fps: +((n * 1000) / sum).toFixed(1),
        p50: at(0.5),
        p95: at(0.95),
        max: at(1),
        pageAvg: +(this.pageMs.reduce((a, b) => a + b, 0) / this.pageMs.length).toFixed(2),
        pageMax: +Math.max(...this.pageMs).toFixed(2),
        ...percentiles("worker", this.workerMs),
        files: (globalThis as any).fileStats,
        audio: (globalThis as any).audioStats,
        memory: this.memoryStats(),
      });
    }
    this.intervals = [];
    this.pageMs = [];
    this.workerMs = [];
    if (this.log) {
      this.push({ kind: "log", text: this.log });
      this.log = "";
    }
    if (post) this.post(false);
  }

  /** MB: the program's wasm memory (its size: reserved, not all of it touched), how much of the
   * guest memory in it the program uses (the end of the highest part, runtime GUEST_TOP), and the
   * page's JavaScript heap where the browser says (Chrome; Safari reports neither the heap nor
   * the process). */
  private memoryStats(): Record<string, number> {
    const mb = (bytes: number) => Math.round(bytes / (1 << 20));
    const heap = (performance as any).memory;
    const guest = (globalThis as any).guestTopMB;
    return {
      ...(this.wasmMemory ? { wasm: mb(this.wasmMemory.buffer.byteLength) } : {}),
      ...(guest ? { guest } : {}),
      ...(heap ? { jsHeap: mb(heap.usedJSHeapSize) } : {}),
    };
  }

  private push(sample: Sample): void {
    this.queue.push({ t: Math.round(performance.now()), ...sample });
  }

  private post(final: boolean): Promise<void> | undefined {
    if (!this.queue.length) return;
    const body = JSON.stringify({ session: this.session, samples: this.queue });
    this.queue = [];
    if (final) navigator.sendBeacon(this.url, body);
    // keepalive (so a post survives navigation) only takes bodies under 64 KiB.
    else return fetch(this.url, { method: "POST", body, keepalive: body.length < 60000 }).then(() => {}, () => {});
  }
}

/** `{<name>Avg, <name>P50, <name>P95}` of `values` (ms), or nothing if there are none. */
function percentiles(name: string, values: number[]): Record<string, number> {
  if (!values.length) return {};
  const sorted = [...values].sort((a, b) => a - b);
  const at = (q: number) => +sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))].toFixed(2);
  const avg = values.reduce((a, b) => a + b, 0) / values.length;
  return { [`${name}Avg`]: +avg.toFixed(2), [`${name}P50`]: at(0.5), [`${name}P95`]: at(0.95) };
}
