// Telemetry: the page's own measurements, posted as batches ({session, samples}) to a server
// that keeps them.
// - The dev server (?telemetry): to its /__telemetry, which appends them to a file. For measuring
//   on devices with no debugger to attach, such as an iPad. Nothing is sent without the
//   parameter, and a server without the endpoint just ignores the posts.
// - A hosted build with a telemetry endpoint (config.ts TELEMETRY_URL; publish/cloudflare/): every
//   visitor who hasn't opted out (telemetryAllowed) sends crash and error reports; a random
//   fraction of sessions (`sampled`, telemetrySampled) also frame statistics, marks and the
//   program's log. Nothing is posted before the start screen's tap (`release`), so the notice there
//   (telemetryNotice), which says so, can turn it off first; input recordings are never sent.
//   ?telemetry samples a hosted session only in a browser whose visitor allowed it with the
//   notice's control (stored): someone else's link turns nothing on.

type Sample = Record<string, unknown>;

/** Every SUMMARY_MS: frame statistics, the program's log since the last one, and a post. */
const SUMMARY_MS = 5000;

export interface TelemetryOptions {
  /** A hosted build's visitor telemetry: held until `release`, no input samples, and only
   * CRASH_KINDS unless `sampled`. */
  hosted?: boolean;
  /** Everything (frame statistics, marks, the log): always off a hosted build. */
  sampled?: boolean;
  /** More fields for the start sample (the build, the program's variant). */
  start?: Record<string, unknown>;
}

/** What an unsampled hosted session sends: its start, its failures (and the log before each),
 * stalls, which graphics backend it got, and the table of features winapi faked for the program
 * ("faked", testrun.ts: kind, area, what and a count each; no input, nothing the player typed),
 * which the catalog's scorecard reads for every session, not a sample (C5); and the page's own
 * failures gpuloss.ts reports (gpu-blocked: no usable GPU; unhandledrejection); and DLLs that
 * failed to load (load-failure). */
const CRASH_KINDS = new Set(["start", "fail", "error", "stall", "static", "interp-entry", "load-failure", "webgpu", "gpucheck", "d3d9", "webgl", "log", "faked", "gpu-blocked", "unhandledrejection"]);
/** A hosted session's failure reports at most (a program failing in a loop). */
const MAX_CRASHES = 50;
/** The failure kinds MAX_CRASHES counts (each also takes the log's tail with it). */
const COUNTED = new Set(["fail", "error", "load-failure", "unhandledrejection"]);
/** The program's log sent with a hosted session's failure: its last this many characters. */
const CRASH_LOG = 4096;
/** A post's body at most (keepalive's limit is 64 KiB, as is the telemetry server's). */
const MAX_POST = 60000;
/** The page's parameters a hosted session reports (others may carry anything). */
const HOSTED_PARAMS = ["exe", "res", "d3d9", "gpucheck", "scale", "2d", "cov", "telemetry"];

export class Telemetry {
  private queue: Sample[] = [];
  readonly session = Math.random().toString(36).slice(2, 10);
  private readonly hosted: boolean;
  private sampled: boolean;
  /** Hosted: no post until the start screen's tap (release); off: nothing at all (disable). */
  private held: boolean;
  private off = false;
  private crashes = 0;
  /** The unhandled rejections' signatures already sent (gpuloss.ts watchRejections): a
   * rejection in a loop is one report, not one per turn (issue 1826). */
  private rejections = new Set<string>();
  /** Called with each failure sample (the coverage upload posts what ran before it). */
  onFail: (() => void) | undefined;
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
  /** Called before the last post, when the tab goes away (testrun.ts: the faked features). */
  beforeFinal: (() => void) | undefined;

