// Loading as the player sees it: the measurements (globalThis.loadStats, for test harnesses, and
// console lines; a hosted build has no telemetry server) and a small "Loading…" indicator while
// the game waits on the network (io.ts posts `loading` once a read has waited 300 ms). The game's
// files download as it reads them, and the rest in the background after its first frame (opfs.ts).

/** What io.ts posts as `stats` (opfs.ts ProgramFiles.stats), the parts used here. */
interface FileStats {
  fetched: number;
  requests: number;
  fillFetched: number;
  fgInflight: number;
  netWaitMs: number;
  netWaits: number;
  noRange: boolean;
  fill: { have: number; total: number; done: boolean; started: boolean };
}

export const loadStats = {
  /** performance.now() of the start (a hosted build's tap), and ms from it to the first frame. */
  startAt: undefined as number | undefined,
  firstFrameMs: undefined as number | undefined,
  /** Bytes and requests fetched before the first frame. */
  firstFrameBytes: undefined as number | undefined,
  firstFrameRequests: undefined as number | undefined,
  /** The background download: bytes here and in all (decoded), its own bytes fetched, when done
   * (ms after the start). */
  fill: { have: 0, total: 0, fetched: 0, started: false, done: false, doneMs: undefined as number | undefined },
  /** The program's time waiting on the network, in all, and each wait the indicator showed for
   * ([ms after the start, how long, network-waiting ms in it]). */
  netWaitMs: 0,
  netWaits: 0,
  waits: [] as [number, number, number][],
  noRange: false,
};
(globalThis as any).loadStats = loadStats;

let last: FileStats | undefined;

/** The start (a hosted build's tap; else the page's start). */
export function started() {
  loadStats.startAt ??= performance.now();
}

/** The program's first frame. */
export function firstFrame() {
  if (loadStats.firstFrameMs !== undefined) return;
  const now = performance.now();
  loadStats.firstFrameMs = Math.round(now - (loadStats.startAt ?? 0));
  loadStats.firstFrameBytes = last?.fetched ?? 0;
  loadStats.firstFrameRequests = last?.requests ?? 0;
  console.log(`load: first frame ${loadStats.firstFrameMs} ms after the start, ${((last?.fetched ?? 0) / 2 ** 20).toFixed(1)} MB in ${last?.requests ?? 0} requests before it`);
}

/** The file worker's statistics (every 250 ms in a hosted build). */
export function fileStats(s: FileStats) {
  last = s;
  loadStats.netWaitMs = Math.round(s.netWaitMs);
  loadStats.netWaits = s.netWaits;
  loadStats.noRange = s.noRange;
  const f = loadStats.fill;
  f.have = s.fill.have;
  f.total = s.fill.total;
  f.started = s.fill.started;
  f.fetched = s.fillFetched;
  if (s.fill.done && !f.done) {
    f.done = true;
    f.doneMs = Math.round(performance.now() - (loadStats.startAt ?? 0));
    console.log(`load: background download done ${f.doneMs} ms after the start: ${(f.fetched / 2 ** 20).toFixed(1)} MB fetched by it, ` +
      `${(f.have / 2 ** 20).toFixed(1)} of ${(f.total / 2 ** 20).toFixed(1)} MB here`);
  }
}

const CSS = `
#loading { position: fixed; right: 12px; bottom: 12px; z-index: 9; padding: 4px 10px;
  border-radius: 12px; background: rgba(0, 0, 0, 0.6); color: #ddd; pointer-events: none;
  font: 13px/1.4 system-ui, -apple-system, sans-serif; opacity: 0; transition: opacity 0.2s; }
#loading.on { opacity: 1; }
`;
let el: HTMLElement | undefined;
let since: [number, number] | undefined;

/** The game is waiting on the network (a read waited over 300 ms), or not any more. Not over the
 * start screen, which shows the download itself. */
export function loading(on: boolean) {
  if (!el) {
    const style = document.createElement("style");
    style.textContent = CSS;
    document.head.appendChild(style);
    el = document.createElement("div");
    el.id = "loading";
    el.textContent = "Loading…";
    el.setAttribute("aria-live", "polite");
    document.body.appendChild(el);
  }
  const now = performance.now();
  if (on) {
    since = [now, last?.netWaitMs ?? 0];
    if (!document.getElementById("start")) el.classList.add("on");
    return;
  }
  el.classList.remove("on");
  if (!since) return;
  // (The indicator shows 300 ms into a wait.)
  const ms = Math.round(now - since[0] + 300);
  loadStats.waits.push([Math.round(since[0] - (loadStats.startAt ?? 0)), ms, Math.round((last?.netWaitMs ?? 0) - since[1])]);
  if (loadStats.waits.length > 200) loadStats.waits.shift();
  console.log(`load: waited about ${ms} ms on the network`);
  since = undefined;
}
