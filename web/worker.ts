// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";

/** The program's file worker (io.ts), which answers its file calls; the page answers the rest. */
let io: MessagePort | undefined;
const FILE_CALLS = new Set(["read_file", "write_file", "delete_file"]);

(self as any).send_to_host = (func: string, args: any[], retAddr: number) => {
  // A failure the program reported itself (winapi crash.rs) ends the run, unless it is only its
  // fatal error box: the trap that follows isn't another failure (stopped, below).
  if (func === "report" && args[0] === "fail" && !/"kind":"fatal"/.test(args[1])) ended = true;
  const obj: exe.Msg = { func, args, retAddr };
  if (io && FILE_CALLS.has(func)) io.postMessage(obj);
  else self.postMessage(obj);
};

/** The program's module and memory, and whether its end was reported (see stopped). */
let program: any;
let programMemory: WebAssembly.Memory | undefined;
let ended = false;

/** The program stopped with `err`, a wasm trap or a JavaScript error (the host's stack overflowing:
 * a RangeError), without reporting why (a panic or exit reports first): report it as a failure
 * for test runs (testrun.ts), with the guest's state as the program last left it, which the
 * program writes without allocating or locking (host's crash_context). */
function stopped(err: unknown): void {
  if (ended) return;
  ended = true;
  const msg = String(err);
  const kind = err instanceof RangeError || /call stack|stack size|stack overflow|too much recursion/i.test(msg)
    ? "stack"
    : /out of memory|allocation failed|could not allocate/i.test(msg) ? "oom" : "trap";
  const fields: Record<string, unknown> = { kind, msg };
  try {
    const ptr = program?.crash_context?.();
    if (ptr && programMemory) {
      const bytes = new Uint8Array(programMemory.buffer, ptr, program.crash_context_len()).slice();
      Object.assign(fields, JSON.parse(new TextDecoder().decode(bytes)), { kind, msg });
    }
  } catch {
    // The state is a bonus: the failure is reported without it.
  }
  self.postMessage({ func: "report", args: ["fail", JSON.stringify(fields)], retAddr: 0 });
}

// Errors here (a Rust panic's message, then the trap that ends the program) also go to the page,
// whose telemetry reports them: the worker's console is its own, and a failed run is a rejected
// promise, which the page's worker.onerror doesn't see.
const consoleError = console.error;
console.error = (...args: unknown[]) => {
  consoleError(...args);
  self.postMessage({ func: "worker_error", args: [args.map(String).join(" ")], retAddr: 0 });
};

async function run(start: StartMessage) {
  const { name, memory } = start;
  io = start.io;
  // The program's clock stands still while the page is paused (lifecycle.ts): performance.now(),
  // which the program reads (host's now_ms), less the time paused. Before the program's module
  // looks up the clock.
  // Never backwards: a worker still running when the page paused (a level loading) is stopped a
  // little later than the page counts from.
  const paused = start.clock;
  if (paused) {
    const now = performance.now.bind(performance);
    let last = 0;
    performance.now = () => (last = Math.max(last, now() - paused[0]!));
  }
  const begin = performance.now();
  const exe = await import(`./exe/${name}/${name}.js`);
  await exe.default(/* module */ undefined, memory);
  [program, programMemory] = [exe, memory];
  // Fetching and compiling the module: the page's telemetry (?telemetry) records it, and the
  // console says it with the wasm's size (and bytes transferred: few when it came from the cache).
  self.postMessage({ func: "mark", args: ["wasm-ready", performance.now() - begin], retAddr: 0 });
  const wasm = performance.getEntriesByType("resource").find((e) => e.name.includes(".wasm")) as PerformanceResourceTiming | undefined;
  console.log(`${name}.wasm: loaded, compiled and instantiated in ${Math.round(performance.now() - begin)} ms` +
    (wasm ? ` (${wasm.encodedBodySize} bytes, ${wasm.transferSize} transferred)` : ""));
  for (const [key, value] of start.env ?? []) {
    exe.set_env(key, value);
    // ?env.THESEUS_TRACE=<spec>: winapi call tracing, as natively.
    if (key === "THESEUS_TRACE") exe.set_trace(value);
  }
  // The program's files, at the same paths under / (which it sees as C:\), with their sizes:
  // read when the program opens them (the page's read_file, opfs.ts).
  for (const [path, size] of start.files ?? []) exe.mount_remote_file(`/${path}`, size);
  exe.main();
}

export interface StartMessage {
  name: string;
  memory: WebAssembly.Memory;
  env?: [string, string][];
  /** The program's files, as [path, size] (see opfs.ts). */
  files?: [string, number][];
  /** Its file worker (io.ts), which reads them. */
  io?: MessagePort;
  /** Whole ms the page has paused the program (lifecycle.ts), shared. */
  clock?: Int32Array;
}

self.onmessage = (e: MessageEvent<StartMessage>) => {
  run(e.data).catch((e) => {
    stopped(e);
    console.error(e);
  });
};
