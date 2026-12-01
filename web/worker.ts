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
  // The program's files: a JSON list of paths under `files.base`, mounted at the same
  // paths under / (which the program sees as C:\).
  if (start.files) {
    const paths: string[] = await (await fetch(start.files.list)).json();
    for (const path of paths) {
      const data = new Uint8Array(await (await fetch(`${start.files.base}/${path}`)).arrayBuffer());
      exe.mount_file(`/${path}`, data);
    }
    console.log(`mounted ${paths.length} files`);
  }
  exe.main();
}

export interface StartMessage {
  name: string;
  memory: WebAssembly.Memory;
  env?: [string, string][];
  files?: { list: string; base: string };
}

self.onmessage = (e: MessageEvent<StartMessage>) => {
  run(e.data).catch((e) => console.error(e));
};
