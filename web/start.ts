// The start screen of a hosted build (config.ts HOSTED): the game's name and a button. Starting
// takes a tap or click, which is also what lets audio start on iOS (audio.ts resumes its context
// on it). Then a progress bar shows the first start's download, the program's wasm module and the
// game files it reads as it starts: until it has drawn a frame and the downloads it waits for
// pause (a game may draw a blank frame before it loads anything), or the expected bytes are in.
// The background download after the first frame (opfs.ts) isn't counted.

import { unlockAudio } from "./audio.js";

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
`;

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

  /** Show the download: `total` bytes expected before the first frame, if known. */
  downloading(total: number | undefined) {
    this.total = total;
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
    this.show();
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
    const got = this.wasm + this.files;
    const mb = (n: number) => (n / 2 ** 20).toFixed(1);
    if (this.total) {
      this.fill.style.width = `${Math.min(100, (100 * got) / this.total).toFixed(1)}%`;
      this.text.textContent = got ? `Downloading: ${mb(Math.min(got, this.total))} of ${mb(this.total)} MB` : "Starting…";
    } else {
      this.text.textContent = got ? `Downloading: ${mb(got)} MB` : "Starting…";
    }
  }

  /** Out of the way (globalThis.startDone: the bytes fetched by then, for test harnesses). */
  done() {
    clearInterval(this.timer);
    if (!this.dom.isConnected) return;
    this.dom.remove();
    (globalThis as any).startDone = { wasm: this.wasm, files: this.files, stats: (globalThis as any).fileStats };
  }

  /** A failure before the game could start. */
  private stopped = false;
  failed(text: string) {
    if (this.stopped || !this.dom.isConnected) return;
    this.stopped = true;
    this.bar.remove();
    this.text.textContent = text;
    if (!this.text.isConnected) this.dom.appendChild(this.text);
  }
}
