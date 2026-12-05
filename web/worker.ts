// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";
import { EXE_BASE, WASM_BASE } from "./config.js";
import { diag, installDiag } from "./diag.js";

installDiag("program worker");

/** The program's file worker (io.ts), which answers its file calls; the page answers the rest. */
let io: MessagePort | undefined;
const FILE_CALLS = new Set(["read_file", "write_file", "delete_file"]);

(self as any).send_to_host = (func: string, args: any[], retAddr: number) => {
  // A failure the program reported itself (winapi crash.rs) ends the run, unless it is only its
  // fatal error box: the trap that follows isn't another failure (stopped, below).
  if (func === "report" && args[0] === "fail" && !/"kind":"fatal"/.test(args[1])) ended = true;
  // A new guest thread (host's spawn_thread: the closure's address and the thread's name): the
  // page starts its worker (threads/PLAN.md), which needs the compiled module and this clock.
  if (func === "spawn_thread") args = [...args, wasmModule, clockOrigin];
  const obj: exe.Msg = { func, args, retAddr };
  if (io && FILE_CALLS.has(func)) io.postMessage(obj);
  else self.postMessage(obj);
};

/** The program's module and memory, and whether its end was reported (see stopped). */
let program: any;
let programMemory: WebAssembly.Memory | undefined;
let ended = false;
/** The compiled module, shared with the program's thread workers. */
let wasmModule: WebAssembly.Module | undefined;
/** The time origin all the program's workers read performance.now() from: the program
 * worker's (a thread worker's own origin is later). */
let clockOrigin = performance.timeOrigin;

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
  diag("worker run", { name, files: start.files?.length });
  const exe = await importGlue(name);
  diag("glue imported");
  // The compiled module, kept from the module's own init to hand to the program's thread
  // workers. (Its URL is the glue's: built here, the bundler would make every program's a
  // dependency of this worker.)
  const { instantiateStreaming, instantiate } = WebAssembly;
  const keep = (r: WebAssembly.WebAssemblyInstantiatedSource) => ((wasmModule = r.module), r);
  // Code split out of the module (SplitCode): its placeholders are imports too.
  split = start.split ? new SplitCode(start.split, name, memory, "program worker") : undefined;
  const more = (imports: any) => (split ? { ...imports, ...split.imports() } : imports);
  WebAssembly.instantiateStreaming = (source, imports) => instantiateStreaming(source, more(imports)).then(keep);
  (WebAssembly as any).instantiate = (bytes: any, imports: any) =>
    instantiate(bytes, more(imports)).then((r: any) => (r instanceof WebAssembly.Instance ? r : keep(r)));
  let exports: any;
  try {
    exports = await exe.default({ module_or_path: wasmResponse(name), memory });
  } finally {
    Object.assign(WebAssembly, { instantiateStreaming, instantiate });
  }
  split?.attach(exports, exe);
  diag("wasm instantiated", { ms: Math.round(performance.now() - begin) });
  // ?parkthreads=N: N idle thread workers on this module, to measure what each costs.
  for (let i = 0; i < (start.park ?? 0); i++) (self as any).send_to_host("spawn_thread", [0, `parked ${i}`], 0);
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
  diag("main");
  exe.main();
}

/** The program's wasm module, fetched here so the page can show its download (host's
 * `progress`, every 64 KB or so, in bytes received: decoded, if the server compressed it). */
