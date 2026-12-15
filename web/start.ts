// The start screen of a hosted build (config.ts HOSTED): the game's name and a button. Starting
// takes a tap or click, which is also what lets audio start on iOS (audio.ts resumes its context
// on it). Then a progress bar shows the first start's download, the program's wasm module and the
// game files it reads as it starts: until it has drawn a frame and the downloads it waits for
// pause (a game may draw a blank frame before it loads anything), or the expected bytes are in.
// The background download after the first frame (opfs.ts) isn't counted.

import { unlockAudio } from "./audio.js";
import { framesShown } from "./frames.js";
import { StartStatus, statusLine, type Stage } from "./startstatus.js";

const CSS = `
#start { position: fixed; inset: 0; z-index: 10; display: flex; flex-direction: column;
  align-items: center; justify-content: center; gap: 18px; padding: 16px; background: #000;
  color: #ddd; font: 16px/1.4 system-ui, -apple-system, sans-serif; text-align: center; }
#start h1 { margin: 0; font-size: 26px; font-weight: 600; color: #fff; }
#start p { margin: 0; max-width: 34em; color: #aaa; }
#start button { font: inherit; font-size: 20px; padding: 14px 34px; border-radius: 10px;
  border: 1px solid #6a8; background: #1d3b2a; color: #fff; cursor: pointer; }
#start .bar { width: min(420px, 90vw); height: 10px; border-radius: 5px; background: #222;
  overflow: hidden; }
#start .fill { height: 100%; width: 0; background: #6c9; transition: width 0.2s; }
#start .bar.unknown .fill { width: 30%; animation: slide 1.2s linear infinite; }
@keyframes slide { from { transform: translateX(-100%); } to { transform: translateX(340%); } }
#start a { color: #8bd; }
#start p.small { font-size: 13px; color: #888; }
#startstatus { position: fixed; right: 12px; bottom: 12px; z-index: 9; pointer-events: none;
  padding: 4px 10px; border-radius: 12px; background: rgba(0, 0, 0, 0.6); color: #ddd;
  font: 13px/1.4 system-ui, -apple-system, sans-serif; }
#startstatus[hidden] { display: none; }
/* Where loading.ts's network "Loading…" shows, and instead of it: one line, with the seconds. */
body.startstatus #loading { display: none; }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0);
  white-space: nowrap; }
`;

/** What a screen reader hears at each stage (startstatus.ts), once per stage. */
const SPOKEN: Record<Stage, string> = {
  download: "Downloading the game", compile: "Compiling game code", start: "Starting game",
  running: "", loading: "Loading", done: "",
};

/** Other features' additions to the start screen (buttons such as saves or offline play): each
 * is called with the screen's element when it shows its start button, and may append to it
 * (the program is the page's ?exe). */
export const startScreenHooks: ((screen: HTMLElement) => void)[] = [];

/** Downloads paused this long after the first frame: the game is under way. */
const QUIET_MS = 1500;
/** At most this long after the first frame. */
const MAX_WAIT_MS = 20000;

export class StartScreen {
  private dom = document.createElement("div");
  private bar = document.createElement("div");
  private fill = document.createElement("div");
  private text = document.createElement("p");
  private total: number | undefined;
  private wasm = 0;
  private files = 0;
  /** When the program drew its first frame, and when the last file bytes came. */
  private frameAt: number | undefined;
  private filesAt = 0;
  private timer: number | undefined;
  /** The stages after the download (startstatus.ts): under the bar until the first frame, then
   * in a corner over the game while it loads behind a still screen. */
  private status: StartStatus | undefined;
  private pill = document.createElement("div");
  private spoken = document.createElement("div");
  private said: Stage | undefined;
  private wasmTotal: number | undefined;
  private statusTimer: number | undefined;

  constructor(private title: string) {
    const style = document.createElement("style");
    style.textContent = CSS;
    document.head.appendChild(style);
    this.dom.id = "start";
    const h1 = document.createElement("h1");
    h1.textContent = title;
    this.dom.appendChild(h1);
    document.body.appendChild(this.dom);
  }

  /** Waits for the tap or click that starts the game. `note`: a line under the button, and
   * `small`, one in small print under it. */
  tap(note: string, small?: string): Promise<void> {
    const button = document.createElement("button");
    button.textContent = "Tap to start";
    if (!matchMedia("(pointer: coarse)").matches) button.textContent = "Click to start";
    const line = document.createElement("p");
    line.textContent = note;
    const fine = document.createElement("p");
    fine.className = "small";
    fine.textContent = small ?? "";
    const back = document.createElement("p");
    back.innerHTML = `<a href="./">All games</a> · <a href="credits.html">Credits and licences</a>`;
    this.dom.append(button, line, ...(small ? [fine] : []), back);
    for (const hook of startScreenHooks) hook(this.dom);
    button.focus();
    return new Promise((ok) => {
      button.onclick = () => {
        // In the gesture itself: iOS lets audio start only here.
        unlockAudio();
        button.remove();
        line.remove();
        fine.remove();
        back.remove();
        ok();
      };
    });
  }

