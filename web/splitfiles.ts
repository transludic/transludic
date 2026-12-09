// The files a split program adds to the game's (web/wasm_split.py's <name>.split.json): each
// split code module as /theseus-split/<name>.wasm (read when the program loads its DLL: host
// load_code_module), and each split DLL image as /theseus-split/<name>.img (placed at the same
// moment: winapi program.rs place_image). Listed with the game's files, they are kept in OPFS,
// fetched by the background download after the first frame and by Download for offline, and read
// from there offline; none is in the working set the page waits for before it starts.

/** What splitFiles needs of a SplitInfo (worker.ts). */
export interface SplitList {
  modules: { name: string; file: string; size: number; hash: string }[];
  /** Absent in builds before split images. */
  images?: { name: string; file: string; size: number; hash: string }[];
}

/** [path, size, hash, url] per file (opfs.ts's extra files), `url` mapping a file of the
 * program's module directory to its URL. */
export function splitFiles(split: SplitList, url: (file: string) => string): [string, number, string, string][] {
  return [
    ...split.modules.map((m): [string, number, string, string] => [`theseus-split/${m.name}.wasm`, m.size, m.hash, url(m.file)]),
    ...(split.images ?? []).map((i): [string, number, string, string] => [`theseus-split/${i.name}.img`, i.size, i.hash, url(i.file)]),
  ];
}
