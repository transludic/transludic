import { listFiles, programDir } from "./opfs.js";
// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";

(self as any).send_to_host = (func: string, args: any[], retAddr: number) => {
  const obj: exe.Msg = { func, args, retAddr };
  self.postMessage(obj);
};

// OpenGL frames (host::present_gl): transferred to the page, not copied.
(self as any).present_bitmap = (bitmap: ImageBitmap) => {
  const obj: exe.Msg = { func: "present_bitmap", args: [bitmap], retAddr: 0 };
  self.postMessage(obj, [bitmap]);
};

async function run(start: StartMessage) {
  const { name, memory } = start;
  const exe = await import(`./exe/${name}/${name}.js`);
  await exe.default(/* module */ undefined, memory);
  for (const [key, value] of start.env ?? []) {
    exe.set_env(key, value);
  }
  // The program's files, at the same paths under / (which it sees as C:\): the server's
  // index of [path, size], plus what the program wrote before (saved in OPFS, which wins).
  // Contents are read only when a file is opened (the page's read_file).
  if (start.files) {
    const files = new Map<string, number>(await (await fetch(start.files.index)).json());
    const written = await listFiles(await programDir(start.name));
    for (const [path, size] of written) files.set(path, size);
    for (const [path, size] of files) exe.mount_remote_file(`/${path}`, size);
    console.log(`${files.size} files (${written.length} in OPFS)`);
  }
  exe.main();
}

export interface StartMessage {
  name: string;
  memory: WebAssembly.Memory;
  env?: [string, string][];
  /** `index`: URL of a JSON [path, size] list of the files under URL `base`. */
  files?: { index: string; base: string };
}

self.onmessage = (e: MessageEvent<StartMessage>) => {
  run(e.data).catch((e) => console.error(e));
};