async function wasmResponse(name: string): Promise<Response> {
  const url = WASM_BASE ? new URL(`${WASM_BASE}${name}_bg.wasm`, self.location.href) : new URL(`./exe/${name}/${name}_bg.wasm`, import.meta.url);
  diag("wasm fetch", { url: String(url) });
  let response: Response;
  try {
    response = await fetch(url);
  } catch (e) {
    diag("wasm fetch failed", { url: String(url), error: String(e) });
    throw e;
  }
  diag("wasm response", { status: response.status, type: response.type, body: !!response.body,
    contentType: response.headers.get("content-type"), length: response.headers.get("content-length") });
  if (!response.ok || !response.body) throw new Error(`${url}: HTTP ${response.status}`);
  let received = 0;
  let told = 0;
  const counted = response.body.pipeThrough(
    new TransformStream<Uint8Array, Uint8Array>({
      transform(chunk, out) {
        received += chunk.byteLength;
        if (received - told >= 1 << 16) {
          told = received;
          self.postMessage({ func: "progress", args: [received], retAddr: 0 });
        }
        out.enqueue(chunk);
      },
      flush() {
        diag("wasm received", { bytes: received });
        self.postMessage({ func: "progress", args: [received], retAddr: 0 });
      },
    }),
  );
  return new Response(counted, { headers: { "Content-Type": "application/wasm" } });
}

/** The program's JavaScript glue: where a hosted build (config.ts) has it, else in exe/. */
function importGlue(name: string): Promise<any> {
  return EXE_BASE
    ? import(/* @vite-ignore */ new URL(`${EXE_BASE}${name}/${name}.js`, self.location.href).href)
    : import(`./exe/${name}/${name}.js`);
}

/** A guest thread's worker (threads/PLAN.md): the same module on the same memory, running the
 * closure the program's spawn_thread sent. Its calls to the page go straight to the page (and
 * its file calls to its own port to the file worker); its clock is the program worker's. */
async function runThread(start: ThreadStart) {
  const { name, memory, ptr, module, origin } = start;
  io = start.io;
  wasmModule = module;
  clockOrigin = origin;
  const now = performance.now.bind(performance);
  const shift = performance.timeOrigin - origin;
  const paused = start.clock;
  let last = 0;
  performance.now = () => (last = Math.max(last, now() + shift - (paused ? paused[0]! : 0)));
  Object.defineProperty(performance, "timeOrigin", { value: origin });
  const exe = await importGlue(name);
  // Its own shadow stack (1 MB, as the program worker's) and TLS block, in the shared memory.
  // With split code, the placeholders' imports go to the glue's instantiation too.
  split = start.split ? new SplitCode(start.split, name, memory, "thread worker") : undefined;
  const { Instance } = WebAssembly;
  if (split) {
    const imports = split.imports();
    (WebAssembly as any).Instance = function (m: WebAssembly.Module, i: any) {
      return new Instance(m, { ...i, ...imports });
    };
  }
  let wasm: any;
  try {
    wasm = exe.initSync({ module, memory, thread_stack_size: THREAD_STACK });
  } finally {
    (WebAssembly as any).Instance = Instance;
  }
  split?.attach(wasm, exe);
  [program, programMemory] = [exe, memory];
  self.postMessage({ func: "thread_started", args: [], retAddr: 0 });
  // ?parkthreads (a measurement): an instance that runs nothing and stays.
  if (ptr === 0) return;
  try {
    exe.thread_entry(ptr);
  } catch (e) {
    // ExitThread ends the thread by throwing through its stack (host's exit_thread).
    if (!String(e).includes("theseus: thread exit")) throw e;
  }
  wasm.__wbindgen_thread_destroy();
  self.postMessage({ func: "thread_exit", args: [], retAddr: 0 });
}

/** This worker's split code, if the program has some. */
let split: SplitCode | undefined;

/** A program module's code split into modules of their own (build-wasm.sh, web/wasm_split.py;
 * its `<name>.split.json`): a DLL's translated functions, which the program's module has as
 * placeholders, imports from a namespace per DLL whose fields are the functions' slots in a
 * table. A DLL's module is instantiated in a worker on the same memory and tables, which puts its
 * functions in those slots: in the worker that loads the DLL (the program asks, through
 * theseus_code_module, at LoadLibrary), and in any other worker when it first calls one of them
 * (a placeholder). The bytes are in the program's memory, where the program put them when it read
 * the DLL's module (host load_code_module): found through split_registry without calling into the
 * program, since a placeholder runs in the middle of guest code. Tables are per instance, so
 * each worker instantiates the modules it uses; nothing is unloaded. */
class SplitCode {
  private instances: (WebAssembly.Instance | undefined)[] = [];
  private exports: any;
  private glue: any;
  private registry = 0;