  /** Show the download: `total` bytes expected before the first frame, if known (`wasm` of them
   * the program's module). */
  downloading(total: number | undefined, wasm?: number) {
    this.total = total;
    this.wasmTotal = wasm;
    this.status = new StartStatus(() => performance.now());
    this.pill.id = "startstatus";
    this.pill.hidden = true;
    this.pill.setAttribute("aria-hidden", "true");
    this.spoken.className = "sr-only";
    this.spoken.setAttribute("role", "status");
    this.spoken.setAttribute("aria-live", "polite");
    document.body.append(this.pill, this.spoken);
    this.statusTimer = setInterval(() => {
      this.status!.frames(framesShown());
      this.showStatus();
      if (this.status!.finished) {
        clearInterval(this.statusTimer);
        this.pill.remove();
        this.spoken.remove();
        document.body.classList.remove("startstatus");
      }
    }, 250);
    this.bar.className = total ? "bar" : "bar unknown";
    this.fill.className = "fill";
    this.bar.appendChild(this.fill);
    this.text.textContent = "Starting…";
    this.dom.append(this.bar, this.text);
    this.show();
  }

  /** Bytes of the wasm module received so far. */
  wasmBytes(n: number) {
    this.wasm = n;
    if (this.wasmTotal && n >= this.wasmTotal) this.status?.wasmDone();
    this.show();
  }

  /** The module is compiled and instantiated: the program starts. */
  instantiated() {
    this.status?.wasmDone();
    this.status?.instantiated();
    this.show();
  }

  /** The program's file reads so far (opfs.ts stats.reads). */
  fileReads(n: number) {
    this.status?.fileReads(n);
  }

  /** Bytes of game files fetched so far, and requests under way. */
  fileBytes(n: number, inflight: number) {
    if (n !== this.files || inflight > 0) this.filesAt = performance.now();
    this.files = n;
    this.show();
  }

  /** The game drew its first frame: the screen goes once the download pauses for a moment, or
   * has all the bytes expected, or after a while in any case (a game streaming a movie). */
  frame() {
    this.status?.frames(Math.max(1, framesShown()));
    if (this.frameAt !== undefined) return;
    this.frameAt = this.filesAt = performance.now();
    this.timer = setInterval(() => {
      const now = performance.now();
      const all = this.total !== undefined && this.wasm + this.files >= this.total;
      if (all || now - this.filesAt > QUIET_MS || now - this.frameAt! > MAX_WAIT_MS) this.done();
    }, 100);
  }

  private show() {
    if (this.stopped) return;
    this.speak();
    // Past the download: the stage, with the seconds since the tap.
    const stage = this.status && statusLine(this.status.view());
    if (stage && this.frameAt === undefined) {
      if (this.total) this.fill.style.width = "100%";
      this.text.textContent = stage;
      return;
    }
    const got = this.wasm + this.files;
    const mb = (n: number) => (n / 2 ** 20).toFixed(1);
    if (this.total) {
      this.fill.style.width = `${Math.min(100, (100 * got) / this.total).toFixed(1)}%`;
      this.text.textContent = got ? `Downloading: ${mb(Math.min(got, this.total))} of ${mb(this.total)} MB` : "Starting…";
    } else {
      this.text.textContent = got ? `Downloading: ${mb(got)} MB` : "Starting…";
    }
  }

  /** The status each tick: under the bar before the first frame, in the corner after it. */
  private showStatus() {
    if (this.dom.isConnected && this.frameAt === undefined) return this.show();
    if (this.stopped) return;
    const v = this.status!.view();
    const text = this.dom.isConnected ? undefined : statusLine(v);
    this.pill.hidden = text === undefined;
    document.body.classList.toggle("startstatus", !this.pill.hidden);
    if (text !== undefined && this.pill.textContent !== text) this.pill.textContent = text;
    this.speak();
  }

  /** The stage to a screen reader, once each (not the seconds, which tick). */
  private speak() {
    const stage = this.status?.view().stage;
    if (stage === undefined || stage === this.said || !SPOKEN[stage]) return;
    this.said = stage;
    this.spoken.textContent = SPOKEN[stage];
  }

  /** Bytes received since the tap (the module and the game files the start waits for), and the
   * bytes expected before the first frame (0: unknown): the event beacon's (beacon.ts). */
  get received(): [number, number] {
    return [this.wasm + this.files, this.total ?? 0];
  }

  /** Called once, when the screen goes (the game is under way). */
  onDone: (() => void) | undefined;

  /** Out of the way (globalThis.startDone: the bytes fetched by then, for test harnesses). */
  done() {
    clearInterval(this.timer);
    // (A failure stays up: the player reads why the game stopped, issue 1795.)
    if (this.stopped || !this.dom.isConnected) return;
    this.dom.remove();
    this.onDone?.();
    (globalThis as any).startDone = { wasm: this.wasm, files: this.files, stats: (globalThis as any).fileStats };
  }

  /** Called once, when a failure is shown (the beacon records the crash). */
  onFailed: (() => void) | undefined;

  /** A failure the worker reported (host.ts report "fail"): shown, unless it is the game's own
   * fatal error box ("kind":"fatal", worker.ts), which keeps the run going and shows itself. */
  workerFailed(json: string) {
    if (/"kind":"fatal"/.test(json)) return;
    this.failed(`The game stopped: ${json.slice(0, 300)}`);
  }

  /** A failure before the game could start (also after its first frame, while the screen shows). */
  private stopped = false;
  failed(text: string) {
    if (this.stopped || !this.dom.isConnected) return;
    this.stopped = true;
    clearInterval(this.statusTimer);
    clearInterval(this.timer);
    this.onFailed?.();
    this.pill.remove();
    document.body.classList.remove("startstatus");
    this.bar.remove();
    this.text.textContent = text;
    if (!this.text.isConnected) this.dom.appendChild(this.text);
  }
}
