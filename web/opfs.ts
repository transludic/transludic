// A program's files: the server's, listed in its index and downloaded when the program opens
// them, and the ones the program wrote (saves, settings), which take their place. Both are kept
// in the origin private file system (OPFS), under <program>/:
//   files/<path>  what the program wrote, laid out like its file tree; it persists.
//   cache/<hash>  downloaded files by the content hash in the index, so a file that changes on
//                 the server is downloaded again. Entries the index no longer lists are deleted.
// Files the program reads in parts (32 MB and more, host/src/fs.rs) are fetched with Range
// requests and not cached.

type Dir = FileSystemDirectoryHandle;

/** fetch with the response's body, tried again a few times when the request or its body fails
 * without an HTTP answer (a dropped connection, the COOP/COEP service worker stopped mid-response):
 * one lost read of a game file ends the game (Unreal Tournament's loader stops at a short read).
 * An HTTP error status is returned as is. */
async function fetchRetried(url: string, init: RequestInit): Promise<{ status: number; data?: ArrayBuffer }> {
  for (let attempt = 1; ; attempt++) {
    try {
      const response = await fetch(url, init);
      if (!response.ok) return { status: response.status };
      return { status: response.status, data: await response.arrayBuffer() };
    } catch (e) {
      if (attempt === 5) throw e;
      console.log(`fetch ${url}: ${e}; trying again`);
      await new Promise((ok) => setTimeout(ok, 250 * 2 ** attempt));
    }
  }
}

export class ProgramFiles {
  /** What the program wrote, by path, with its size. */
  private written = new Map<string, number>();
  private persistAsked = false;

  /** Bytes and requests fetched from the server, in all and by file (for test harnesses). */
  stats = ((globalThis as any).fileStats = { fetched: 0, requests: 0, byPath: {} as Record<string, number> });

  private constructor(
    private index: Index,
    private base: string,
    private files: Dir,
    private cache: Dir,
    private log: (text: string) => void,
  ) {}

  /** The files of program `name`: index at URL `index`, files under URL `base`. `reset`
   * deletes what it wrote and the downloads. Problems are reported through `log`. */
  static async open(name: string, index: string, base: string, reset: boolean, log: (text: string) => void) {
    const root = await navigator.storage.getDirectory();
    if (reset) await root.removeEntry(name, { recursive: true }).catch(() => {});
    const dir = await root.getDirectoryHandle(name, { create: true });
    // The index is what says a file changed: never an old copy of it.
    const list: [string, number, string?][] = await (await fetch(index, { cache: "no-cache" })).json();
    const files = new ProgramFiles(
      new Map(list.map(([path, size, hash]) => [path, { size, hash }])),
      base,
      await dir.getDirectoryHandle("files", { create: true }),
      await dir.getDirectoryHandle("cache", { create: true }),
      log,
    );
    if (!("createWritable" in FileSystemFileHandle.prototype)) log("This browser can't save files: saves won't be kept.\n");
    await files.migrate(dir);
    await files.prune();
    for (const [path, size] of await listFiles(files.files)) files.written.set(path, size);
    console.log(`${files.index.size} files on the server, ${files.written.size} written`);
    return files;
  }

  /** Every file the program sees, with its size: the server's, or what the program wrote. */
  list(): [string, number][] {
    const sizes = new Map([...this.index].map(([path, { size }]) => [path, size]));
    for (const [path, size] of this.written) sizes.set(path, size);
    return [...sizes];
  }

  /** `len` bytes of the file at `path`, from `offset` if given, else all of it. */
  async read(path: string, len: number, offset?: number): Promise<Uint8Array | undefined> {
    const entry = this.index.get(path);
    const local = await this.local(path);
    let data: ArrayBuffer;
    if (local) {
      data = await (offset === undefined ? local : local.slice(offset, offset + len)).arrayBuffer();
    } else if (entry) {
      // The hash in the URL: an HTTP cache can't answer with an older version.
      const url = `${this.base}/${path.split("/").map(encodeURIComponent).join("/")}?v=${entry.hash ?? entry.size}`;
      const range = offset === undefined ? undefined : `bytes=${offset}-${offset + len - 1}`;
      const response = await fetchRetried(url, range ? { headers: { Range: range } } : {});
      if (!response.data) return undefined;
      data = response.data;
      this.stats.fetched += data.byteLength;
      this.stats.requests++;
      this.stats.byPath[path] = (this.stats.byPath[path] ?? 0) + data.byteLength;
      // A server that ignores Range sends the whole file.
      if (offset !== undefined && response.status === 200) data = data.slice(offset, offset + len);
      if (offset === undefined && entry.hash && data.byteLength === entry.size) await this.store(this.cache, entry.hash, data);
    } else {
      return undefined;
    }
    return data.byteLength === len ? new Uint8Array(data) : undefined;
  }