  constructor(private info: SplitInfo, private program: string, private memory: WebAssembly.Memory, private where: string) {}

  /** The placeholders' imports, for the program module's instantiation. */
  imports(): Record<string, object> {
    const namespaces: Record<string, object> = {};
    this.info.modules.forEach((m, i) => {
      namespaces[this.info.placeholders + m.name] = new Proxy({}, {
        get: (_, field) => (typeof field === "string" ? (...args: unknown[]) => this.call(i, Number(field), args) : undefined),
      });
    });
    return namespaces;
  }

  /** The program's instance in this worker (its exports, and its glue module) is ready. */
  attach(exports: any, glue: any) {
    this.exports = exports;
    this.glue = glue;
    this.registry = glue.split_registry();
    (self as any).theseus_code_module = (i: number) => this.load(i);
  }

  /** Placeholder `slot` of module `i` was called with `args`: load the module, call the function. */
  private call(i: number, slot: number, args: unknown[]): unknown {
    // Loaded, its functions replaced the placeholders: one called now means they didn't.
    if (this.instances[i]) throw new Error(`${this.info.modules[i]!.file}: placeholder ${slot} called after loading`);
    this.load(i);
    return (this.exports[this.info.table] as WebAssembly.Table).get(slot)(...args);
  }

  /** Instantiate module `i` in this worker (once). */
  load(i: number) {
    if (this.instances[i]) return;
    const m = this.info.modules[i]!;
    const begin = performance.now();
    let [ptr, len] = this.bytes(i);
    if (!len) {
      // Code of a DLL the program hasn't loaded: read it now (it calls into the program).
      console.warn(`${m.file}: called before its DLL was loaded`);
      this.glue.split_read_module(i);
      [ptr, len] = this.bytes(i);
      if (!len) throw new Error(`${this.program}: couldn't read the code module ${m.file}`);
    }
    // A copy: a module compiles from unshared memory.
    const module = new WebAssembly.Module(new Uint8Array(this.memory.buffer, ptr, len).slice());
    this.instances[i] = new WebAssembly.Instance(module, { [this.info.imports]: this.exports });
    console.log(`${m.file}: compiled and instantiated in ${Math.round(performance.now() - begin)} ms (${this.where})`);
  }

  /** Where the program keeps module i's bytes, [0, 0] if it hasn't read them. */
  private bytes(i: number): [number, number] {
    const words = new Uint32Array(this.memory.buffer, this.registry, 2 * (i + 1));
    const len = Atomics.load(words, 2 * i + 1);
    return [Atomics.load(words, 2 * i), len];
  }
}

/** A program's `<name>.split.json` (web/wasm_split.py). */
export interface SplitInfo {
  /** The namespace the modules import the program's exports from, and the prefix of the
   * placeholders' namespaces (both carry the build's id). */
  imports: string;
  placeholders: string;
  /** The export name of the placeholders' table. */
  table: string;
  modules: { name: string; file: string; size: number; hash: string }[];
}

/** Each thread worker's wasm shadow stack: the size the program's own instance gets (Rust's
 * default for wasm, 1 MB). */
const THREAD_STACK = 1 << 20;

export interface ThreadStart {
  /** The program's name (its module's directory). */
  name: string;
  memory: WebAssembly.Memory;
  /** The closure to run (host's thread_entry). */
  ptr: number;
  module: WebAssembly.Module;
  /** The program worker's performance.timeOrigin. */
  origin: number;
  io?: MessagePort;
  clock?: Int32Array;
  split?: SplitInfo;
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
  /** ?parkthreads=N: start N thread workers that run nothing (a measurement). */
  park?: number;
  /** Its code split into modules (SplitCode). */
  split?: SplitInfo;
}

self.onmessage = (e: MessageEvent<StartMessage | { thread: ThreadStart }>) => {
  const started = "thread" in e.data ? runThread(e.data.thread) : run(e.data);
  started.catch((e) => {
    stopped(e);
    console.error(e);
  });
};
