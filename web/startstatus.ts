// What the page says while a game starts, when nothing else on the screen moves (issue 317: the
// Halo Trial's download bar sat full while its wasm compiled, then its splash stood still for 6 s
// on a fast machine, longer on a slow one, until the menu; a player took it for a hang).
//
// The stages, each from a real event, never a made-up percentage:
// - before the first frame (on the start screen, under its bar): the download (start.ts's bytes),
//   then "Compiling game code…" once the wasm module is all in, then "Starting game…" once it's
//   instantiated, until the program presents its first frame; with the seconds since the tap;
// - after the first frame: "Loading…" with the seconds since the last frame, once the program
//   has presented nothing new for STALL_MS (a splash held while it loads) and has read its files
//   within READ_MS (opfs.ts stats.reads: what it reads, from the network or the browser's copy):
//   a still screen without reads is the game's own (a logo shown for a time, a splash waiting
//   for a click), not ours to explain. Once shown it stays until the next frame (a load can
//   compute between reads); it ends for good once the program presents steadily or the player
//   gives input, or GIVE_UP_MS after the first frame.
// DOM-free (a clock passed in): startstatus_test.mjs drives it; start.ts shows it.

/** No new frame for this long after the first: the program may be loading behind a still screen. */
export const STALL_MS = 2000;
/** The program read its files this recently: it's loading. */
export const READ_MS = 1500;
/** Presents this close together (ms) count as steady: the game is under way, the status ends. */
export const STEADY_FRAMES = 5;
export const STEADY_WINDOW_MS = 1000;
/** After the first frame, the status ends by this time whatever happens. */
export const GIVE_UP_MS = 180000;

export type Stage = "download" | "compile" | "start" | "running" | "loading" | "done";

export interface StatusView {
  stage: Stage;
  /** The line to show (undefined: nothing). */
  text?: string;
  /** Seconds counted in `text` (since the tap, or since the last frame while loading). */
  secs?: number;
}

export class StartStatus {
  private stage: Stage = "download";
  private tapAt: number;
  private lastFrameAt: number | undefined;
  private firstFrameAt: number | undefined;
  /** Recent presents' times (the steady check). */
  private recent: number[] = [];
  /** The program's file reads so far, and when the count last moved. */
  private reads: number | undefined;
  private readAt = -Infinity;

  constructor(private now: () => number) {
    this.tapAt = now();
  }

  /** The wasm module is all downloaded: compiling. */
  wasmDone() {
    if (this.stage === "download") this.stage = "compile";
  }

  /** The module is instantiated: the program starts. */
  instantiated() {
    if (this.stage === "download" || this.stage === "compile") this.stage = "start";
  }

  /** The program presented a frame. */
  frame() {
    this.frames(this.count + 1);
  }

  /** Frames the program has presented so far (frames.ts framesShown), sampled: any new ones are
   * taken as presented now. */
  frames(n: number) {
    if (n <= this.count) return;
    const t = this.now();
    while (this.recent.length && t - this.recent[0]! > STEADY_WINDOW_MS) this.recent.shift();
    for (; this.count < n && this.recent.length < STEADY_FRAMES; this.count++) this.recent.push(t);
    this.count = n;
    this.firstFrameAt ??= t;
    this.lastFrameAt = t;
    if (this.stage === "done") return;
    this.stage = this.recent.length >= STEADY_FRAMES ? "done" : "running";
  }
  private count = 0;

  /** The player gave input after the first frame: the game has their attention; not ours to say. */
  input() {
    if (this.firstFrameAt !== undefined) this.stage = "done";
  }

  /** The program's file reads so far (opfs.ts stats.reads), sampled. */
  fileReads(n: number) {
    if (this.reads !== undefined && n !== this.reads) this.readAt = this.now();
    this.reads = n;
  }

  /** The status now. */
  view(): StatusView {
    const t = this.now();
    const since = (at: number) => Math.floor((t - at) / 1000);
    switch (this.stage) {
      case "download":
        return { stage: "download" };
      case "compile":
        return { stage: "compile", text: "Compiling game code…", secs: since(this.tapAt) };
      case "start":
        return { stage: "start", text: "Starting game…", secs: since(this.tapAt) };
      case "running":
      case "loading": {
        if (t - this.firstFrameAt! > GIVE_UP_MS) {
          this.stage = "done";
          return { stage: "done" };
        }
        const stalled = t - this.lastFrameAt! >= STALL_MS;
        const reading = t - this.readAt < READ_MS;
        this.stage = stalled && (reading || this.stage === "loading") ? "loading" : "running";
        return this.stage === "loading" ? { stage: "loading", text: "Loading…", secs: since(this.lastFrameAt!) } : { stage: "running" };
      }
      default:
        return { stage: "done" };
    }
  }

  get finished(): boolean {
    return this.stage === "done";
  }
}

/** The line as shown: the text and its seconds. */
export function statusLine(v: StatusView): string | undefined {
  return v.text === undefined ? undefined : v.secs ? `${v.text} ${v.secs} s` : v.text;
}