  constructor(private readonly url: string, options: TelemetryOptions = {}) {
    this.hosted = !!options.hosted;
    this.sampled = !this.hosted || !!options.sampled;
    this.held = this.hosted;
    this.push({
      kind: "start",
      ua: navigator.userAgent,
      dpr: devicePixelRatio,
      // (Hosted: not the screen's size, which with the rest would single out a device.)
      ...(this.hosted ? {} : { screen: [screen.width, screen.height] }),
      viewport: [innerWidth, innerHeight],
      cores: navigator.hardwareConcurrency,
      isolated: crossOriginIsolated,
      params: this.hosted ? hostedParams() : location.search,
      // Since navigation started, so the first marks include the page's own loading.
      loadedMs: Math.round(performance.now()),
      ...(this.hosted ? { sampled: this.sampled } : {}),
      ...options.start,
    });
    addEventListener("error", (e) => this.push({ kind: "error", message: String(e.message), at: `${e.filename}:${e.lineno}` }));
    // (Unhandled rejections: gpuloss.ts watchRejections sends each once, as "unhandledrejection",
    // so not here as an "error" too: issue 1826.)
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
    // The watchdog posts by itself, so it starts only when the page's own posts may: at once for
    // the dev server's ?telemetry, at the tap (release) for a hosted session (issue 335).
    if (!this.held) this.startWatchdog();
    // The last window, when the tab goes away (sendBeacon survives the page closing).
    addEventListener("pagehide", () => {
      this.beforeFinal?.();
      this.summarize(false);
      this.post(true);
    });
  }

  /** Hosted: the visitor started the game (the start screen's tap) without turning telemetry
   * off: what is queued goes now, and from then on as it comes. `start`: fields for the start
   * sample. */
  release(start: Record<string, unknown> = {}): void {
    if (this.off || !this.held) return;
    this.held = false;
    this.startWatchdog();
    // What was decided at the tap (the program's variant): in the start sample, not sent yet.
    const first = this.queue.find((s) => s["kind"] === "start");
    if (first) Object.assign(first, start);
    void this.post(false);
  }

  /** Whether this session sends everything (frame statistics, marks, the log). */
  get sendsLog(): boolean {
    return this.sampled && !this.off;
  }

  /** Hosted, before the tap: the visitor allowed the log for this session (the notice's control
   * on a ?telemetry link). What was dropped before (marks) stays dropped; the log is all kept. */
  sampleThis(): void {
    if (!this.held) return;
    this.sampled = true;
    const first = this.queue.find((s) => s["kind"] === "start");
    if (first) first["sampled"] = true;
  }

  /** The visitor turned telemetry off: nothing queued or later is sent. */
  disable(): void {
    this.off = true;
    this.queue = [];
    this.log = "";
    // Its own posts stop too (issue 335).
    this.watchdog?.postMessage({ stop: true });
    this.watchdog?.terminate();
    this.watchdog = undefined;
  }

  /** The watchdog worker (watchdog.ts), told where to post, with the page's beats from now on. */
  private startWatchdog(): void {
    if (this.watchdog || this.off) return;
    try {
      this.watchdog = new Worker(new URL("./watchdog.js", import.meta.url), { type: "module" });
      this.watchdog.postMessage({ init: { url: new URL(this.url, location.href).href, session: this.session, origin: performance.timeOrigin } });
      if (this.threadSlots) this.watchdog.postMessage({ threads: this.threadSlots });
      const beat = () => this.watchdog?.postMessage({ beat: performance.now(), visible: document.visibilityState === "visible" });
      beat();
      setInterval(beat, 1000);
      document.addEventListener("visibilitychange", beat);
    } catch {
      // No watchdog: the page's own reports only.
    }
  }
  /** Where the threads' latest-call slots are, kept for a watchdog started later. */
  private threadSlots: { buffer: SharedArrayBuffer; addr: number; slots: number } | undefined;

  /** Whether the visitor left it on (it may still be held). */
  get enabled(): boolean {
    return !this.off;
  }

  /** Whether posts go out (not held, not turned off). */
  get sending(): boolean {
    return !this.off && !this.held;
  }

  /** A point on the start-up timeline (`ms`, if given, is a duration measured elsewhere). */
  mark(name: string, ms?: number): void {
    this.push({ kind: "mark", name, ...(ms === undefined ? {} : { ms: Math.round(ms) }) });
  }

