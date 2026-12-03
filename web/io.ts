// The program's file worker: it owns the program's files (opfs.ts) and answers the program's file
// calls (host/src/wasm.rs read_file, write_file, delete_file), which the program's worker sends it
// over a MessagePort (worker.ts) while it waits. Reads go straight into the program's memory: from
// OPFS through sync access handles, which only a worker can have, or the network the first time.
// The page starts it (host.ts) and gets the program's file list from it, then its log lines, the
// fetch statistics, and a note at the first write (the page asks for persistent storage).
import { ProgramFiles } from "./opfs.js";

export interface IoInit {
  name: string;
  index: string;
  base: string;
  reset: boolean;
  /** Written files to delete before the program starts. */
  discard: string[];
  memory: WebAssembly.Memory;
}

/** From the program's worker: a call, and where to store its answer (1 done, 2 failed). */
interface Call {
  func: string;
  args: unknown[];
  retAddr: number;
}

let files: ProgramFiles;
let memory: WebAssembly.Memory;
let wrote = false;
const log = (text: string) => postMessage({ log: text });

const calls: Record<string, (...args: any[]) => Promise<boolean>> = {
  read_file: (path: string, ptr: number, len: number, offset?: number) =>
    files.read(path.replace(/^\//, ""), new Uint8Array(memory.buffer, ptr, len), offset),
  write_file: async (path: string, ptr: number, len: number) => {
    if (!wrote) {
      wrote = true;
      postMessage({ wrote: true });
    }
    // A copy: storing is asynchronous, and the program reuses its buffer once answered.
    return files.write(path.replace(/^\//, ""), new Uint8Array(memory.buffer, ptr, len).slice());
  },
  delete_file: async (path: string) => {
    await files.remove(path.replace(/^\//, ""));
    return true;
  },
};

async function answer(call: Call) {
  let ok = false;
  try {
    ok = await calls[call.func]!(...call.args);
    // The program takes a failed read for a missing file (opfs.ts says why).
    if (!ok && call.func === "read_file") {
      const [path, , len, offset] = call.args;
      console.warn(`read_file ${path}: ${len} bytes${offset === undefined ? "" : ` at ${offset}`}: failed`);
    }
  } catch (e) {
    console.error(`${call.func}(${call.args[0]}): ${e}`);
    log(`${call.func}(${call.args[0]}): ${e}\n`);
  }
  const word = new Int32Array(memory.buffer, call.retAddr, 1);
  Atomics.store(word, 0, ok ? 1 : 2);
  Atomics.notify(word, 0, 1);
}

self.onmessage = async (e: MessageEvent<{ init?: IoInit; port?: MessagePort }>) => {
  const { init, port } = e.data;
  if (init) {
    memory = init.memory;
    try {
      files = await ProgramFiles.open(init.name, init.index, init.base, init.reset, log);
      for (const path of init.discard) await files.remove(path);
    } catch (e) {
      postMessage({ error: String(e) });
      return;
    }
    postMessage({ ready: files.list() });
    setInterval(() => postMessage({ stats: files.stats }), 1000);
  }
  // The program's worker: one call at a time (it waits for each answer).
  if (port) port.onmessage = (m: MessageEvent<Call>) => answer(m.data);
};
