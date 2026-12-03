// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";

/** The program's file worker (io.ts), which answers its file calls; the page answers the rest. */
let io: MessagePort | undefined;
const FILE_CALLS = new Set(["read_file", "write_file", "delete_file"]);

(self as any).send_to_host = (func: string, args: any[], retAddr: number) => {
  const obj: exe.Msg = { func, args, retAddr };
  if (io && FILE_CALLS.has(func)) io.postMessage(obj);
  else self.postMessage(obj);
};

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
  const begin = performance.now();
  const exe = await import(`./exe/${name}/${name}.js`);
  await exe.default(/* module */ undefined, memory);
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
}

self.onmessage = (e: MessageEvent<StartMessage>) => {
  run(e.data).catch((e) => console.error(e));
};
