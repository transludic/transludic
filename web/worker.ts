// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";

(self as any).send_to_host = (func: string, args: any[], retAddr: number) => {
  const obj: exe.Msg = { func, args, retAddr };
  self.postMessage(obj);
};

async function run(start: StartMessage) {
  const { name, memory } = start;
  const begin = performance.now();
  const exe = await import(`./exe/${name}/${name}.js`);
  await exe.default(/* module */ undefined, memory);
  // Fetching and compiling the module: the page's telemetry (?telemetry) records it.
  self.postMessage({ func: "mark", args: ["wasm-ready", performance.now() - begin], retAddr: 0 });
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
}

self.onmessage = (e: MessageEvent<StartMessage>) => {
  run(e.data).catch((e) => console.error(e));
};
