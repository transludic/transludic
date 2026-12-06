// A program's files: the server's, listed in its index and downloaded when the program opens
// them, and the ones the program wrote (saves, settings), which take their place. Both are kept
// in the origin private file system (OPFS), under <program>/:
//   files/<path>  what the program wrote, laid out like its file tree; it persists.
//   cache/<hash>  downloaded files by the content hash in the index, so a file that changes on
//                 the server is downloaded again. Entries the index no longer lists are deleted.
//   cache/<hash>.<n>  the n-th 1 MB chunk of a file the program reads in parts (32 MB and more),
//                 fetched with a Range request the first time it's needed.
// This runs in its own worker (io.ts), which reads the program's files straight into its wasm
// memory, where host/src/fs.rs caches what it reads in parts: the bytes are held once, there.

import { diag } from "./diag.js";

type Dir = FileSystemDirectoryHandle;
type SyncHandle = { read(into: Uint8Array, options: { at: number }): number; getSize(): number; close(): void };

/** Files this big and larger are fetched and kept in chunks of this size, so a session downloads
 * the parts of a 450 MB archive it reads, not all of it. */
const CHUNK = 1 << 20;
const CHUNKED = 32 << 20;
/** Downloads (cache/) held open for reading, at most: the most recently read. */
const OPEN_HANDLES = 128;
/** Read-ahead: a file read in parts whose reads follow one another (each starts where the last
 * ended, STREAK times in a row: two blocks read one after the other in an archive's index are no
 * stream) gets its next chunks fetched before the program asks, this many ahead of the read, at
 * most PREFETCH_LANES requests at a time. A file can have READERS such streams at once (an archive
 * playing music and a movie); a new one replaces the least recently read, whose waiting
 * prefetches are dropped. */
const AHEAD = 2;
const STREAK = 2;
const PREFETCH_LANES = 2;
const READERS = 4;
/** Downloads that couldn't be stored (a full disk) are kept in memory instead, at most this many
 * bytes, least recently read dropped first; otherwise every read of them would download them
 * again (WebKitGTK fetched a 25 MB archive 47 times). Where the browser can't store any
 * (WebKitGTK), up to MEM_BYTES_NO_STORAGE: a game's whole working set (Deus Ex reads ~190 MB
 * into its first map, Unreal Tournament ~190 MB), else the large packages thrash it. */
const MEM_BYTES = 96 << 20;
const MEM_BYTES_NO_STORAGE = 256 << 20;

/** fetch with the response's body, tried again a few times when the request or its body fails
 * without an HTTP answer (a dropped connection, the COOP/COEP service worker stopped mid-response):
 * one lost read of a game file ends the game (Unreal Tournament's loader stops at a short read).
 * So is a server error (5xx); another HTTP error status is returned as is. */
/** How long a fetch may go without progress (ms; ?fetchtimeout=ms): no response headers, or no
 * bytes of the body, for that long. A request the server or the browser never answers would
 * otherwise hold the program's read, and the program, for good. Such a stall is aborted and the
 * request made again, as often as it takes (a slow link that keeps delivering is never cut off,
 * whatever the size). */
const FETCH_TIMEOUT_MS = Number(new URLSearchParams(location.search).get("fetchtimeout") ?? 20000);

class Stalled extends Error {}

/** One attempt: the response and its whole body, aborted after FETCH_TIMEOUT_MS without progress. */
async function fetchOnce(url: string, init: RequestInit): Promise<{ status: number; data?: ArrayBuffer }> {
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const watch = () => {
    clearTimeout(timer);
    timer = setTimeout(() => abort.abort(new Stalled(`no progress in ${FETCH_TIMEOUT_MS} ms`)), FETCH_TIMEOUT_MS);
  };
  watch();
  try {
    const response = await fetch(url, { ...init, signal: abort.signal });
    if (!response.ok || !response.body) return { status: response.status };
    watch();
    const reader = response.body.getReader();
    const parts: Uint8Array[] = [];
    let size = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      parts.push(value);
      size += value.length;
      watch();
    }
    const data = new Uint8Array(size);
    let at = 0;
    for (const p of parts) {
      data.set(p, at);
      at += p.length;
    }
    return { status: response.status, data: data.buffer };
  } catch (e) {
    // (An abort rejects with the reason given.)
    throw abort.signal.aborted && abort.signal.reason instanceof Stalled ? abort.signal.reason : e;
  } finally {
    clearTimeout(timer);
  }
}

