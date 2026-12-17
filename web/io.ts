// The program's file worker: it owns the program's files (opfs.ts) and answers the program's file
// calls (host/src/wasm.rs read_file, write_file, delete_file), which the program's worker sends it
// over a MessagePort (worker.ts) while it waits. Reads go straight into the program's memory: from
// OPFS through sync access handles, which only a worker can have, or the network the first time.
// The page starts it (host.ts) and gets the program's file list from it, then its log lines, the
// fetch statistics, and a note at the first write (the page asks for persistent storage). The page
// says when the program drew its first frame: the background download (opfs.ts) starts then.
// While a read has waited on the network a while, it posts `loading` (the page's indicator).
import { HOSTED } from "./config.js";
import { ProgramFiles, type Workset } from "./opfs.js";
import { diag, installDiag } from "./diag.js";

installDiag("file worker");

export interface IoInit {
  name: string;
  index: string;
  base: string;
  reset: boolean;
  /** Written files to delete before the program starts. */
  discard: string[];
  /** Files from elsewhere than `base`, as [path, size, hash, URL]: the program's split code
   * modules (host.ts). */
  extra?: [string, number, string, string][];
  memory: WebAssembly.Memory;
  /** The background download after the first frame (the page's `?nofill` turns it off). */
  fill?: boolean;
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

/** A call's answer: true (1) done, false (2) failed, or a code of its own (read_file's 3). */
const calls: Record<string, (...args: any[]) => Promise<boolean | number>> = {
  // `local`: 3 instead of waiting for a download (host fs::local_only): the program's thread then
  // waits for it (fetch_file) with its turn handed to the others, and reads again (issue 1880).
  read_file: (path: string, ptr: number, len: number, offset?: number, local?: boolean) =>
    files.read(path.replace(/^\//, ""), new Uint8Array(memory.buffer, ptr, len), offset ?? 0, local === true),
  // Wait until `len` bytes from `offset` (all of the file: len undefined) are here; nothing copied.
  fetch_file: (path: string, offset: number, len?: number) => files.fetch(path.replace(/^\//, ""), offset, len),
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
  // Whether reading the file needs no download (host code_module_ready: a code module fetched in
  // the background is taken only once it's all here).
  file_here: async (path: string) => files.isHere(path.replace(/^\//, "")),
};

/** The word a call's answer stores (host/src/wasm.rs send_sync). */
function answerCode(ok: boolean | number): number {
  return typeof ok === "number" ? ok : ok ? 1 : 2;
}

async function answer(call: Call) {
  let ok: boolean | number = false;
  try {
    ok = await calls[call.func]!(...call.args);
    // The program takes a failed read for a missing file (opfs.ts says why).
    if (ok === false && call.func === "read_file") {
      const [path, , len, offset] = call.args;
      console.warn(`read_file ${path}: ${len} bytes${offset === undefined ? "" : ` at ${offset}`}: failed`);
    }
  } catch (e) {
    console.error(`${call.func}(${call.args[0]}): ${e}`);
    log(`${call.func}(${call.args[0]}): ${e}\n`);
  }
  const word = new Int32Array(memory.buffer, call.retAddr, 1);
  Atomics.store(word, 0, answerCode(ok));
  Atomics.notify(word, 0, 1);
}

/** Requests from the page's menu (menu.ts), answered with `reply` (the same id) and the result
 * or `error`. Downloads post `offline` progress meanwhile. */
export type IoRequest =
  | { req: number; op: "export" }
  | { req: number; op: "import"; files: [string, Uint8Array][] }
  | { req: number; op: "download" }
  | { req: number; op: "workset" }
  | { req: number; op: "worksets" }
  | { req: number; op: "mark"; name: string };

async function request(r: IoRequest): Promise<unknown> {
  if (!files) throw new Error("the game's files aren't open yet");
  switch (r.op) {
    case "export":
      return files.readWritten();
    case "import": {
      const failed: string[] = [];
      for (const [path, data] of r.files) if (!(await files.write(path, data))) failed.push(path);
      return { failed };
    }
    case "download":
      return files.downloadAll((have, total) => postMessage({ offline: { have, total } }));
    case "workset":
      return files.workset();
    case "worksets":
      return files.worksets();
    case "mark":
      return files.mark(r.name);
  }
}

/** A read waiting on the network this long shows the page's loading indicator. */
const LOADING_MS = 300;
let loadingShown = false;
let fillEnabled = true;

self.onmessage = async (e: MessageEvent<{ init?: IoInit; port?: MessagePort; firstFrame?: boolean } & Partial<IoRequest>>) => {
  if (e.data.firstFrame) {
    // The working set's first set ends here (a recording run), and the background download starts.
    if (files) {
      files.mark("first");
      files.startFill(fillEnabled);
    }
    return;
  }
  if (e.data.req !== undefined) {
    const r = e.data as IoRequest;
    request(r).then(
      (result) => postMessage({ reply: r.req, result }),
      (err) => postMessage({ reply: r.req, error: String(err) }),
    );
    return;
  }
  const { init, port } = e.data;
  if (init) {
    memory = init.memory;
    fillEnabled = init.fill ?? true;
    try {
      files = await ProgramFiles.open(init.name, init.index, init.base, init.reset, log, init.extra);
      for (const path of init.discard) await files.remove(path);
    } catch (e) {
      diag("files failed", { error: String(e) });
      postMessage({ error: String(e) });
      return;
    }
    diag("files listed", { files: files.list().length });
    // No storage (private browsing, issue 1598): the page tells the player saves won't last.
    if (files.ephemeral !== undefined) postMessage({ ephemeral: files.ephemeral });
    // (Often in a hosted build: its start screen shows the download.)
    setInterval(() => postMessage({ stats: files.stats }), HOSTED ? 250 : 1000);
    setInterval(() => {
      const ms = files.waitingMs();
      if ((ms > LOADING_MS) !== loadingShown) {
        loadingShown = !loadingShown;
        postMessage({ loading: loadingShown });
      }
    }, 100);
    // The working set a recorded run read (`<tree>-workset.json`: test_hosted.mjs --record and
    // build.py, or the page's __ioRequest("worksets")). Its first set is fetched now, in parallel
    // with the program's start, the rest after the first frame (opfs.ts). A bare list (the form
    // before December 2026) is downloaded before the program starts, as it was then: reads that
    // wait on the network stall the game's frames (a mission's first visit stuttered for seconds
    // on an iPad).
    const ws = init.index.replace(/-index\.json$/, "-workset.json");
    if (ws !== init.index && !new URLSearchParams(location.search).has("noworkset")) {
      try {
        const r = await fetch(ws, { cache: "no-cache" });
        const got = r.ok && (r.headers.get("Content-Type") ?? "").includes("json") ? ((await r.json()) as Workset | [string, number][]) : undefined;
        if (got && !Array.isArray(got) && got.v === 2) {
          files.useWorkset(got);
          log(`working set: ${got.sets.map((s) => `${s.name} ${s.pieces.length}`).join(", ")} pieces\n`);
        } else if (Array.isArray(got)) {
          const list = got;
          const t0 = performance.now();
          let lastHave = 0;
          await files.prefetch(list, (have, total) => {
            lastHave = have;
            postMessage({ prefetch: { have, total } });
          });
          log(`working set: ${list.length} pieces, ${(lastHave / 2 ** 20).toFixed(1)} MB checked or fetched in ${(performance.now() - t0).toFixed(0)} ms\n`);
        }
      } catch (e) {
        log(`working set ${ws}: ${e}\n`);
      }
    }
    postMessage({ ready: files.list() });
  }
  // The program's worker: one call at a time (it waits for each answer).
  if (port) port.onmessage = (m: MessageEvent<Call>) => answer(m.data);
};
