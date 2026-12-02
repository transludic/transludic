// Sound for the web host: plays the ring of 16-bit samples the program writes in wasm memory
// (host/src/wasm.rs AudioStream). An AudioWorklet reads the ring straight from the shared
// memory, so the worker, which never yields, doesn't have to hand anything over.
//
// Browsers start audio only from a user gesture (iOS Safari strictly), so the AudioContext is
// resumed on every tap, click or key until it runs. Until then the program's audio drains
// unheard at the real-time rate (see host::Drain).

// Counters at the ring's start, as i32 slots: bytes written, bytes read, page playing.
const WRITE = 0, READ = 1, RUNNING = 2;

const processor = `
class RingPlayer extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const { memory, counters, data, size, rate, channels } = options.processorOptions;
    this.counters = new Int32Array(memory, counters, 3);
    this.samples = new Int16Array(memory, data, size >> 1);
    this.size = size;
    this.channels = channels;
    this.frameBytes = 2 * channels;
    this.step = rate / sampleRate; // source frames per output frame
    this.pos = 0; // fraction of a source frame past the read counter
    this.stats = { frames: 0, audible: 0, underruns: 0 };
    this.lastReport = 0;
  }
  /** Sample c of the frame n frames past the read counter. */
  at(read, n, c) {
    return this.samples[((read + n * this.frameBytes) % this.size >> 1) + c] / 32768;
  }
  process(_inputs, outputs) {
    const out = outputs[0];
    const n = out[0].length;
    const read = Atomics.load(this.counters, ${READ}) >>> 0;
    const avail = Math.floor(((Atomics.load(this.counters, ${WRITE}) - read) >>> 0) / this.frameBytes);
    const need = Math.ceil(this.pos + n * this.step) + 1;
    if (avail < need) {
      // Underrun: play silence and wait for more, rather than repeat stale samples.
      this.stats.underruns++;
      for (const ch of out) ch.fill(0);
    } else {
      let peak = 0;
      for (let i = 0; i < n; i++) {
        const p = this.pos + i * this.step, k = Math.floor(p), f = p - k;
        for (let c = 0; c < out.length; c++) {
          const sc = Math.min(c, this.channels - 1);
          const v = this.at(read, k, sc) * (1 - f) + this.at(read, k + 1, sc) * f;
          out[c][i] = v;
          peak = Math.max(peak, Math.abs(v));
        }
      }
      const end = this.pos + n * this.step, used = Math.floor(end);
      this.pos = end - used;
      Atomics.store(this.counters, ${READ}, (read + used * this.frameBytes) | 0);
      this.stats.frames += n;
      if (peak > 1 / 256) this.stats.audible += n;
    }
    if (currentTime - this.lastReport >= 1) {
      this.lastReport = currentTime;
      this.port.postMessage(this.stats);
    }
    return true;
  }
}
registerProcessor("ring-player", RingPlayer);
`;

let ctx: AudioContext | undefined;
let counters: Int32Array | undefined;
/** Where to say what audio is doing: the page's console, visible on a tablet. */
let report: (text: string) => void = console.log;

/** Running totals from the worklet: frames played, frames with sound, underruns. */
export const audioStats = { frames: 0, audible: 0, underruns: 0 };

function context(): AudioContext {
  if (!ctx) {
    // Play like media: on iOS, ignore the ring/silent switch as a video would.
    const session = (navigator as any).audioSession;
    if (session) session.type = "playback";
    ctx = new AudioContext({ sampleRate: 44100, latencyHint: "interactive" });
    ctx.onstatechange = () => {
      report(`audio: ${ctx!.state}`);
      if (!counters) return;
      const running = ctx!.state === "running";
      // Starting over: skip what was left in the ring when it stopped. The program doesn't
      // write the ring while it isn't running, so this can't race with it.
      if (running) Atomics.store(counters, READ, Atomics.load(counters, WRITE));
      Atomics.store(counters, RUNNING, running ? 1 : 0);
    };
  }
  return ctx;
}

function resume() {
  const c = context();
  if (c.state !== "running") c.resume().catch(() => {});
}

// Every gesture, not just the first: iOS also suspends audio ("interrupted") for calls and
// for switching apps.
for (const type of ["pointerdown", "pointerup", "touchend", "keydown", "click"]) {
  window.addEventListener(type, resume, { capture: true });
}

/** The program opened its audio stream (host::create_audio_stream): play its ring. Progress
 * and errors go to `log`. */
export async function openAudio(
  memory: WebAssembly.Memory,
  countersAddr: number,
  data: number,
  size: number,
  rate: number,
  channels: number,
  log: (text: string) => void,
) {
  report = log;
  const c = context();
  const url = URL.createObjectURL(new Blob([processor], { type: "text/javascript" }));
  await c.audioWorklet.addModule(url);
  URL.revokeObjectURL(url);
  // The memory as it is now: it only grows, so this view keeps covering the ring.
  const buffer = memory.buffer;
  const node = new AudioWorkletNode(c, "ring-player", {
    numberOfInputs: 0,
    outputChannelCount: [2],
    processorOptions: { memory: buffer, counters: countersAddr, data, size, rate, channels },
  });
  node.port.onmessage = (e) => Object.assign(audioStats, e.data);
  node.onprocessorerror = () => report("audio: the player stopped with an error");
  node.connect(c.destination);
  counters = new Int32Array(buffer, countersAddr, 3);
  Atomics.store(counters, RUNNING, c.state === "running" ? 1 : 0);
  report(`audio: ${rate} Hz, ${channels} ch, context ${c.sampleRate} Hz, ${c.state}` +
    (c.state === "running" ? "" : " (tap to start)"));
  (globalThis as any).audioStats = audioStats;
  (globalThis as any).audioContext = c; // for tests (tools/dx_web.mjs)
}