async function fetchRetried(url: string, init: RequestInit): Promise<{ status: number; data?: ArrayBuffer }> {
  for (let attempt = 1, failed = 0; ; attempt++) {
    try {
      const r = await fetchOnce(url, init);
      if (r.status >= 500 && failed < 4) throw new Error(`HTTP ${r.status}`);
      return r;
    } catch (e) {
      // A stall is tried again for good (the program waits on it either way); other failures
      // (errors, a server error status) give up after 5.
      if (!(e instanceof Stalled) && ++failed === 5) throw e;
      console.log(`fetch ${url}: ${e}; trying again (attempt ${attempt + 1})`);
      await new Promise((ok) => setTimeout(ok, 250 * 2 ** Math.min(attempt, 4)));
    }
  }
}

export class ProgramFiles {
  /** What the program wrote, by path, with its size. */
  private written = new Map<string, number>();

  /** Downloads open for reading, by name in cache/, least recently used first: sync access
   * handles (a read is a system call, straight into the wasm memory), or where the browser has
   * none, or won't give one (another tab of the program holds it), the file. */
  private open = new Map<string, SyncHandle | File>();
  /** When a download's sync access handle was refused, so it isn't asked for at every read. */
  private refused = new Map<string, number>();
  /** The browser's sync access handles don't read into a SharedArrayBuffer: read into this, then copy. */
  private bounce: Uint8Array | undefined;
  /** The read under way waited on the network (stats). */
  private netWait = false;
  /** Downloads under way, by name in cache/, until stored: the program's reads and read-ahead
   * share them, so a piece is fetched once and never read while it's being written. */
  private inflight = new Map<string, Promise<Uint8Array | undefined>>();
  /** The same downloads' writes to cache/: true once stored. */
  private storing = new Map<string, Promise<boolean>>();
  /** Downloads that couldn't be stored, by name in cache/, least recently read first. */
  private mem = new Map<string, Uint8Array>();
  private memBytes = 0;
  /** Names in cache/ (complete or not: a read checks the size). */
  private have = new Set<string>();
  /** The browser can write OPFS files here (WebKitGTK's workers can't: no createWritable or
   * createSyncAccessHandle), so downloads are stored, not kept in memory. */
  private canStore = "createWritable" in FileSystemFileHandle.prototype || "createSyncAccessHandle" in FileSystemFileHandle.prototype;
  /** Per file read in parts: where its recent reads ended, the most recently read last. */
  private readers = new Map<string, Reader[]>();
  /** Chunks to fetch ahead, in order, and how many fetches of them are under way. */
  private ahead: Prefetch[] = [];
  private aheadBusy = 0;

  /** Bytes and requests fetched from the server, in all and by file, requests under way, and reads
   * by kind (for test harnesses, telemetry and a hosted build's start screen). */
  stats = {
    fetched: 0, requests: 0, inflight: 0, byPath: {} as Record<string, number>, reads: 0, handleReads: 0, fileReads: 0,
    /** The program's time waiting on reads (ms; it is blocked for each): in all, the longest, and
     * the part and number of reads that waited on the network (a request made for them, or one
     * already under way), and the reads that took over a frame (16 ms). */
    waitMs: 0, waitMax: 0, netWaitMs: 0, netWaits: 0, slowWaits: 0,
    /** Read-ahead: chunks fetched ahead, and reads served from memory (unstorable downloads). */
    prefetched: 0, memReads: 0,
  };

  private constructor(
    private index: Map<string, { size: number; hash?: string; url?: string }>,
    private base: string,
    private files: Dir,
    private cache: Dir,
    private log: (text: string) => void,
  ) {}