  /** A file the program wrote: kept, so it's there next time. */
  async write(path: string, data: Uint8Array): Promise<void> {
    if (!this.persistAsked) {
      // Ask the browser not to clear the saves when it needs space (Safari may decline).
      this.persistAsked = true;
      navigator.storage.persist?.().then((granted) => console.log(`persistent storage: ${granted}`));
    }
    if (await this.store(this.files, path, data)) this.written.set(path, data.byteLength);
    else this.log(`Couldn't save ${path}.\n`);
  }

  /** The program deleted `path` (or renamed it). A file the server has comes back next time. */
  async remove(path: string): Promise<void> {
    if (!this.written.delete(path)) return;
    try {
      const [dir, name] = await parent(this.files, path, false);
      await dir.removeEntry(name);
    } catch (e) {
      console.error(`couldn't delete ${path}: ${e}`);
    }
  }

  /** The copy of `path` here: what the program wrote, else the current download. */
  private async local(path: string): Promise<File | undefined> {
    try {
      if (this.written.has(path)) {
        const [dir, name] = await parent(this.files, path, false);
        return await (await dir.getFileHandle(name)).getFile();
      }
      const entry = this.index.get(path);
      if (!entry?.hash) return undefined;
      const file = await (await this.cache.getFileHandle(entry.hash)).getFile();
      return file.size === entry.size ? file : undefined;
    } catch {
      return undefined;
    }
  }

  /** Write `data` to `path` under `dir`; false (and the reason in the console) if it failed. */
  private async store(dir: Dir, path: string, data: BufferSource): Promise<boolean> {
    try {
      const [at, name] = await parent(dir, path, true);
      const writable = await (await at.getFileHandle(name, { create: true })).createWritable();
      await writable.write(data);
      await writable.close();
      return true;
    } catch (e) {
      console.error(`couldn't store ${path}: ${e}`);
      return false;
    }
  }

  /** Delete downloads the index no longer lists: old versions of files. */
  private async prune() {
    const current = new Set([...this.index.values()].map((e) => e.hash));
    const old: string[] = [];
    for await (const [name] of entries(this.cache)) if (!current.has(name)) old.push(name);
    for (const name of old) await this.cache.removeEntry(name).catch(() => {});
  }

  /** Until December 2026 the program's directory held its downloads and what it wrote together,
   * at their paths. A file that is the server's (same path and hash) becomes a download, and any
   * other one is kept as written. */
  private async migrate(dir: Dir) {
    const old: [string, FileSystemHandle][] = [];
    for await (const entry of entries(dir)) if (entry[0] !== "files" && entry[0] !== "cache") old.push(entry);
    for (const [name, handle] of old) {
      const paths = handle.kind === "directory" ? await listFiles(handle as Dir, name + "/") : [[name, 0] as [string, number]];
      for (const [path] of paths) {
        const [at, file] = await parent(dir, path, false);
        const data = await (await (await at.getFileHandle(file)).getFile()).arrayBuffer();
        const entry = this.index.get(path);
        const download = entry?.hash !== undefined && entry.size === data.byteLength && (await hash(data)) === entry.hash;
        // Keep the old copy until the new one is stored.
        if (!(await this.store(download ? this.cache : this.files, download ? entry!.hash! : path, data))) return;
      }
      await dir.removeEntry(name, { recursive: true });
    }
  }
}

/** The first 16 hex digits of the SHA-256 of `data`, as tools/web_index.py writes them. */
async function hash(data: ArrayBuffer): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return [...digest.slice(0, 8)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** The directory holding `path` ("System/Engine.u") under `dir`, made if `create`, and the name. */
async function parent(dir: Dir, path: string, create: boolean): Promise<[Dir, string]> {
  const parts = path.split("/").filter(Boolean);
  for (const part of parts.slice(0, -1)) dir = await dir.getDirectoryHandle(part, { create });
  return [dir, parts[parts.length - 1]!];
}

function entries(dir: Dir): AsyncIterable<[string, FileSystemHandle]> {
  return (dir as any).entries();
}

/** Every file under `dir` with its size, as [path, size]. */
async function listFiles(dir: Dir, prefix = ""): Promise<[string, number][]> {
  const out: [string, number][] = [];
  for await (const [name, handle] of entries(dir)) {
    const path = prefix + name;
    if (handle.kind === "directory") out.push(...(await listFiles(handle as Dir, path + "/")));
    else out.push([path, (await (handle as FileSystemFileHandle).getFile()).size]);
  }
  return out;
}