  /** The guest threads' latest-call slots (host.ts last_calls), for the watchdog to read. */
  threads(buffer: ArrayBufferLike, addr: number, slots: number): void {
    if (!(buffer instanceof SharedArrayBuffer)) return;
    this.threadSlots = { buffer, addr, slots };
    this.watchdog?.postMessage({ threads: this.threadSlots });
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
    if (n && this.sampled) {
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
    // (Unsampled: kept, for the next failure's report: push.)
    if (this.log && this.sampled) {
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
    if (this.off) return;
    const kind = String(sample["kind"]);
    if (kind === "unhandledrejection") {
      const signature = String(sample["signature"] ?? `${sample["message"]} @ ${sample["at"]}`);
      if (this.rejections.has(signature)) return;
      // Past the cap nothing more is sent, so nothing more is kept: a loop whose text varies
      // would otherwise grow the set without bound (iPad memory).
      if (this.rejections.size >= MAX_CRASHES || (this.hosted && this.crashes >= MAX_CRASHES)) return;
      this.rejections.add(signature);
    }
    if (this.hosted) {
      // Never the input recording (a dev feature), and only crash reports unless sampled.
      if (kind === "input" || kind === "coverage" || (!this.sampled && !CRASH_KINDS.has(kind))) return;
      if (COUNTED.has(kind)) {
        if (this.crashes++ >= MAX_CRASHES) return;
        // What the program logged before it: its tail (a sampled session sends all of it anyway).
        if (!this.sampled && this.log) {
          this.queue.push({ t: Math.round(performance.now()), kind: "log", text: this.log.slice(-CRASH_LOG) });
          this.log = "";
        }
      }
    }
    this.queue.push({ t: Math.round(performance.now()), ...sample });
    if (kind === "fail") this.onFail?.();
  }

  private post(final: boolean): Promise<void> | undefined {
    if (!this.queue.length || this.off || this.held) return;
    const batches = this.hosted ? batched(this.session, this.queue) : [JSON.stringify({ session: this.session, samples: this.queue })];
    this.queue = [];
    if (final) {
      for (const body of batches) navigator.sendBeacon(this.url, body);
      return;
    }
    // keepalive (so a post survives navigation) only takes bodies under 64 KiB. (A string body is
    // text/plain: another origin's server gets it without a CORS preflight.)
    return Promise.all(batches.map((body) => fetch(this.url, { method: "POST", body, keepalive: body.length < MAX_POST }).then(() => {}, () => {}))).then(() => {});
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

/** The samples as posts of at most MAX_POST bytes each; a sample too large for one alone is sent
 * as its kind and time only. */
function batched(session: string, samples: Sample[]): string[] {
  const posts: string[] = [];
  let parts: string[] = [];
  let size = 0;
  const head = `{"session":${JSON.stringify(session)},"samples":[`;
  const flush = () => {
    if (parts.length) posts.push(head + parts.join(",") + "]}");
    parts = [];
    size = 0;
  };
  for (const s of samples) {
    let text = JSON.stringify(s);
    if (text.length > MAX_POST - head.length - 2) text = JSON.stringify({ t: s["t"], kind: s["kind"], dropped: "too large" });
    if (size + text.length + 1 > MAX_POST - head.length - 2) flush();
    parts.push(text);
    size += text.length + 1;
  }
  flush();
  return posts;
}

/** The page's parameters a hosted session reports (HOSTED_PARAMS), as a query string. */
function hostedParams(): string {
  const all = new URLSearchParams(location.search);
  const kept = new URLSearchParams();
  for (const [k, v] of all) if (HOSTED_PARAMS.includes(k)) kept.append(k, v.slice(0, 64));
  const q = kept.toString();
  return q ? `?${q}` : "";
}

/** localStorage's key for a visitor's choice: "off" (no telemetry from this browser). (An older
 * "logs" there, a grant for every ?telemetry link, grants nothing now: issue 1826.) */
const OPT_OUT_KEY = "theseus-telemetry";
/** localStorage's key for the links the visitor allowed (the notice's "Allow"): a JSON list of
 * linkKey, so the grant covers the link it was asked on, as the notice says, and no other. */
const LINKS_KEY = "theseus-telemetry-links";
/** The links kept allowed at most (the oldest go first). */
const MAX_LINKS = 20;

function storage(): Storage | undefined {
  try {
    return localStorage;
  } catch {
    return undefined;
  }
}

/** A link, as its grant is kept: its parameters, sorted (?telemetry's value, the game, ?cov...). */
export function linkKey(params: URLSearchParams): string {
  const p = new URLSearchParams(params);
  p.delete("notelemetry");
  p.sort();
  return p.toString();
}

function allowedLinks(): string[] {
  try {
    const v = JSON.parse(storage()?.getItem(LINKS_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((k): k is string => typeof k === "string") : [];
  } catch {
    return [];
  }
}

function choice(): string | null {
  try {
    return storage()?.getItem(OPT_OUT_KEY) ?? null;
  } catch {
    return null;
  }
}

/** Whether a hosted session also sends frame statistics, marks and the program's log: a random
 * `fraction` of sessions (`random` below it), or one opened with a ?telemetry link whose asking
 * the visitor allowed in this browser before (allowLinkLogs, stored). The parameter alone does
 * nothing, so a link someone else shares never turns on log upload. */
export function telemetrySampled(params: URLSearchParams, fraction: number, random = Math.random()): boolean {
  return (params.has("telemetry") && linkAllowed(params)) || random < fraction;
}

/** Whether this browser's visitor allowed this link (`params`) to send what it asks for
 * (?telemetry, ?cov=1): the notice's "Allow" on it, stored until "Turn off". Another link,
 * even another ?telemetry one, isn't. */
export function linkAllowed(params: URLSearchParams): boolean {
  return choice() !== "off" && allowedLinks().includes(linkKey(params));
}

/** What a link asks this browser to send beyond the usual ("?telemetry": the full log; "?cov=1":
 * the coverage build's report of the code that ran), as the notice's sentence; "" if nothing. */
export function linkAsk(params: URLSearchParams): string {
  const asks: [string, string][] = [];
  if (params.has("telemetry")) asks.push(["?telemetry", "the full log and performance statistics"]);
  if (params.get("cov") === "1") asks.push(["?cov=1", "which parts of the game's code ran (a slower build that records it)"]);
  if (!asks.length) return "";
  return `This link (${asks.map((a) => a[0]).join(", ")}) asks to send ${asks.map((a) => a[1]).join(", and ")} from every session opened with it in this browser. `;
}

/** The notice's "Allow": this link (`params`, linkAsk) gets what it asks for, from every session
 * opened with it in this browser, until "Turn off". */
export function allowLinkLogs(params: URLSearchParams): void {
  const key = linkKey(params);
  const links = [...allowedLinks().filter((k) => k !== key), key].slice(-MAX_LINKS);
  try {
    storage()?.setItem(LINKS_KEY, JSON.stringify(links));
  } catch {}
}

/** The start screen's sentence about telemetry: what is sent, from which sessions, and what the
 * log holds. `on`: telemetry runs (off: by the visitor's choice); `sampled`: this session sends the
 * log; `byLink`: because of an allowed ?telemetry link; `fraction`: of sessions sampled at random;
 * `coverage`: the percentage of visitors who run this game's coverage variant (coverage.ts), 0 for
 * a build or game without one. */
export function noticeText(s: { on: boolean; sampled: boolean; byLink: boolean; fraction: number; coverage?: number; events?: boolean; telemetry?: boolean }): string {
  const coverage = s.coverage ?? 0;
  // `events`: the build's event beacon (beacon.ts) counts this visit; `telemetry` false: a build
  // with the beacon but no telemetry server, whose notice is the beacon's sentence alone.
  const telemetry = s.telemetry ?? true;
  if (!s.on) {
    if (!telemetry) return "Anonymous counts are off for this browser. ";
    const what = ["Crash reports", "logs", ...(coverage > 0 ? ["code coverage"] : []), ...(s.events ? ["anonymous counts"] : [])];
    return `${what.slice(0, -1).join(", ")} and ${what[what.length - 1]} are off for this browser. `;
  }
  if (!telemetry) return s.events ? `This page ${EVENTS_SENTENCE}` : "";
  const pct = `${+(s.fraction * 100).toFixed(1)}%`;
  const log = "the game's full log (the text the game and the emulator print: files it opens, settings, warnings and errors)";
  const extra = s.byLink
    ? `This session sends ${log} and performance statistics, because this browser allowed it for this link. `
    : s.sampled
      ? `This session is one of a random ${pct} that also send ${log} and performance statistics. `
      : s.fraction > 0
        ? `A random ${pct} of sessions also send ${log} and performance statistics. `
        : "";
  const cov = coverage > 0 ? `A random ${+coverage.toFixed(1)}% of visitors also run a slower build of the game that uploads which parts of its code ran: no personal data and no log. ` : "";
  const events = s.events ? `It also ${EVENTS_SENTENCE}` : "";
  return `This page sends crash reports, with the end of the game's log, to help fix bugs. ${extra}${cov}${events}Never your keystrokes or saved games. `;
}

/** The event beacon's sentence (beacon.ts), after "This page " or "It also ". */
const EVENTS_SENTENCE = "counts how far each visit gets (page opened, game started, loaded or left, with the bytes downloaded, the country, the browser and whether it has a touch screen), with no identifier and no IP address kept. ";

/** Whether a hosted page may send telemetry: not after ?notelemetry (which also turns it off for
 * the next visits), the start screen's "Turn off" (both stored in localStorage), or a browser
 * asking sites not to track (Global Privacy Control, Do Not Track). */
export function telemetryAllowed(params: URLSearchParams): boolean {
  const store = storage();
  if (params.has("notelemetry")) {
    try {
      store?.setItem(OPT_OUT_KEY, "off");
    } catch {}
    return false;
  }
  try {
    if (store?.getItem(OPT_OUT_KEY) === "off") return false;
  } catch {}
  const nav = navigator as Navigator & { globalPrivacyControl?: boolean };
  return !(nav.globalPrivacyControl === true || nav.doNotTrack === "1");
}

/** The start screen's lines about telemetry (noticeText), with a link that turns it off (or, when
 * off by the visitor's choice, back on from the next start); on a ?telemetry or ?cov=1 link, a
 * second that allows such links to send what they ask for from this browser (linkAsk). Returns the line, to remove at the tap.
 * `fraction`: of sessions sampled at random (config.ts TELEMETRY_FRAMES); `coverage`: the
 * percentage of visitors who run this game's coverage variant, or 0. */
export function telemetryNotice(screen: HTMLElement, telemetry: Telemetry | undefined, fraction: number, coverage = 0, events: "on" | "off" | "" = "", hasTelemetry = true): HTMLElement {
  const line = document.createElement("p");
  line.className = "small";
  line.id = "telemetry-notice";
  const link = document.createElement("a");
  link.href = "#";
  const params = new URLSearchParams(location.search);
  // `events`: the build's event beacon (beacon.ts) runs ("on"), is off for this browser ("off"), or
  // the build has none (""). "Turn off" stores the same choice, which the beacon reads before every
  // post. `hasTelemetry` false: a build with the beacon but no telemetry server, whose notice is
  // about the beacon only.
  const show = (on: boolean) => {
    link.textContent = on ? "Turn off" : "Turn on";
    const byLink = on && params.has("telemetry") && linkAllowed(params);
    line.replaceChildren(noticeText({ on, sampled: on && !!telemetry?.sendsLog, byLink, fraction, coverage, events: events !== "", telemetry: hasTelemetry }), link);
    // (The control a ?telemetry or ?cov=1 link needs: the parameter alone turns nothing on.)
    const ask = linkAsk(params);
    if (on && ask && !linkAllowed(params)) {
      const allow = document.createElement("a");
      allow.href = "#";
      allow.id = "telemetry-allow";
      allow.textContent = "Allow";
      allow.onclick = (e) => {
        e.preventDefault();
        allowLinkLogs(params);
        if (params.has("telemetry")) telemetry?.sampleThis();
        show(true);
      };
      line.append(document.createElement("br"), ask, allow);
    }
  };
  link.onclick = (e) => {
    e.preventDefault();
    const store = storage();
    if (link.textContent === "Turn off") {
      telemetry?.disable();
      try {
        store?.setItem(OPT_OUT_KEY, "off");
        store?.removeItem(LINKS_KEY);
      } catch {}
      show(false);
    } else {
      try {
        store?.removeItem(OPT_OUT_KEY);
      } catch {}
      link.remove();
      line.textContent = hasTelemetry ? "Crash reports are on from the next start." : "Anonymous counts are on from the next start.";
    }
  };
  // (Off by the browser's privacy setting rather than a choice made here: nothing to turn on.)
  const choseOff = (() => {
    try {
      return storage()?.getItem(OPT_OUT_KEY) === "off" || new URLSearchParams(location.search).has("notelemetry");
    } catch {
      return false;
    }
  })();
  const on = hasTelemetry ? !!telemetry : events === "on";
  if (on || choseOff) {
    show(on);
    screen.appendChild(line);
  }
  return line;
}
