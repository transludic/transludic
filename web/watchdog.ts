// The telemetry's watchdog (telemetry.ts): a worker of its own, so it runs while the page's main
// thread is blocked. The page sends it a beat every second; when the beats stop for
// BLOCKED_MS while the page was showing, it posts a "pageBlocked" sample itself (the page's own
// posts stop with its main thread), with the guest threads' latest winapi calls read straight
// from the program's memory (host.ts last_calls), again every REPEAT_MS while it lasts, and a
// "pageResumed" when the beats come back. It is started only once the page may post (telemetry.ts:
// at a hosted session's tap), and {stop} (the start screen's "Turn off") ends its posts for good.

const BLOCKED_MS = 8000;
const REPEAT_MS = 15000;

type Init = { url: string; session: string; origin: number };
type Threads = { buffer: SharedArrayBuffer; addr: number; slots: number };

let init: Init | undefined;
let threads: Threads | undefined;
let lastBeat = 0;
let visible = true;
let blockedSince = 0;
let reported = 0;
let stopped = false;

/** The page's clock (its performance.now()), from this worker's. */
const pageNow = () => (init ? performance.timeOrigin + performance.now() - init.origin : performance.now());

function threadCalls(): object[] {
  if (!threads) return [];
  const words = new Uint32Array(threads.buffer, threads.addr, threads.slots * 8);
  const STATES = ["running", "turn", "blocked"];
  const out = [];
  for (let i = 0; i < threads.slots; i++) {
    const w = (k: number) => Atomics.load(words, i * 8 + k);
    const thread = w(0);
    if (!thread) continue;
    const [name, len] = [w(1), w(2)];
    const fn = len && len < 128 ? new TextDecoder().decode(new Uint8Array(threads.buffer, name, len).slice()) : "";
    out.push({ thread, fn, ret: w(3).toString(16), calls: w(4), state: STATES[w(5)] ?? w(5), spins: w(6) });
  }
  return out;
}

function post(sample: Record<string, unknown>) {
  if (!init || stopped) return;
  const body = JSON.stringify({ session: init.session, samples: [{ t: Math.round(pageNow()), ...sample }] });
  fetch(init.url, { method: "POST", body }).catch(() => {});
}

onmessage = (e: MessageEvent) => {
  const m = e.data;
  if (m.stop) stopped = true;
  if (m.init) init = m.init;
  if (m.threads) threads = m.threads;
  if (m.beat !== undefined) {
    if (blockedSince) post({ kind: "pageResumed", blockedMs: Math.round(pageNow() - blockedSince) });
    [lastBeat, visible, blockedSince, reported] = [m.beat, m.visible, 0, 0];
  }
};

setInterval(() => {
  if (!init || !lastBeat || !visible) return;
  const since = pageNow() - lastBeat;
  if (since < BLOCKED_MS) return;
  if (!blockedSince) blockedSince = lastBeat;
  if (reported && pageNow() - reported < REPEAT_MS) return;
  reported = pageNow();
  post({ kind: "pageBlocked", sinceBeatMs: Math.round(since), threads: threadCalls() });
}, 1000);