  /** The files of program `name`: index at URL `index`, files under URL `base`, and `extra`
   * files ([path, size, hash, URL]) from elsewhere. `reset` deletes what it wrote and the
   * downloads. Problems are reported through `log`. */
  static async open(name: string, index: string, base: string, reset: boolean, log: (text: string) => void, extra: [string, number, string, string][] = []) {
    const root = await navigator.storage.getDirectory();
    if (reset) {
      // Fails while another tab of the program has its files open.
      await root.removeEntry(name, { recursive: true }).catch((e) => {
        if (e?.name !== "NotFoundError") log(`Couldn't delete the saved files and downloads (${e}): close other tabs running the game.\n`);
      });
    }
    const dir = await root.getDirectoryHandle(name, { create: true });
    // The index is what says a file changed: never an old copy of it.
    const list: [string, number, string?][] = await (await fetch(index, { cache: "no-cache" })).json();
    const files = new ProgramFiles(
      new Map<string, { size: number; hash?: string; url?: string }>([
        ...list.map(([path, size, hash]): [string, { size: number; hash?: string }] => [path, hash === undefined ? { size } : { size, hash }]),
        ...extra.map(([path, size, hash, url]): [string, { size: number; hash: string; url: string }] => [path, { size, hash, url }]),
      ]),
      base,
      await dir.getDirectoryHandle("files", { create: true }),
      await dir.getDirectoryHandle("cache", { create: true }),
      log,
    );
    const proto = FileSystemFileHandle.prototype;
    if (!("createWritable" in proto) && !("createSyncAccessHandle" in proto)) log("This browser can't save files: saves won't be kept.\n");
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

  /** Fill `into` (a view of the program's memory) with the file at `path` from `offset`; false
   * if there's no such file or it's shorter. */
  async read(path: string, into: Uint8Array, offset = 0): Promise<boolean> {
    const begin = performance.now();
    this.netWait = false;
    const ok = await this.readInto(path, into, offset);
    const ms = performance.now() - begin;
    this.stats.waitMs += ms;
    this.stats.waitMax = Math.max(this.stats.waitMax, ms);
    if (this.netWait) {
      this.stats.netWaitMs += ms;
      this.stats.netWaits++;
    }
    if (ms > 16) this.stats.slowWaits++;
    // The program takes a failed read for a missing file (a game may stop on it): say so.
    if (!ok) {
      const entry = this.index.get(path);
      console.warn(`read ${path}: ${into.length} bytes at ${offset} not available` +
        ` (${this.written.has(path) ? `written, ${this.written.get(path)} bytes` : entry ? `${entry.size} bytes on the server` : "no such file"})`);
    }
    return ok;
  }

  /** The pieces of the server's files read, in the order first read: [path, chunk] (-1: the whole
   * file). A run's list is a program's working set (`<tree>-workset.json`, prefetched at start). */
  private touched = new Map<string, [string, number]>();

  workset(): [string, number][] {
    return [...this.touched.values()];
  }

  private touch(path: string, n: number) {
    const k = `${path}\u0000${n}`;
    if (!this.touched.has(k)) this.touched.set(k, [path, n]);
  }

  /** Download the pieces of a working set that aren't here yet, a few at a time, before the
   * program needs them: [path, chunk] as workset() lists them. */
  async prefetch(list: [string, number][], progress: (have: number, total: number) => void): Promise<void> {
    type Piece = [string, { size: number; hash?: string }, string, number | undefined, number];
    const todo: Piece[] = [];
    let total = 0, have = 0;
    for (const [path, n] of list) {
      const entry = this.index.get(path);
      if (!entry?.hash || this.written.has(path)) continue;
      const piece: Piece = n < 0 || entry.size < CHUNKED
        ? [path, entry, entry.hash, undefined, entry.size]
        : [path, entry, `${entry.hash}.${n}`, n * CHUNK, Math.min(CHUNK, entry.size - n * CHUNK)];
      if (todo.some((t) => t[2] === piece[2])) continue;
      total += piece[4];
      todo.push(piece);
    }
    let last = 0, next = 0;
    const lanes = Array.from({ length: 6 }, async () => {
      while (next < todo.length) {
        const [path, entry, name, offset, size] = todo[next++]!;
        try {
          if (!this.open.has(name) && !this.mem.has(name) && (await this.cachedSize(name)) !== size) {
            await this.fetchStored(path, entry, name, offset, size);
          }
        } catch (e) {
          console.warn(`prefetch ${path}: ${e}`);
        }
        have += size;
        if (performance.now() - last > 200) {
          last = performance.now();
          progress(have, total);
        }
      }
    });
    await Promise.all(lanes);
    progress(have, total);
  }

  private async readInto(path: string, into: Uint8Array, offset: number): Promise<boolean> {
    this.stats.reads++;
    const end = offset + into.length;
    if (this.written.has(path)) {
      // What the program wrote changes, so it's read from a fresh File each time.
      try {
        const [dir, name] = await parent(this.files, path, false);
        const file = await (await dir.getFileHandle(name)).getFile();
        if (end > file.size) return false;
        into.set(new Uint8Array(await file.slice(offset, end).arrayBuffer()));
        return true;
      } catch {
        return false;
      }
    }
    const entry = this.index.get(path);
    if (!entry || end > entry.size) return false;
    if (!entry.hash) {
      // Not in the index's cacheable form: from the server each time.
      this.netWait = true;
      const data = await this.download(path, entry, offset, into.length);
      if (!data) return false;
      into.set(data);
      return true;
    }
    if (entry.size < CHUNKED) {
      this.touch(path, -1);
      // Whole: one request, then every read of it is local.
      if (await this.readLocal(entry.hash, entry.size, into, offset)) return true;
      this.netWait = true;
      const data = await this.fetchPiece(path, entry, entry.hash, undefined, entry.size);
      if (!data) return false;
      into.set(data.subarray(offset, end));
      return true;
    }
    this.readAhead(path, entry, offset, end);
    for (let at = offset; at < end; ) {
      const n = Math.floor(at / CHUNK);
      const size = Math.min(CHUNK, entry.size - n * CHUNK);
      const piece = into.subarray(at - offset, Math.min(end, n * CHUNK + size) - offset);
      const from = at - n * CHUNK;
      this.touch(path, n);
      if (!(await this.readLocal(`${entry.hash}.${n}`, size, piece, from))) {
        this.netWait = true;
        const data = await this.fetchPiece(path, entry, `${entry.hash}.${n}`, n * CHUNK, size);
        if (!data) return false;
        piece.set(data.subarray(from, from + piece.length));
      }
      at += piece.length;
    }
    return true;
  }

  /** Fill `into` from the download `name` (`size` bytes) at `at`, from memory or cache/, waiting
   * for it if it's being downloaded; false if it isn't here. */
  private async readLocal(name: string, size: number, into: Uint8Array, at: number): Promise<boolean> {
    const pending = this.inflight.get(name);
    if (pending) {
      this.netWait = true;
      const data = await pending.catch(() => undefined);
      if (data) {
        into.set(data.subarray(at, at + into.length));
        return true;
      }
    }
    const kept = this.mem.get(name);
    if (kept) {
      this.mem.delete(name); // most recently read: last
      this.mem.set(name, kept);
      this.stats.memReads++;
      into.set(kept.subarray(at, at + into.length));
      return true;
    }
    return this.readCached(name, size, into, at);
  }

  /** The download `name` in cache/ (the piece of `path` at `offset`, `size` bytes, or the whole
   * file): fetched once however many ask for it meanwhile, and stored after it's handed out, so
   * the program doesn't wait on the write. Kept in memory if it can't be stored. */
  private fetchPiece(path: string, entry: { size: number; hash?: string }, name: string, offset: number | undefined, size: number): Promise<Uint8Array | undefined> {
    const pending = this.inflight.get(name);
    if (pending) return pending;
    const data = (offset === undefined ? this.download(path, entry) : this.download(path, entry, offset, size))
      .then((d) => (d && d.length === size ? d : undefined));
    this.inflight.set(name, data);
    const stored = data
      .then(async (d) => {
        if (!d) return false;
        // A piece already open for reading is complete: not written over (it may be held).
        if (this.open.has(name)) return true;
        if (this.canStore && (await this.store(this.cache, name, d))) {
          this.have.add(name);
          return true;
        }
        this.keep(name, d);
        return false;
      })
      .catch(() => false)
      .finally(() => {
        this.inflight.delete(name);
        this.storing.delete(name);
      });
    this.storing.set(name, stored);
    return data;
  }

  /** Fetch and store the download `name` like fetchPiece (sharing a download under way); true
   * once it's in cache/. */
  private async fetchStored(path: string, entry: { size: number; hash?: string }, name: string, offset: number | undefined, size: number): Promise<boolean> {
    const data = this.fetchPiece(path, entry, name, offset, size);
    const stored = this.storing.get(name);
    await data;
    return stored ? stored : false;
  }

  /** Keep the download `name` in memory (it couldn't be stored), within the limit. */
  private keep(name: string, data: Uint8Array) {
    const limit = this.canStore ? MEM_BYTES : MEM_BYTES_NO_STORAGE;
    if (data.length > limit / 2) return;
    const had = this.mem.get(name);
    if (had) this.memBytes -= had.length;
    this.mem.delete(name);
    this.mem.set(name, data);
    this.memBytes += data.length;
    for (const [old, d] of this.mem) {
      if (this.memBytes <= limit) break;
      this.mem.delete(old);
      this.memBytes -= d.length;
    }
  }

  /** Read-ahead for a read of `path` (chunked) from `offset` to `end`: if it starts where one of
   * the file's recent reads ended, fetch the chunks after it that aren't here. */
  private readAhead(path: string, entry: { size: number; hash?: string }, offset: number, end: number) {
    let readers = this.readers.get(path);
    if (!readers) this.readers.set(path, (readers = []));
    const i = readers.findIndex((r) => r.end === offset);
    if (i < 0) {
      readers.push({ end, streak: 0, dropped: false });
      if (readers.length > READERS) readers.shift()!.dropped = true;
      return;
    }
    const reader = readers.splice(i, 1)[0]!;
    reader.end = end;
    readers.push(reader);
    if (++reader.streak < STREAK) return;
    const last = Math.min(Math.floor((end - 1) / CHUNK) + AHEAD, Math.ceil(entry.size / CHUNK) - 1);
    for (let n = Math.floor((end - 1) / CHUNK) + 1; n <= last; n++) {
      const name = `${entry.hash}.${n}`;
      if (this.have.has(name) || this.inflight.has(name) || this.mem.has(name) || this.ahead.some((p) => p.name === name)) continue;
      this.ahead.push({ path, entry, name, n, reader });
    }
    this.pumpAhead();
  }

  private pumpAhead() {
    while (this.aheadBusy < PREFETCH_LANES && this.ahead.length) {
      const p = this.ahead.shift()!;
      // Its reader was replaced (the program stopped reading that way), or it came meanwhile.
      if (p.reader.dropped || this.have.has(p.name) || this.inflight.has(p.name) || this.mem.has(p.name)) continue;
      this.aheadBusy++;
      const size = Math.min(CHUNK, p.entry.size - p.n * CHUNK);
      this.stats.prefetched++;
      this.fetchPiece(p.path, p.entry, p.name, p.n * CHUNK, size)
        .catch((e) => console.log(`read-ahead ${p.name}: ${e}`))
        .finally(() => {
          this.aheadBusy--;
          this.pumpAhead();
        });
    }
  }

  /** `len` bytes of a file from the server at `offset`, or all of it. */
  private async download(path: string, entry: { size: number; hash?: string }, offset?: number, len?: number) {
    const range = offset === undefined ? undefined : `bytes=${offset}-${offset + len! - 1}`;
    if (this.stats.requests === 0) diag("first file fetch", { path, range });
    this.stats.inflight++;
    const response = await fetchRetried(this.url(path, entry), range ? { headers: { Range: range } } : {}).finally(() => this.stats.inflight--);
    if (this.stats.requests === 0) diag("first file response", { path, status: response.status, bytes: response.data?.byteLength });
    // The program sees a failed read as a missing file: say why here.
    if (!response.data) {
      console.warn(`read ${path}${range ? ` (${range})` : ""}: HTTP ${response.status}`);
      return undefined;
    }
    this.stats.fetched += response.data.byteLength;
    this.stats.requests++;
    this.stats.byPath[path] = (this.stats.byPath[path] ?? 0) + response.data.byteLength;
    // A server that ignores Range sends the whole file.
    const data = offset !== undefined && response.status === 200 ? response.data.slice(offset, offset + len!) : response.data;
    if (offset !== undefined && data.byteLength !== len) {
      console.warn(`read ${path} (${range}): ${data.byteLength} bytes (HTTP ${response.status}), not ${len}`);
      return undefined;
    }
    return new Uint8Array(data);
  }

  /** The server's URL of a file. The hash in it: an HTTP cache can't answer with an older
   * version. */
  private url(path: string, entry: { size: number; hash?: string; url?: string }): string {
    if (entry.url) return `${entry.url}?v=${entry.hash ?? entry.size}`;
    return `${this.base}/${path.split("/").map(encodeURIComponent).join("/")}?v=${entry.hash ?? entry.size}`;
  }

  /** Fill `into` from the download `name` in cache/ (`size` bytes when complete) at `at`; false
   * if it isn't there (yet). */
  private async readCached(name: string, size: number, into: Uint8Array, at: number): Promise<boolean> {
    let source = this.open.get(name);
    // A file read without a handle because another tab held it: ask again now and then.
    const refused = this.refused.get(name);
    if (source instanceof File && refused !== undefined && performance.now() - refused > 2000) source = undefined;
    source ??= await this.openCached(name, size);
    if (!source) return false;
    this.open.delete(name); // most recently used: last
    this.open.set(name, source);
    if (this.open.size > OPEN_HANDLES) {
      const [oldest, old] = this.open.entries().next().value!;
      this.open.delete(oldest);
      if (!(old instanceof File)) old.close();
    }
    if (source instanceof File) {
      this.stats.fileReads++;
      into.set(new Uint8Array(await source.slice(at, at + into.length).arrayBuffer()));
      return true;
    }
    this.stats.handleReads++;
    if (!this.bounce) {
      try {
        return source.read(into, { at }) === into.length;
      } catch (e) {
        if (!(e instanceof TypeError)) throw e;
        console.log(`sync access handles don't read into shared memory (${e}): copying`);
        this.bounce = new Uint8Array(CHUNK);
      }
    }
    for (let done = 0; done < into.length; ) {
      if (this.bounce.length < into.length - done) this.bounce = new Uint8Array(into.length - done);
      const n = source.read(this.bounce.subarray(0, into.length - done), { at: at + done });
      if (n <= 0) return false;
      into.set(this.bounce.subarray(0, n), done);
      done += n;
    }
    return true;
  }

  /** A sync access handle on the download `name`, else the file; undefined if it's missing or
   * incomplete. */
  private async openCached(name: string, size: number): Promise<SyncHandle | File | undefined> {
    let handle: FileSystemFileHandle;
    try {
      handle = await this.cache.getFileHandle(name);
    } catch {
      return undefined;
    }
    const refused = this.refused.get(name);
    if ("createSyncAccessHandle" in handle && !(refused && performance.now() - refused < 2000)) {
      try {
        // Read-only where the browser has the mode (Chrome): other tabs of the program can read too.
        const sync = (await (handle as any).createSyncAccessHandle({ mode: "read-only" })) as SyncHandle;
        this.refused.delete(name);
        if (sync.getSize() === size) return sync;
        sync.close();
        return undefined;
      } catch (e) {
        // Held by another tab (or a reloaded page's worker not gone yet): read the file for now.
        this.refused.set(name, performance.now());
        console.log(`no sync access handle for ${name} (${e}): reading the file`);
      }
    }
    const file = await handle.getFile();
    return file.size === size ? file : undefined;
  }

  /** A file the program wrote: kept, so it's there next time (true), and read back from here. */
  async write(path: string, data: Uint8Array): Promise<boolean> {
    if (await this.store(this.files, path, data)) {
      this.written.set(path, data.byteLength);
      return true;
    }
    this.log(`Couldn't save ${path}.\n`);
    return false;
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

  /** Write `data` to `path` under `dir`; false (and the reason in the console) if it failed.
   * Through a sync access handle where the browser has no createWritable (Safari before 26). */
  private async store(dir: Dir, path: string, data: Uint8Array | ArrayBuffer): Promise<boolean> {
    let created: [Dir, string] | undefined;
    try {
      const [at, name] = await parent(dir, path, true);
      if (!(await at.getFileHandle(name).then(() => true, () => false))) created = [at, name];
      const handle = await at.getFileHandle(name, { create: true });
      if (!("createWritable" in handle)) {
        const sync = await (handle as any).createSyncAccessHandle();
        try {
          sync.truncate(0);
          const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
          if (sync.write(bytes, { at: 0 }) !== bytes.length) throw new Error("short write");
          sync.flush();
        } finally {
          sync.close();
        }
        return true;
      }
      const writable = await handle.createWritable();
      await writable.write(data as BufferSource);
      await writable.close();
      return true;
    } catch (e) {
      console.error(`couldn't store ${path}: ${e}`);
      // Not left behind empty or partial: the next start would take it for what the program wrote,
      // e.g. Unreal Tournament's settings, which then read as empty and open its first-run wizard.
      if (created) await created[0].removeEntry(created[1]).catch(() => {});
      return false;
    }
  }

  /** What the program wrote (saves, settings), as [path, bytes] (saves.ts exports them). */
  async readWritten(): Promise<[string, Uint8Array][]> {
    const out: [string, Uint8Array][] = [];
    for (const path of [...this.written.keys()].sort()) {
      const [dir, name] = await parent(this.files, path, false);
      out.push([path, new Uint8Array(await (await (await dir.getFileHandle(name)).getFile()).arrayBuffer())]);
    }
    return out;
  }

  /** Download every file of the index that isn't here yet (whole, or in its chunks), so the
   * program runs with no network (offline.ts). `progress` gets the bytes there and in all, now and
   * then. Returns them, and the files that failed. */
  async downloadAll(progress: (have: number, total: number) => void): Promise<{ have: number; total: number; failed: string[] }> {
    const proto = FileSystemFileHandle.prototype;
    // (WebKitGTK: neither, so nothing downloaded could be kept.)
    if (!("createWritable" in proto) && !("createSyncAccessHandle" in proto)) throw new Error("this browser can't store files (no createWritable or createSyncAccessHandle)");
    // What's here, by name in cache/ with its size: a complete download has its whole size.
    const here = new Map<string, number>();
    for await (const [name, handle] of entries(this.cache)) {
      if (handle.kind === "file") here.set(name, (await (handle as FileSystemFileHandle).getFile()).size);
    }
    // The pieces to get: [path, entry, name in cache/, offset, size] (no offset: the whole file).
    type Piece = [string, { size: number; hash?: string }, string, number | undefined, number];
    const todo: Piece[] = [];
    let total = 0, have = 0;
    const failed: string[] = [];
    for (const [path, entry] of this.index) {
      if (this.written.has(path)) continue; // the program's own copy is the one it reads
      total += entry.size;
      if (!entry.hash) {
        // Read from the server every time: it can't be played offline.
        failed.push(path);
        continue;
      }
      if (entry.size < CHUNKED) {
        if (here.get(entry.hash) === entry.size) have += entry.size;
        else todo.push([path, entry, entry.hash, undefined, entry.size]);
        continue;
      }
      for (let n = 0; n * CHUNK < entry.size; n++) {
        const size = Math.min(CHUNK, entry.size - n * CHUNK);
        const name = `${entry.hash}.${n}`;
        if (here.get(name) === size) have += size;
        else todo.push([path, entry, name, n * CHUNK, size]);
      }
    }
    progress(have, total);
    let last = 0;
    const one = async ([path, entry, name, offset, size]: Piece) => {
      // The program may have downloaded it meanwhile (its own reads go on during this).
      if (this.open.has(name) || (await this.cachedSize(name)) === size) {
        have += size;
        return;
      }
      // Shared with the program's reads and read-ahead: never two writes of one piece at once.
      if (!(await this.fetchStored(path, entry, name, offset, size))) {
        if (!failed.includes(path)) failed.push(path);
        return;
      }
      have += size;
      if (performance.now() - last > 200) {
        last = performance.now();
        progress(have, total);
      }
    };
    // A few at a time: many small files, and the big ones in 1 MB chunks.
    let next = 0;
    const lanes = Array.from({ length: 6 }, async () => {
      while (next < todo.length) {
        const piece = todo[next++]!;
        await one(piece).catch((e) => {
          console.error(`download ${piece[0]}: ${e}`);
          if (!failed.includes(piece[0])) failed.push(piece[0]);
        });
      }
    });
    await Promise.all(lanes);
    progress(have, total);
    return { have, total, failed };
  }

  /** The size of download `name` in cache/, or undefined if there's none. */
  private async cachedSize(name: string): Promise<number | undefined> {
    try {
      return (await (await this.cache.getFileHandle(name)).getFile()).size;
    } catch {
      return undefined;
    }
  }

  /** Delete downloads the index no longer lists: old versions of files. */
  private async prune() {
    const current = new Set([...this.index.values()].map((e) => e.hash));
    const old: string[] = [];
    // A whole file is <hash>, a chunk <hash>.<n>.
    for await (const [name] of entries(this.cache)) {
      if (!current.has(name.split(".")[0])) old.push(name);
      else this.have.add(name);
    }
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

/** A stream of reads in a file: where its last read ended, how many reads in a row followed
 * the one before; `dropped` once it's replaced. */
interface Reader {
  end: number;
  streak: number;
  dropped: boolean;
}

/** A chunk to fetch ahead (`name` in cache/, chunk `n` of `path`) for `reader`. */
interface Prefetch {
  path: string;
  entry: { size: number; hash?: string };
  name: string;
  n: number;
  reader: Reader;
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
