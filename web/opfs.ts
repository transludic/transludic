// A program's files: the server's, listed in its index and downloaded as the program reads them,
// and the ones the program wrote (saves, settings), which take their place. Both are kept in the
// origin private file system (OPFS), under <program>/:
//   files/<path>  what the program wrote, laid out like its file tree; it persists.
//   cache/<hash>  a whole download, by the content hash in the index, so a file that changes on
//                 the server is downloaded again. Entries the index no longer lists are deleted.
//   cache/<hash>.c<n>  the n-th 256 KB chunk of a file (1 MB and larger) the program read in
//                 parts, fetched with a Range request when first read. A whole copy, once here,
//                 replaces its chunks.
// This runs in its own worker (io.ts), which reads the program's files straight into its wasm
// memory, where host/src/fs.rs caches what it reads in parts: the bytes are held once, there.
//
// What's fetched when:
// - The program's reads wait only for the bytes they read (a 26 MB package read for 1.6 MB costs
//   about that), unless the whole file is cheaper on the wire: a server that gzips (GitHub Pages)
//   sends a whole file compressed, but a Range request uncompressed (the browser asks for identity
//   with a Range), so a file read mostly is fetched whole. The working set (`<tree>-workset.json`,
//   recorded by a test run, written by the build) lists them (`whole`).
// - The working set's first set (what the program read before its first frame) is fetched in
//   parallel as soon as the files are open, in the order it was read, alongside the program's
//   start: the program then finds most of its reads here or on their way.
// - After the first frame, a fill downloads the rest at low priority: the working set's later sets
//   first (the first level), then every other file. It pauses while the program waits on the
//   network or reads heavily, and drops a large download under way when the program has to wait
//   for another. When the program starts reading a set's pieces (a level load), the rest of that
//   set comes at once, in parallel. Once it's all here, the program runs offline.


/** A read's waits for the network; `local`: none allowed (read's WOULD_WAIT). */
interface Wait { net: boolean; outside: boolean; local?: boolean }
/** A local read (`read`) that would have waited for a download: the host's answer 3. */
export const WOULD_WAIT = 3;

/** Where `fetch` reads to: the length of a read, nothing copied (a fetch waits for the pieces
 * that aren't here; a view of the whole read would be a buffer that size). */
class Sink {
  constructor(readonly length: number) {}
  set(_data: Uint8Array, _at?: number): void {}
  subarray(begin: number, end = this.length): Sink {
    return new Sink(Math.max(0, Math.min(end, this.length) - begin));
  }
}
type Into = Uint8Array | Sink;
import { diag } from "./diag.js";

type Dir = FileSystemDirectoryHandle;
type SyncHandle = { read(into: Uint8Array, options: { at: number }): number; getSize(): number; close(): void };
type Entry = { size: number; hash?: string; url?: string };

/** Files this big and larger are fetched and kept in chunks of CHUNK: host/src/fs.rs reads such
 * files in blocks of the same size, so each block the program misses is one chunk. Smaller ones
 * are fetched whole (one request). */
const CHUNK = 256 << 10;
const CHUNKED = 1 << 20;
/** The largest file fetched whole when it could be fetched in chunks: a whole download is held in
 * memory until stored (Red Alert's MAIN.MIX is 454 MB). */
const WHOLE_MAX = 32 << 20;
/** Downloads (cache/) held open for reading, at most: the most recently read. */
const OPEN_HANDLES = 128;
/** Read-ahead: a file read in parts whose reads follow one another (each starts where the last
 * ended, STREAK times in a row: two blocks read one after the other in an archive's index are no
 * stream) gets its next chunks fetched before the program asks, AHEAD chunks ahead of the read, at
 * most PREFETCH_LANES requests at a time. A file can have READERS such streams at once (an archive
 * playing music and a movie); a new one replaces the least recently read, whose waiting
 * prefetches are dropped. */
const AHEAD = 4;
const STREAK = 2;
const PREFETCH_LANES = 2;
const READERS = 4;
/** Requests at a time for a working set the program is reading (eager), and for the fill. On
 * HTTP/1.1 (6 connections a host) that leaves room for the program's own reads. */
const EAGER_LANES = 4;
const FILL_LANES = 2;
/** The fill starts nothing new while the program waits on the network, until this long after (a
 * level load alternates network waits and work: the fill would take the gaps' bandwidth, and the
 * next wait would share it; the training map's load at 5 Mbps took 10% longer with 300 ms), or
 * while it reads heavily (a level load from what's here): BUSY_READS reads or BUSY_MS of waiting
 * on reads in the last BUSY_WINDOW_MS. */
const QUIET_MS = 2000;
const BUSY_WINDOW_MS = 500;
const BUSY_READS = 40;
const BUSY_MS = 100;
/** A fill download (a chunk) with more than this still to come is dropped when the program has to
 * wait for another download (it would share the bandwidth), and fetched again later; a whole file,
 * with more than WAIT_FILL_MAX to come. */
const ABORT_REMAINING = 64 << 10;
/** A whole file the fill is downloading, with more than this still to come, isn't waited for by a
 * read of it: the read fetches its chunks (and the fill's download is dropped). A dropped whole
 * file that's much cheaper whole on the wire is fetched whole again (WHOLE_RETRIES times at most),
 * else in chunks. */
const WHOLE_RETRIES = 3;
const WAIT_FILL_MAX = 512 << 10;
/** Downloads that couldn't be stored (a full disk) are kept in memory instead, at most this many
 * bytes, least recently read dropped first; otherwise every read of them would download them
 * again (WebKitGTK fetched a 25 MB archive 47 times). Where the browser can't store any
 * (WebKitGTK), up to MEM_BYTES_NO_STORAGE: a game's whole working set (Deus Ex reads ~190 MB
 * into its first map, Unreal Tournament ~190 MB), else the large packages thrash it. */
const MEM_BYTES = 96 << 20;
const MEM_BYTES_NO_STORAGE = 256 << 20;

/** How long a fetch may go without progress (ms; ?fetchtimeout=ms): no response headers, or no
 * bytes of the body, for that long. A request the server or the browser never answers would
 * otherwise hold the program's read, and the program, for good. Such a stall is aborted and the
 * request made again, as often as it takes (a slow link that keeps delivering is never cut off,
 * whatever the size). */
const FETCH_TIMEOUT_MS = ((ms) => (Number.isFinite(ms) && ms > 0 ? ms : 20000))(Number(new URLSearchParams(location.search).get("fetchtimeout") || NaN));

class Stalled extends Error {}

/** An attempt's abort: on `outer` (a dropped download), or after FETCH_TIMEOUT_MS without
 * progress (`progress()` at each step); `done()` when the attempt ends. */
function watchdog(outer: AbortSignal | undefined) {
  const abort = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const progress = () => {
    clearTimeout(timer);
    timer = setTimeout(() => abort.abort(new Stalled(`no progress in ${FETCH_TIMEOUT_MS} ms`)), FETCH_TIMEOUT_MS);
  };
  const onOuter = () => abort.abort();
  outer?.addEventListener("abort", onOuter);
  progress();
  return {
    signal: abort.signal,
    progress,
    stalled: () => abort.signal.aborted && abort.signal.reason instanceof Stalled,
    done: () => {
      clearTimeout(timer);
      outer?.removeEventListener("abort", onOuter);
    },
  };
}

/** A program's working set (`<tree>-workset.json`, tools: test_hosted.mjs --record, build.py):
 * the pieces it read, in sets in the order read (the first: before its first frame), as
 * [path, chunk] (-1: the whole file) in chunks of `chunk` bytes; the files to fetch whole at
 * their first read (`whole`), and files' sizes on the wire when the server compresses whole
 * answers (`wire`), by path. Until December 2026 a working set was a bare list of [path, chunk]
 * in 1 MB chunks (files of 32 MB and more), downloaded before the program started. */
export interface Workset {
  v: 2;
  chunk: number;
  sets: { name: string; pieces: [string, number][] }[];
  whole?: string[];
  wire?: Record<string, number>;
}

/** A download under way: the program's (fg), one it'll read soon (eager: a working set it's
 * reading, read-ahead), or the fill's. Its bytes so far, of `total`. */
type Cls = "fg" | "eager" | "fill";
const RANK: Record<Cls, number> = { fill: 0, eager: 1, fg: 2 };
interface Flight {
  data: Promise<Uint8Array | undefined>;
  cls: Cls;
  abort: AbortController;
  got: number;
  total: number;
  aborted: boolean;
  /** A whole file (not a chunk). */
  whole: boolean;
  /** `data` has settled: reading it waits for nothing (a local read takes it). */
  done?: boolean;
}
/** A piece to fetch: chunk `n` of `path` (-1: whole), for working set `set` (-1: the fill's rest). */
interface Job {
  path: string;
  entry: Entry;
  n: number;
  set: number;
}

/** A file name as a URL path segment: percent-encoded, except for the characters RFC 3986 allows
 * in a segment as they are (pchar: sub-delims, ':' and '@'). The dev server (vite's sirv) maps a
 * URL to a file with decodeURI, which leaves %40, %3A, %24, %26, %2C, %3B and %3D encoded:
 * encodeURIComponent's "WetLayer%40WetPS.fxcb" was looked up literally and answered with the
 * page's HTML (Crysis's shader cache, issue 2202). '+' stays encoded (some servers read it as a
 * space), as do '#', '?' and '%'. */
export function pathSegment(name: string): string {
  return encodeURIComponent(name).replace(/%(40|3A|24|26|2C|3B|3D)/gi, (m) => decodeURIComponent(m));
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
  /** Downloads under way, by name in cache/, until stored: the program's reads, read-ahead and the
   * fill share them, so a piece is fetched once and never read while it's being written. */
  private inflight = new Map<string, Flight>();
  /** The same downloads' writes to cache/: true once stored. */
  private storing = new Map<string, Promise<boolean>>();
  /** Downloads that couldn't be stored, by name in cache/, least recently read first. */
  private mem = new Map<string, Uint8Array>();
  private memBytes = 0;
  /** Names in cache/ (complete or not: a read checks the size). */
  private have = new Set<string>();
  /** The browser can write OPFS files here (WebKitGTK's workers can't: no createWritable or
   * createSyncAccessHandle), so downloads are stored, not kept in memory. */
  private canStore = typeof FileSystemFileHandle !== "undefined" &&
    ("createWritable" in FileSystemFileHandle.prototype || "createSyncAccessHandle" in FileSystemFileHandle.prototype);
  /** Why the browser gave no storage, where it gave none (open): the files are in memory. */
  ephemeral: string | undefined;
  /** Per file read in parts: where its recent reads ended, the most recently read last. */
  private readers = new Map<string, Reader[]>();
  /** Chunks to fetch ahead, in order, and how many fetches of them are under way. */
  private ahead: Prefetch[] = [];
  private aheadBusy = 0;
  /** The server answered a Range request with the whole file, or with something else than the
   * bytes asked for (a compressed slice): whole files from now on. */
  private noRange = false;
  /** Files whose Range answers' bodies failed twice (a compressed slice that can't be decoded,
   * or a link that drops them): fetched whole (WHOLE_MAX at most), Range staying on for others. */
  private rangeBroken = new Set<string>();
  /** Per file, a whole answer to a Range request being read (see download). */
  private wholeAnswers = new Map<string, Promise<Uint8Array | undefined>>();

  /** The working set: its sets' pieces still to fetch, whether each is fetched now (eager: the
   * first set from the start, a later one once the program reads from it), and how many of its
   * pieces are still to come (then `done` is called). */
  private sets: { name: string; eager: boolean; jobs: Job[]; left: number; done?: (() => void) | undefined }[] = [];
  /** A queued piece's set, by name in cache/. */
  private setOf = new Map<string, number>();
  /** Files to fetch whole at their first read, and files' sizes on the wire (Workset). */
  private wholeFirst = new Set<string>();
  private wire = new Map<string, number>();
  /** Files whose whole download the fill dropped: filled in chunks instead; and how often a
   * file's whole download was dropped. */
  private chunksOnly = new Set<string>();
  private wholeDrops = new Map<string, number>();
  /** The fill: started (after the first frame), its other pieces (planned once the working set's
   * are fetched), downloads under way (eager, fill), forced (Download for offline: all at once). */
  private fill: { started: boolean; rest?: Job[] | undefined; planning?: boolean; forced: boolean; failed: Set<string>; done?: (() => void) | undefined } =
    { started: false, forced: false, failed: new Set() };
  private eagerBusy = 0;
  private fillBusy = 0;
  private pumpTimer: ReturnType<typeof setTimeout> | undefined;
  /** Bytes here of each file (fill progress), once counted (startFill), and in all. */
  private present: Map<string, number> | undefined;
  /** The index's files by content hash (countPresent). */
  private sameHash: Map<string, [string, Entry][]> | undefined;
  private presentBytes = 0;
  private totalBytes = 0;
  /** The program's reads waiting on the network now, since when, and when the last ended. */
  private waitingNow = 0;
  private waitingSince: number | undefined;
  private waitEnded = 0;
  /** Of them, waits for a piece in no working set's queue (a load the sets didn't record, e.g. a
   * level other than the recorded one): a later set the program read from (promoted) starts
   * nothing new meanwhile, so it doesn't take that load's bandwidth for pieces the load may not
   * read (the training map shares two thirds of its pieces with Liberty Island's set). */
  private outsideNow = 0;
  /** The program's recent reads: [ended at, ms], for the fill's pause. */
  private recent: [number, number][] = [];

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
    /** Of `fetched`: the fill's bytes and requests (in the background, after the first frame), and
     * the requests under way other than the fill's; fill downloads dropped for the program's reads
     * and the bytes they had; whether Range requests were given up (noRange). */
    fillFetched: 0, fillRequests: 0, fgInflight: 0, aborted: 0, abortedBytes: 0, noRange: false,
    /** The fill's progress: bytes of the game's files here and in all (once counted), done. */
    fill: { have: 0, total: 0, done: false, started: false },
  };

  private constructor(
    private index: Map<string, Entry>,
    private base: string,
    private files: Dir,
    private cache: Dir,
    private log: (text: string) => void,
  ) {}

  /** The files of program `name`: index at URL `index`, files under URL `base`, and `extra`
   * files ([path, size, hash, URL]) from elsewhere. `reset` deletes what it wrote and the
   * downloads. Problems are reported through `log`. */
  static async open(name: string, index: string, base: string, reset: boolean, log: (text: string) => void, extra: [string, number, string, string][] = []) {
    // Without OPFS (Safari's and WebKit's private browsing: getDirectory fails with UnknownError,
    // issue 1598) the program's files live in memory for this session: what it writes is kept
    // until the page closes, downloads in the bounded memory cache, and there's no fill.
    let dir: Dir;
    let ephemeral: string | undefined;
    try {
      const root = await navigator.storage.getDirectory();
      if (reset) {
        // Fails while another tab of the program has its files open.
        await root.removeEntry(name, { recursive: true }).catch((e) => {
          if (e?.name !== "NotFoundError") log(`Couldn't delete the saved files and downloads (${e}): close other tabs running the game.\n`);
        });
      }
      dir = await root.getDirectoryHandle(name, { create: true });
    } catch (e) {
      ephemeral = String(e);
      log(`This browser gives the page no storage (${ephemeral}; private browsing?): saves last only until the page closes.\n`);
      dir = new MemDir() as unknown as Dir;
    }
    // The index is what says a file changed: never an old copy of it.
    // A row's optional fourth element: where the file is, relative to the program's files (a file
    // the site keeps once for every program, e.g. ../shared/fonts/<hash>/tahoma.ttf, which the
    // program sees as C:\\windows\\Fonts\\tahoma.ttf: tools/web_index.py --shared).
    const list: [string, number, string?, string?][] = await (await fetch(index, { cache: "no-cache" })).json();
    const dirUrl = new URL(base.endsWith("/") ? base : `${base}/`, self.location.href);
    const files = new ProgramFiles(
      new Map<string, Entry>([
        ...list.map(([path, size, hash, at]): [string, Entry] => [
          path,
          at !== undefined
            ? hash === undefined
              ? { size, url: new URL(at, dirUrl).href }
              : { size, hash, url: new URL(at, dirUrl).href }
            : hash === undefined
              ? { size }
              : { size, hash },
        ]),
        ...extra.map(([path, size, hash, url]): [string, Entry] => [path, { size, hash, url }]),
      ]),
      base,
      await dir.getDirectoryHandle("files", { create: true }),
      await dir.getDirectoryHandle("cache", { create: true }),
      log,
    );
    if (ephemeral !== undefined) {
      files.canStore = false;
      files.ephemeral = ephemeral;
    } else if (!files.canStore) log("This browser can't save files: saves won't be kept.\n");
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
   * if there's no such file or it's shorter. `local`: WOULD_WAIT instead of waiting for a
   * download (the program's thread waits for it with its turn handed over, `fetch`, and reads
   * again: issue 1880); what it needs is asked for meanwhile, `into` may be part filled. */
  async read(path: string, into: Into, offset = 0, local = false): Promise<boolean | typeof WOULD_WAIT> {
    const begin = performance.now();
    const wait: Wait = { net: false, outside: false, local };
    let ok = false;
    try {
      ok = await this.readInto(path, into, offset, wait);
    } catch (e) {
      if (e !== WOULD_WAIT) throw e;
      return WOULD_WAIT;
    } finally {
      const now = performance.now();
      const ms = now - begin;
      this.stats.waitMs += ms;
      this.stats.waitMax = Math.max(this.stats.waitMax, ms);
      if (wait.net) {
        this.stats.netWaitMs += ms;
        this.stats.netWaits++;
        if (--this.waitingNow === 0) {
          this.waitingSince = undefined;
          this.waitEnded = now;
          this.pump(); // the fill may go on
        }
        if (wait.outside && --this.outsideNow === 0) this.pump();
      }
      if (ms > 16) this.stats.slowWaits++;
      this.recent.push([now, ms]);
      if (this.recent.length > 256) this.recent.splice(0, 128);
    }
    // The program takes a failed read for a missing file (a game may stop on it): say so.
    if (!ok) {
      const entry = this.index.get(path);
      console.warn(`read ${path}: ${into.length} bytes at ${offset} not available` +
        ` (${this.written.has(path) ? `written, ${this.written.get(path)} bytes` : entry ? `${entry.size} bytes on the server` : "no such file"})`);
    }
    return ok;
  }

  /** Wait until `len` bytes of `path` from `offset` (all of it: undefined) are here, as a read
   * would (the host's fetch_file, before its local read: see `read`). */
  async fetch(path: string, offset: number, len?: number): Promise<boolean> {
    // (The program's own files, and those read from the server each time, wait for nothing here:
    // the read that follows reads them.)
    const entry = this.index.get(path);
    if (this.written.has(path) || (entry && !entry.hash)) return true;
    const size = len ?? (entry?.size ?? 0) - offset;
    return (await this.read(path, new Sink(Math.max(0, size)), offset)) === true;
  }

  /** How long the program has been waiting on the network (ms; 0: it isn't). */
  waitingMs(): number {
    return this.waitingSince === undefined ? 0 : performance.now() - this.waitingSince;
  }

  /** The read `wait` waits on the network (stats, the loading indicator, the fill's pause). Fill
   * downloads with much still to come make way. */
  private netWait(wait: Wait, outside = false) {
    // (Before the wait's stats: a local read waits for nothing.)
    if (wait.local) throw WOULD_WAIT;
    if (outside && !wait.outside) {
      wait.outside = true;
      this.outsideNow++;
    }
    if (wait.net) return;
    wait.net = true;
    if (this.waitingNow++ === 0) this.waitingSince = performance.now();
    for (const [, f] of this.inflight) {
      if (f.cls === "fill" && !f.aborted && f.total - f.got > (f.whole ? WAIT_FILL_MAX : ABORT_REMAINING)) {
        f.aborted = true;
        this.stats.aborted++;
        this.stats.abortedBytes += f.got;
        f.abort.abort();
      }
    }
  }

  /** The pieces of the server's files read, in the order first read: [path, chunk] (-1: the whole
   * file), and where the sets end (marks). A run's lists are a program's working set. */
  private touched = new Map<string, [string, number]>();
  private marks: [string, number][] = [];

  /** The pieces read so far (the old working set's form, 1 MB chunks for files of 32 MB and more,
   * for tools that read it). */
  workset(): [string, number][] {
    const out = new Map<string, [string, number]>();
    for (const [path, n] of this.touched.values()) {
      const size = this.index.get(path)?.size ?? 0;
      const p: [string, number] = n < 0 || size < 32 << 20 ? [path, -1] : [path, Math.floor((n * CHUNK) / (1 << 20))];
      out.set(`${p[0]}\u0000${p[1]}`, p);
    }
    return [...out.values()];
  }

  /** End the working set's current set at this point (the first frame, a menu, a level). */
  mark(name: string): number {
    if (!this.marks.some(([m]) => m === name)) this.marks.push([name, this.touched.size]);
    return this.touched.size;
  }

  /** The working set read so far, in sets ending at the marks (the pieces after the last mark
   * aren't in a set), and the bytes in each. */
  worksets(): { chunk: number; sets: { name: string; pieces: [string, number][]; bytes: number }[]; after: number } {
    const all = [...this.touched.values()];
    const sets = [];
    let from = 0;
    for (const [name, to] of this.marks) {
      const pieces = all.slice(from, to);
      sets.push({ name, pieces, bytes: pieces.reduce((b, [path, n]) => b + this.pieceSize(this.index.get(path)!, n), 0) });
      from = to;
    }
    return { chunk: CHUNK, sets, after: all.length - from };
  }

  private touch(path: string, n: number) {
    const k = `${path}\u0000${n}`;
    if (!this.touched.has(k)) this.touched.set(k, [path, n]);
  }

  /** A piece's name in cache/, and its offset and size (chunk n, or the whole file: n < 0). */
  private pieceName(entry: Entry, n: number): string {
    return n < 0 ? entry.hash! : `${entry.hash}.c${n}`;
  }
  private pieceSize(entry: Entry, n: number): number {
    return n < 0 ? entry.size : Math.min(CHUNK, entry.size - n * CHUNK);
  }
  private chunks(entry: Entry): number {
    return Math.ceil(entry.size / CHUNK);
  }

  /** Whether the piece is here (stored or in memory), or its whole file is. */
  private here(entry: Entry, n: number): boolean {
    const whole = entry.hash!;
    if (this.have.has(whole) || this.mem.has(whole)) return true;
    if (n < 0) return false;
    const name = this.pieceName(entry, n);
    return this.have.has(name) || this.mem.has(name);
  }

  /** Whether the whole file at `path` is here (stored or in memory: written by the program, or
   * every piece of the server's), so reading it fetches nothing. */
  isHere(path: string): boolean {
    if (this.written.has(path)) return true;
    const entry = this.index.get(path);
    if (!entry?.hash) return false;
    return entry.size === 0 || this.here(entry, -1) || this.chunksHere(entry, 0, entry.size);
  }

  /** Whether the chunks of `entry` from `offset` to `end` are all here (stored or in memory). */
  private chunksHere(entry: Entry, offset: number, end: number): boolean {
    for (let n = Math.floor(offset / CHUNK); n <= Math.floor((end - 1) / CHUNK); n++) if (!this.here(entry, n)) return false;
    return true;
  }

  /** Take a working set (`<tree>-workset.json`): its first set is fetched now, in parallel with
   * the program's start; the others by the fill. */
  useWorkset(ws: Workset) {
    for (const path of ws.whole ?? []) if ((this.index.get(path)?.size ?? 0) <= WHOLE_MAX) this.wholeFirst.add(path);
    for (const [path, size] of Object.entries(ws.wire ?? {})) this.wire.set(path, size);
    for (const set of ws.sets) this.addSet(set.name, set.pieces, ws.chunk, this.sets.length === 0);
    this.pump();
  }

  /** Queue a set of pieces ([path, chunk] in chunks of `chunk` bytes; -1: the whole file). */
  private addSet(name: string, pieces: [string, number][], chunk: number, eager: boolean): number {
    const i = this.sets.length;
    const jobs: Job[] = [];
    const seen = new Set<string>();
    // Where downloads can't be stored they're kept in memory (MEM_BYTES_NO_STORAGE, least
    // recently read dropped first): a set fetched ahead past half of that would drop its own
    // first pieces, the ones read first, before the program reads them. The rest comes as read.
    let budget = this.canStore ? Infinity : MEM_BYTES_NO_STORAGE / 2;
    const add = (path: string, entry: Entry, n: number) => {
      const name = this.pieceName(entry, n);
      if (seen.has(name) || this.setOf.has(name)) return;
      if ((budget -= this.pieceSize(entry, n)) < 0) return;
      seen.add(name);
      this.setOf.set(name, i);
      jobs.push({ path, entry, n, set: i });
    };
    for (const [path, n] of pieces) {
      const entry = this.index.get(path);
      if (!entry?.hash || this.written.has(path)) continue;
      if (n < 0 || entry.size < CHUNKED) {
        add(path, entry, -1);
        continue;
      }
      // In this build's chunks.
      const first = Math.floor((n * chunk) / CHUNK);
      const last = Math.min(Math.floor(((n + 1) * chunk - 1) / CHUNK), this.chunks(entry) - 1);
      for (let k = first; k <= last; k++) add(path, entry, k);
    }
    this.sets.push({ name, eager, jobs, left: jobs.length });
    return i;
  }

  /** Download the pieces of a working set in the old form (a list: Workset) before the program
   * starts, as before December 2026. */
  async prefetch(list: [string, number][], progress: (have: number, total: number) => void): Promise<void> {
    const i = this.addSet("prefetch", list, 1 << 20, true);
    const set = this.sets[i]!;
    const total = set.jobs.reduce((b, j) => b + this.pieceSize(j.entry, j.n), 0);
    const timer = setInterval(() => {
      const left = set.jobs.reduce((b, j) => b + this.pieceSize(j.entry, j.n), 0);
      progress(total - left, total);
    }, 200);
    await new Promise<void>((ok) => {
      set.done = ok;
      if (set.left === 0) ok();
      this.pump();
    });
    clearInterval(timer);
    progress(total, total);
  }

  /** The program drew its first frame: the fill starts (unless `?nofill`, or downloads can't be
   * stored). */
  startFill(enabled: boolean) {
    if (this.fill.started) return;
    this.fill.started = true;
    this.stats.fill.started = true;
    if (!enabled || !this.canStore) {
      this.fill.rest = [];
      return;
    }
    this.countPresent().then(() => this.pump());
  }

  /** Download everything that isn't here yet, all at once (Download for offline): resolves when
   * done, with the bytes here and in all, and the files that failed. `progress` gets the bytes
   * now and then. */
  async downloadAll(progress: (have: number, total: number) => void): Promise<{ have: number; total: number; failed: string[] }> {
    // (WebKitGTK: neither, so nothing downloaded could be kept.)
    if (this.ephemeral !== undefined) throw new Error("this browser gives the page no storage (private browsing?): open it in a normal window to play offline");
    if (!this.canStore) throw new Error("this browser can't store files (no createWritable or createSyncAccessHandle)");
    this.fill.started = true;
    this.stats.fill.started = true;
    this.fill.forced = true;
    for (const set of this.sets) set.eager = true;
    // Planned again (unless a plan is on its way): what's missing now, so what failed before is
    // tried again, also when the fill still had pieces to go (a piece queued twice is fetched once).
    if (!this.fill.planning) this.fill.rest = undefined;
    this.fill.failed.clear();
    this.stats.fill.done = false;
    await this.countPresent();
    const timer = setInterval(() => progress(this.presentBytes, this.totalBytes), 200);
    await new Promise<void>((ok) => {
      this.fill.done = ok;
      this.pump();
    });
    clearInterval(timer);
    this.fill.forced = false;
    const failed = [...this.fill.failed];
    for (const [path, entry] of this.index) if (!entry.hash && !this.written.has(path)) failed.push(path);
    progress(this.presentBytes, this.totalBytes);
    return { have: this.presentBytes, total: this.totalBytes, failed };
  }

  /** Count what's here (cache/, by file) for the fill's progress: once (callers share it). */
  private countPresent(): Promise<void> {
    if (this.present) return Promise.resolve();
    return (this.counting ??= this.scanPresent().finally(() => (this.counting = undefined)));
  }
  private counting: Promise<void> | undefined;
  /** Pieces stored while the count scans (stored()), and the names it saw. */
  private storedDuringCount: [string, Entry, number][] | undefined;

  private async scanPresent() {
    this.storedDuringCount = [];
    const seen = new Set<string>();
    // (Files with the same contents share a download: the Deus Ex demo's Default.ini and DeusEx.ini.)
    const byHash = new Map<string, [string, Entry][]>();
    let total = 0;
    for (const [path, entry] of this.index) {
      if (this.written.has(path)) continue;
      total += entry.size;
      if (entry.hash) byHash.set(entry.hash, [...(byHash.get(entry.hash) ?? []), [path, entry]]);
    }
    const present = new Map<string, number>();
    const whole = new Set<string>();
    for await (const [name, handle] of entries(this.cache)) {
      if (handle.kind !== "file") continue;
      seen.add(name);
      const m = /^([0-9a-f]+)(?:\.c(\d+))?$/.exec(name);
      const files = m && byHash.get(m[1]!);
      if (!files) continue;
      const size = (await (handle as FileSystemFileHandle).getFile()).size;
      const n = m[2] === undefined ? -1 : Number(m[2]);
      for (const [path, entry] of files) {
        if (size !== this.pieceSize(entry, n)) continue;
        if (n < 0) whole.add(path);
        else if (!whole.has(path)) present.set(path, (present.get(path) ?? 0) + size);
      }
    }
    this.sameHash = byHash;
    for (const path of whole) present.set(path, this.index.get(path)!.size);
    // Pieces kept in memory count too (they couldn't be stored).
    this.present = present;
    this.presentBytes = [...present.values()].reduce((a, b) => a + b, 0);
    this.totalBytes = total;
    // What was stored meanwhile and the scan didn't see (it went past, or not yet there).
    const during = this.storedDuringCount;
    this.storedDuringCount = undefined;
    for (const [path, entry, n] of during) if (!seen.has(this.pieceName(entry, n))) this.stored(path, entry, n);
    this.updateFillStats();
  }

  private updateFillStats() {
    this.stats.fill.have = Math.min(this.presentBytes, this.totalBytes);
    this.stats.fill.total = this.totalBytes;
  }

  /** A piece of `path` was stored: count it (fill progress). */
  private stored(path: string, entry: Entry, n: number) {
    if (!this.present) {
      this.storedDuringCount?.push([path, entry, n]);
      return;
    }
    for (const [p] of this.sameHash?.get(entry.hash!) ?? [[path, entry]]) {
      if (this.written.has(p)) continue;
      const had = this.present.get(p) ?? 0;
      const now = n < 0 ? entry.size : Math.min(entry.size, had + this.pieceSize(entry, n));
      this.present.set(p, now);
      this.presentBytes += now - had;
    }
    this.updateFillStats();
  }

  /** The fill's other pieces: every file of the index not here, whole or its missing chunks,
   * whichever is less on the wire (a whole file compresses; its chunks don't). */
  private async planRest(): Promise<Job[]> {
    // Not a game that would take over half the storage left (Hitman's 4.5 GB on an iPad): then
    // only what the program reads, and its working set. (Download for offline asks for it all.)
    const need = this.totalBytes - this.presentBytes;
    const est = await navigator.storage.estimate?.().catch(() => undefined);
    if (!this.fill.forced && est?.quota !== undefined && est.usage !== undefined && need > (est.quota - est.usage) / 2) {
      this.log(`background download: not the rest of the game (${(need / 2 ** 20).toFixed(0)} MB; ${((est.quota - est.usage) / 2 ** 20).toFixed(0)} MB of storage left)\n`);
      return [];
    }
    const here = new Map<string, number>();
    for await (const [name, handle] of entries(this.cache)) {
      if (handle.kind === "file") here.set(name, (await (handle as FileSystemFileHandle).getFile()).size);
    }
    const jobs: Job[] = [];
    for (const [path, entry] of this.index) {
      if (!entry.hash || this.written.has(path)) continue;
      if (here.get(entry.hash) === entry.size || this.mem.has(entry.hash)) continue;
      if (entry.size < CHUNKED) {
        jobs.push({ path, entry, n: -1, set: -1 });
        continue;
      }
      const missing: number[] = [];
      let bytes = 0;
      for (let n = 0; n < this.chunks(entry); n++) {
        const size = this.pieceSize(entry, n);
        if (here.get(this.pieceName(entry, n)) !== size && !this.mem.has(this.pieceName(entry, n))) {
          missing.push(n);
          bytes += size;
        }
      }
      if (!missing.length) continue;
      // (Without Range requests, its missing chunks come with the whole file.)
      if (this.noRange) jobs.push({ path, entry, n: -1, set: -1 });
      else if (!this.chunksOnly.has(path) && missing.length > 1 && entry.size <= WHOLE_MAX && (this.wire.get(path) ?? entry.size) <= bytes) jobs.push({ path, entry, n: -1, set: -1 });
      else for (const n of missing) jobs.push({ path, entry, n, set: -1 });
    }
    // Small files first: many games read a few of them when a level starts.
    jobs.sort((a, b) => (a.n < 0 ? a.entry.size : CHUNK) - (b.n < 0 ? b.entry.size : CHUNK));
    return jobs;
  }

  /** Whether the fill should start nothing new now: the program waits on the network, or did a
   * moment ago, or reads a lot (a level load from what's here). */
  private fillPaused(now: number): boolean {
    if (this.fill.forced) return false;
    if (this.waitingNow > 0 || now - this.waitEnded < QUIET_MS) return true;
    let reads = 0, ms = 0;
    for (let i = this.recent.length - 1; i >= 0; i--) {
      const [at, t] = this.recent[i]!;
      if (now - at > BUSY_WINDOW_MS) break;
      reads++;
      ms += t;
    }
    return reads >= BUSY_READS || ms >= BUSY_MS;
  }

  /** Start what can start: the eager sets' pieces, then (after the first frame, when the program
   * isn't busy) the fill's. */
  private pump() {
    const held = !this.fill.forced && this.outsideNow > 0;
    for (const [i, set] of this.sets.entries()) {
      if (!set.eager) continue;
      if (i > 0 && held && set.jobs.length) {
        clearTimeout(this.pumpTimer);
        this.pumpTimer = setTimeout(() => this.pump(), 100);
        continue;
      }
      while (set.jobs.length && this.eagerBusy < (this.fill.forced ? EAGER_LANES + FILL_LANES : EAGER_LANES)) this.run(set.jobs.shift()!, "eager");
    }
    if (!this.fill.started || this.stats.fill.done || !this.present) return;
    const now = performance.now();
    if (this.fillPaused(now)) {
      clearTimeout(this.pumpTimer);
      this.pumpTimer = setTimeout(() => this.pump(), 100);
      return;
    }
    while (this.fillBusy < FILL_LANES) {
      const set = this.sets.find((s) => !s.eager && s.jobs.length);
      let job = set?.jobs.shift();
      if (!job) {
        if (!this.fill.rest) {
          if (this.fill.planning || this.sets.some((s) => s.left > 0)) return;
          this.fill.planning = true;
          this.planRest().then((rest) => {
            this.fill.rest = rest;
            this.fill.planning = false;
            this.log(`background download: ${rest.length} pieces to go\n`);
            this.pump();
          }, (e) => {
            this.fill.planning = false;
            console.error(`fill: ${e}`);
          });
          return;
        }
        job = this.fill.rest.shift();
      }
      if (!job) {
        if (this.fillBusy === 0 && this.eagerBusy === 0) this.fillDone();
        return;
      }
      this.run(job, "fill");
    }
  }

  private fillDone() {
    if (this.stats.fill.done) return;
    this.stats.fill.done = true;
    this.log(`background download done: ${(this.presentBytes / 2 ** 20).toFixed(1)} of ${(this.totalBytes / 2 ** 20).toFixed(1)} MB here` +
      `${this.fill.failed.size ? `; failed: ${[...this.fill.failed].join(", ")}` : ""}\n`);
    this.fill.done?.();
    this.fill.done = undefined;
  }

  /** Fetch and store one job's piece (or its whole file, when that's the cheaper way). */
  private run(job: Job, cls: Cls) {
    const busy = cls === "fill" ? "fillBusy" : "eagerBusy";
    this[busy]++;
    // Queued again (dropped for the program's read): still its set's piece.
    let requeued = false;
    const go = async () => {
      const { path, entry } = job;
      let n = job.n;
      // Its whole file for a piece of a file fetched whole (the working set says it's cheaper).
      // (Not for a chunk that's here: the whole file would be fetched for nothing, or fail offline.)
      if (n >= 0 && !this.here(entry, n) && (this.noRange || (this.wholeFirst.has(path) && !this.chunksOnly.has(path)))) n = -1;
      if (this.here(entry, n) || this.storing.has(this.pieceName(entry, n))) {
        await this.storing.get(this.pieceName(entry, n));
        return;
      }
      if (this.inflight.has(entry.hash!) && n >= 0) {
        await this.inflight.get(entry.hash!)!.data;
        if (this.here(entry, n)) return;
      }
      if (cls === "eager") this.stats.prefetched++;
      const name = this.pieceName(entry, n);
      const data = this.fetchPiece(path, entry, n, cls);
      const flight = this.inflight.get(name);
      const got = await data;
      if (got) {
        await this.storing.get(name);
        return;
      }
      if (flight?.aborted) {
        // Dropped for the program's own read: again later. A whole file that isn't much cheaper
        // whole (or was dropped WHOLE_RETRIES times) in chunks: the fill's rest queues them all;
        // a set's job is its own piece (the set's other pieces of the file are queued already).
        const queue = job.set >= 0 ? this.sets[job.set]!.jobs : (this.fill.rest ??= []);
        if (n < 0 && entry.size >= CHUNKED) {
          const drops = (this.wholeDrops.get(path) ?? 0) + 1;
          this.wholeDrops.set(path, drops);
          if (drops >= WHOLE_RETRIES || (this.wire.get(path) ?? entry.size) > entry.size * 0.75) this.chunksOnly.add(path);
          // (A set's job for the whole file (the set listed it whole) too: its chunks become the
          // set's pieces, or the set would fetch it whole from byte 0 at every drop, issue 961.
          // A set's chunk job fetched whole here (wholeFirst) is queued again as it is, a chunk.)
          if (job.n < 0 && this.chunksOnly.has(path)) {
            const set = job.set >= 0 ? this.sets[job.set]! : undefined;
            for (let k = this.chunks(entry) - 1; k >= 0; k--) {
              if (this.here(entry, k)) continue;
              queue.unshift({ path, entry, n: k, set: job.set });
              if (set) {
                set.left++;
                this.setOf.set(this.pieceName(entry, k), job.set);
              }
            }
            return;
          }
        }
        queue.unshift(job);
        if (job.set >= 0) this.sets[job.set]!.left++;
        requeued = true;
        return;
      }
      this.fill.failed.add(path);
    };
    go()
      .catch((e) => {
        console.warn(`download ${job.path}: ${e}`);
        this.fill.failed.add(job.path);
      })
      .finally(() => {
        this[busy]--;
        if (job.set >= 0) {
          const set = this.sets[job.set]!;
          if (!requeued) this.setOf.delete(this.pieceName(job.entry, job.n));
          if (--set.left === 0) {
            set.done?.();
            set.done = undefined;
          }
        }
        this.pump();
      });
  }

  /** A piece of the file queued in a working set (its name in cache/), if any. */
  private inSet(entry: Entry): string | undefined {
    if (this.setOf.has(entry.hash!)) return entry.hash!;
    for (let n = 0; n < this.chunks(entry); n++) if (this.setOf.has(this.pieceName(entry, n))) return this.pieceName(entry, n);
    return undefined;
  }

  /** The program read a piece of a working set's set not fetched yet: it's loading that set (a
   * level), so the rest of it comes now, in parallel. */
  private promote(name: string) {
    const i = this.setOf.get(name);
    if (i === undefined) return;
    const set = this.sets[i]!;
    if (set.eager) return;
    set.eager = true;
    this.log(`loading "${set.name}": its ${set.jobs.length} other pieces now\n`);
    this.pump();
  }

  private async readInto(path: string, into: Into, offset: number, wait: Wait): Promise<boolean> {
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
      // Not in the index's cacheable form: from the server each time (also a local read: a
      // fetch first would download it twice).
      wait.local = false;
      this.netWait(wait);
      const got = await this.rawRange(path, entry, offset, into.length);
      if (!got) return false;
      into.set(got);
      return true;
    }
    if (into.length === 0) return true;
    const chunked = entry.size >= CHUNKED;
    if (!chunked) this.touch(path, -1);
    else for (let n = Math.floor(offset / CHUNK); n <= Math.floor((end - 1) / CHUNK); n++) this.touch(path, n);
    // Whole: here, on its way, or to fetch (a small file, or one cheaper whole).
    if (await this.readLocal(entry.hash, entry.size, into, offset, wait)) return true;
    // (Not when the chunks read are all here: a file read in chunks before, offline now.)
    if (!chunked || ((this.noRange || (this.wholeFirst.has(path) && !this.chunksOnly.has(path))) && !this.chunksHere(entry, offset, end))) {
      const queued = this.inSet(entry);
      if (queued) this.promote(queued);
      const pending = this.inflight.get(entry.hash);
      if (pending && !pending.aborted) pending.cls = "fg";
      this.netWait(wait, !queued);
      const data = await this.fetchPiece(path, entry, -1, "fg");
      if (!data) return false;
      into.set(data.subarray(offset, end));
      return true;
    }
    this.readAhead(path, entry, offset, end);
    for (let at = offset; at < end; ) {
      const n = Math.floor(at / CHUNK);
      const size = this.pieceSize(entry, n);
      const piece = into.subarray(at - offset, Math.min(end, n * CHUNK + size) - offset);
      const from = at - n * CHUNK;
      const name = this.pieceName(entry, n);
      // (The whole file may have come meanwhile.)
      if (!(await this.readLocal(entry.hash, entry.size, piece, at, wait)) && !(await this.readLocal(name, size, piece, from, wait))) {
        const outside = !this.setOf.has(name);
        this.promote(name);
        this.netWait(wait, outside);
        const data = await this.fetchPiece(path, entry, n, "fg");
        if (!data) return false;
        piece.set(data.subarray(from, from + piece.length));
      }
      at += piece.length;
    }
    return true;
  }

  /** Fill `into` from the download `name` (`size` bytes) at `at`, from memory or cache/, waiting
   * for it if it's being downloaded; false if it isn't here. A whole file the fill is downloading,
   * with much still to come, isn't waited for (the program reads its chunks instead). */
  private async readLocal(name: string, size: number, into: Into, at: number, wait: Wait): Promise<boolean> {
    const pending = this.inflight.get(name);
    if (pending && !pending.aborted && !(pending.cls === "fill" && pending.total - pending.got > WAIT_FILL_MAX && size >= CHUNKED)) {
      pending.cls = "fg";
      if (!pending.done) this.netWait(wait);
      const data = await pending.data.catch(() => undefined);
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
    if (!this.have.has(name)) return false;
    // (A fetch: it's here.)
    if (into instanceof Sink) return true;
    return this.readCached(name, size, into, at);
  }

  /** The download `name` in cache/ (chunk `n` of `path`, or the whole file: n < 0): fetched once
   * however many ask for it meanwhile, and stored after it's handed out, so the program doesn't
   * wait on the write. Kept in memory if it can't be stored. A server that answers a Range request
   * with the whole file gets it stored whole. */
  private fetchPiece(path: string, entry: Entry, n: number, cls: Cls): Promise<Uint8Array | undefined> {
    const name = this.pieceName(entry, n);
    const pending = this.inflight.get(name);
    if (pending && !pending.aborted) {
      if (RANK[cls] > RANK[pending.cls]) pending.cls = cls;
      return pending.data;
    }
    if (n >= 0 && (this.noRange || this.rangeBroken.has(path))) {
      const from = n * CHUNK;
      return this.fetchPiece(path, entry, -1, cls).then((d) => d?.slice(from, from + this.pieceSize(entry, n)));
    }
    const size = this.pieceSize(entry, n);
    const flight: Flight = { data: undefined!, cls, abort: new AbortController(), got: 0, total: size, aborted: false, whole: n < 0 };
    const counted = cls !== "fill";
    if (counted) this.stats.fgInflight++;
    flight.data = this.download(path, entry, n, flight, cls)
      .then((d) => {
        if (!d) return undefined;
        if (d.length === entry.size && n >= 0) {
          // The whole file (the server ignored the Range): store it whole, hand out the chunk (a
          // copy: a view would keep the whole file in memory with it).
          this.keepWhole(path, entry, d);
          return d.slice(n * CHUNK, n * CHUNK + size);
        }
        return d.length === size ? d : undefined;
      })
      .finally(() => {
        if (counted) this.stats.fgInflight--;
        flight.done = true;
      });
    this.inflight.set(name, flight);
    const stored: Promise<boolean> = flight.data
      .then(async (d) => (d && !this.have.has(entry.hash!) && (n < 0 || !this.storing.has(entry.hash!)) ? this.keepDownload(path, entry, n, d, true) : false))
      .catch(() => false)
      .finally(() => {
        // (An aborted download's place may have been taken by a new one.)
        if (this.inflight.get(name) === flight) this.inflight.delete(name);
        if (this.storing.get(name) === stored) this.storing.delete(name);
      });
    this.storing.set(name, stored);
    return flight.data;
  }

  /** A whole file that came for a chunk (a server ignoring Range): stored, and until then read
   * from memory, as a download of it would be (inflight, storing), so it isn't fetched again
   * meanwhile nor written twice. */
  private keepWhole(path: string, entry: Entry, d: Uint8Array) {
    const name = entry.hash!;
    if (this.have.has(name) || this.storing.has(name)) return;
    const flight: Flight = { data: Promise.resolve(d), cls: "fg", abort: new AbortController(), got: d.length, total: d.length, aborted: false, whole: true, done: true };
    if (!this.inflight.has(name)) this.inflight.set(name, flight);
    const stored: Promise<boolean> = this.keepDownload(path, entry, -1, d, true)
      .catch(() => false)
      .finally(() => {
        if (this.inflight.get(name) === flight) this.inflight.delete(name);
        if (this.storing.get(name) === stored) this.storing.delete(name);
      });
    this.storing.set(name, stored);
  }

  /** Store a download (piece `n` of `path`, -1: whole), or keep it in memory if it can't be.
   * A whole file replaces its chunks. `inflight`: its own download's entry is still in inflight. */
  private async keepDownload(path: string, entry: Entry, n: number, d: Uint8Array, inflight = false): Promise<boolean> {
    const name = this.pieceName(entry, n);
    // A piece already open for reading is complete: not written over (it may be held).
    if (this.open.has(name)) return true;
    if (!inflight && this.storing.has(name)) return this.storing.get(name)!;
    if (this.canStore && (await this.store(this.cache, name, d))) {
      this.have.add(name);
      this.stored(path, entry, n);
      if (n < 0) this.dropChunks(entry);
      return true;
    }
    this.keep(name, d);
    return false;
  }

  /** A whole file is here: its chunks go. */
  private dropChunks(entry: Entry) {
    const prefix = `${entry.hash}.c`;
    for (const name of [...this.have]) {
      if (!name.startsWith(prefix) || this.inflight.has(name)) continue;
      const held = this.open.get(name);
      if (held && !(held instanceof File)) held.close();
      this.open.delete(name);
      this.have.delete(name);
      this.cache.removeEntry(name).catch(() => {});
    }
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
  private readAhead(path: string, entry: Entry, offset: number, end: number) {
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
    const last = Math.min(Math.floor((end - 1) / CHUNK) + AHEAD, this.chunks(entry) - 1);
    for (let n = Math.floor((end - 1) / CHUNK) + 1; n <= last; n++) {
      const name = this.pieceName(entry, n);
      if (this.here(entry, n) || this.inflight.has(name) || this.ahead.some((p) => p.name === name)) continue;
      this.ahead.push({ path, entry, name, n, reader });
    }
    this.pumpAhead();
  }

  private pumpAhead() {
    while (this.aheadBusy < PREFETCH_LANES && this.ahead.length) {
      const p = this.ahead.shift()!;
      // Its reader was replaced (the program stopped reading that way), or it came meanwhile.
      if (p.reader.dropped || this.here(p.entry, p.n) || this.inflight.has(p.name)) continue;
      this.aheadBusy++;
      this.stats.prefetched++;
      this.fetchPiece(p.path, p.entry, p.n, "eager")
        .catch((e) => console.log(`read-ahead ${p.name}: ${e}`))
        .finally(() => {
          this.aheadBusy--;
          this.pumpAhead();
        });
    }
  }

  /** Chunk `n` of a file from the server (n < 0: all of it), or undefined. A Range request the
   * server answers with the whole file returns the whole file (and Range requests stop: noRange);
   * one answered with other bytes than asked for (a slice of a compressed answer) is fetched
   * again whole. Retried when the request or its body fails without an HTTP answer (a dropped
   * connection, the COOP/COEP service worker stopped mid-response): one lost read of a game file
   * ends the game (Unreal Tournament's loader stops at a short read). So is a server error (5xx);
   * other failures give up after 5. A stall (no progress for FETCH_TIMEOUT_MS) is tried again for
   * good: the program waits on it either way. */
  private async download(path: string, entry: Entry, n: number, flight: Flight | undefined, cls: Cls): Promise<Uint8Array | undefined> {
    const ranged = n >= 0 && !this.noRange;
    const offset = n * CHUNK;
    const len = ranged ? this.pieceSize(entry, n) : entry.size;
    const range = ranged ? `bytes=${offset}-${offset + len - 1}` : undefined;
    const url = this.url(path, entry);
    if (this.stats.requests === 0) diag("first file fetch", { path, range });
    this.stats.inflight++;
    try {
      // The whole file, already coming as the answer to a Range request (a server ignoring Range).
      const carrier = n < 0 ? this.wholeAnswers.get(path) : undefined;
      if (carrier) {
        const d = await carrier;
        if (d) return d;
      }
      for (let attempt = 1, failed = 0, shortBodies = 0; ; attempt++) {
        if (flight?.aborted) return undefined;
        let status = 0;
        const dog = watchdog(flight?.abort.signal);
        try {
          const init: RequestInit & { priority?: string } = {
            ...(range ? { headers: { Range: range }, cache: "no-store" as RequestCache } : {}),
            priority: cls === "fill" ? "low" : "high",
            signal: dog.signal,
          };
          const response = await fetch(url, init);
          dog.progress();
          status = response.status;
          if (status >= 500 && failed < 4) throw new Error(`HTTP ${status}`);
          if (!response.ok) {
            console.warn(`read ${path}${range ? ` (${range})` : ""}: HTTP ${status}`);
            return undefined;
          }
          if (range && status === 206) {
            // A slice of something else (GitHub Pages answers a Range with gzip accepted from the
            // compressed file): fetched whole from now on.
            const cr = /bytes (\d+)-(\d+)\/(\d+|\*)/.exec(response.headers.get("Content-Range") ?? "");
            const enc = response.headers.get("Content-Encoding");
            if ((cr && (Number(cr[1]) !== offset || (cr[3] !== "*" && Number(cr[3]) !== entry.size))) || (enc && enc !== "identity")) {
              this.giveUpRange(`${path}: ${response.headers.get("Content-Range")} ${enc ?? ""}`);
              response.body?.cancel().catch(() => {});
              return this.download(path, entry, -1, flight, cls);
            }
          }
          if (range && status === 200) {
            // The server ignores Range: the whole file comes. Requests for other chunks of it sent
            // meanwhile (the working set's lanes) get it too: one body read, the others dropped.
            this.giveUpRange(`${path}: HTTP 200 to a Range request`);
            const carrier = this.wholeAnswers.get(path);
            if (carrier) {
              response.body?.cancel().catch(() => {});
              const d = await carrier;
              if (d) return d;
              continue; // (That one was dropped: fetched again.)
            }
          }
          const whole = range && status === 200;
          const read = this.body(response, flight, whole ? entry.size : len, dog.progress);
          if (whole) {
            const carried = read.then((d) => (d?.length === entry.size ? d : undefined), () => undefined);
            this.wholeAnswers.set(path, carried);
            void carried.finally(() => {
              if (this.wholeAnswers.get(path) === carried) this.wholeAnswers.delete(path);
            });
          }
          const data = await read;
          if (!data) return undefined;
          if (range && status !== 200 && data.length !== len) {
            // A body cut short (a proxy or CDN dropping the connection) says nothing about Range
            // for other files: tried again, then this file whole if that fits, as a body that
            // fails (below). Giving Range up for good fetched every big file whole (issue 960).
            // (Not counted: what's kept is the retry's.)
            console.warn(`read ${path} (${range}): ${data.length} bytes (HTTP ${status}), not ${len}`);
            shortBodies++;
            // A file too big to fetch whole that keeps coming short: Range given up as before,
            // rather than a read that fails and ends the program.
            if (shortBodies >= 4 && entry.size > WHOLE_MAX) {
              this.giveUpRange(`${path}: ${data.length} bytes for ${range}, ${shortBodies} times`);
              return this.download(path, entry, -1, flight, cls);
            }
            throw new Error(`${data.length} bytes for ${range}`);
          }
          this.stats.fetched += data.length;
          this.stats.requests++;
          if (cls === "fill") {
            this.stats.fillFetched += data.length;
            this.stats.fillRequests++;
          }
          this.stats.byPath[path] = (this.stats.byPath[path] ?? 0) + data.length;
          if (this.stats.requests === 1) diag("first file response", { path, status, bytes: data.length });
          if (range && status === 200) {
            // The server ignores Range: the whole file came.
            if (data.length !== entry.size) return undefined;
            this.giveUpRange(`${path}: HTTP 200 to a Range request`);
            return data;
          }
          if (data.length !== len) {
            console.warn(`read ${path}: ${data.length} bytes (HTTP ${status}), not ${len}`);
            return undefined;
          }
          return data;
        } catch (e) {
          if (flight?.aborted) return undefined;
          if (!dog.stalled()) {
            failed++;
            // A body that can't be decoded (a compressed slice) fails the same way every time:
            // this file whole, if that fits in memory. Not Range for good: a dropped connection
            // fails a body too, and a server error (5xx) or a request that got no answer says
            // nothing about Range; without it a large file would come whole into memory.
            if (range && status >= 200 && status < 300 && failed >= 2 && entry.size <= WHOLE_MAX) {
              if (!this.rangeBroken.has(path)) this.log(`${path}: Range answers fail (${e}): the whole file instead.\n`);
              this.rangeBroken.add(path);
              return this.download(path, entry, -1, flight, cls);
            }
            if (failed === 5) throw e;
          }
          console.log(`fetch ${url}: ${dog.stalled() ? dog.signal.reason : e}; trying again (attempt ${attempt + 1})`);
          await new Promise((ok) => setTimeout(ok, 250 * 2 ** Math.min(attempt, 4)));
        } finally {
          dog.done();
        }
      }
    } finally {
      this.stats.inflight--;
    }
  }

  private giveUpRange(why: string) {
    if (this.noRange) return;
    this.noRange = true;
    this.stats.noRange = true;
    this.log(`Range requests don't work here (${why}): whole files from now on.\n`);
  }

  /** A response's body, counted as it comes (`flight.got`, for the fill's decisions). */
  private async body(response: Response, flight: Flight | undefined, expected: number, progress: () => void): Promise<Uint8Array | undefined> {
    if (!response.body) return new Uint8Array(await response.arrayBuffer());
    const reader = response.body.getReader();
    let out = new Uint8Array(expected);
    let got = 0;
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (got + value.length > out.length) {
        const bigger = new Uint8Array(Math.max(out.length * 2, got + value.length));
        bigger.set(out.subarray(0, got));
        out = bigger;
      }
      out.set(value, got);
      got += value.length;
      progress();
      if (flight) {
        flight.got = got;
        if (flight.aborted) {
          reader.cancel().catch(() => {});
          return undefined;
        }
      }
    }
    return got === out.length ? out : out.slice(0, got);
  }

  /** `len` bytes of a file the index has no hash for, at `offset`, from the server every time. */
  private async rawRange(path: string, entry: Entry, offset: number, len: number): Promise<Uint8Array | undefined> {
    const range = `bytes=${offset}-${offset + len - 1}`;
    this.stats.inflight++;
    try {
      for (let failed = 0; ; ) {
        const dog = watchdog(undefined);
        try {
          const response = await fetch(this.url(path, entry), { headers: { Range: range }, cache: "no-store", signal: dog.signal });
          dog.progress();
          if (response.status >= 500 && failed < 4) throw new Error(`HTTP ${response.status}`);
          if (!response.ok) {
            console.warn(`read ${path} (${range}): HTTP ${response.status}`);
            return undefined;
          }
          // As it comes, so a slow body that keeps coming isn't taken for a stall.
          const all = await this.body(response, undefined, response.status === 200 ? entry.size : len, dog.progress);
          if (!all) return undefined;
          this.stats.fetched += all.length;
          this.stats.requests++;
          // A server that ignores Range sends the whole file.
          const data = response.status === 200 ? all.subarray(offset, offset + len) : all;
          return data.length === len ? data : undefined;
        } catch (e) {
          // A stall is tried again for good, other failures 5 times.
          if (!dog.stalled() && ++failed === 5) throw e;
          console.log(`fetch ${path} (${range}): ${e}; trying again`);
          await new Promise((ok) => setTimeout(ok, 500));
        } finally {
          dog.done();
        }
      }
    } finally {
      this.stats.inflight--;
    }
  }

  /** The server's URL of a file. The hash in it: an HTTP cache can't answer with an older
   * version. */
  private url(path: string, entry: Entry): string {
    if (entry.url) return `${entry.url}?v=${entry.hash ?? entry.size}`;
    return `${this.base}/${path.split("/").map(pathSegment).join("/")}?v=${entry.hash ?? entry.size}`;
  }

  /** Fill `into` from the download `name` in cache/ (`size` bytes when complete) at `at`; false
   * if it isn't there (yet), or went (a whole file replaced its chunks). */
  private async readCached(name: string, size: number, into: Uint8Array, at: number): Promise<boolean> {
    let source = this.open.get(name);
    // A file read without a handle because another tab held it: ask again now and then.
    const refused = this.refused.get(name);
    if (source instanceof File && refused !== undefined && performance.now() - refused > 2000) source = undefined;
    source ??= await this.openOnce(name, size);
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
      try {
        into.set(new Uint8Array(await source.slice(at, at + into.length).arrayBuffer()));
      } catch (e) {
        this.open.delete(name);
        console.log(`reading ${name}: ${e}`);
        return false;
      }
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

  /** openCached, one at a time per download: reads of it meanwhile (the program's threads read
   * with the turn handed over while they wait, issue 1880) share the open, so none opens a
   * second handle (Safari's sync access handles are exclusive) or replaces one left unclosed. */
  private openOnce(name: string, size: number): Promise<SyncHandle | File | undefined> {
    let opening = this.opening.get(name);
    if (!opening) {
      opening = this.openCached(name, size).finally(() => this.opening.delete(name));
      this.opening.set(name, opening);
    }
    return opening;
  }
  private opening = new Map<string, Promise<SyncHandle | File | undefined>>();

  /** A sync access handle on the download `name`, else the file; undefined if it's missing or
   * incomplete. */
  private async openCached(name: string, size: number): Promise<SyncHandle | File | undefined> {
    let handle: FileSystemFileHandle;
    try {
      handle = await this.cache.getFileHandle(name);
    } catch {
      this.have.delete(name);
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
        this.have.delete(name); // incomplete: fetched again
        return undefined;
      } catch (e) {
        // Held by another tab (or a reloaded page's worker not gone yet): read the file for now.
        this.refused.set(name, performance.now());
        console.log(`no sync access handle for ${name} (${e}): reading the file`);
      }
    }
    try {
      const file = await handle.getFile();
      if (file.size === size) return file;
      this.have.delete(name);
      return undefined;
    } catch {
      return undefined;
    }
  }

  /** A file the program wrote: kept, so it's there next time (true), and read back from here. */
  async write(path: string, data: Uint8Array): Promise<boolean> {
    if (await this.store(this.files, path, data)) {
      // A server's file the program now has its own copy of: no longer the fill's (progress).
      const entry = this.index.get(path);
      if (this.present && entry && !this.written.has(path)) {
        this.totalBytes -= entry.size;
        this.presentBytes -= this.present.get(path) ?? 0;
        this.present.delete(path);
        this.updateFillStats();
      }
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
        // Never truncate first (issue 957): a full disk would leave the previous save empty. Grow
        // to the new length first (only that needs space, and the old bytes stay as they were),
        // then overwrite, then cut a longer old file down; on any failure, back to the old
        // length. (Awaited: Safari before 16.4 has getSize, truncate, flush and close return
        // promises.)
        const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
        let old: number | undefined;
        try {
          old = (await sync.getSize()) as number;
          if (bytes.length > old) await sync.truncate(bytes.length);
          if (sync.write(bytes, { at: 0 }) !== bytes.length) throw new Error("short write");
          if (bytes.length < old) await sync.truncate(bytes.length);
          await sync.flush();
        } catch (e) {
          if (old !== undefined) await Promise.resolve().then(() => sync.truncate(old)).catch(() => {});
          throw e;
        } finally {
          // (A close that fails after a good write doesn't make it a failed save.)
          await Promise.resolve().then(() => sync.close()).catch(() => {});
        }
        return true;
      }
      const writable = await handle.createWritable();
      try {
        await writable.write(data as BufferSource);
        await writable.close();
      } catch (e) {
        // (An aborted writable leaves the file as it was.)
        await writable.abort().catch(() => {});
        throw e;
      }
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

  /** Delete downloads the index no longer lists (old versions of files), chunks in the 1 MB form
   * used until December 2026 (`<hash>.<n>`), and chunks of files here whole. */
  private async prune() {
    const current = new Set([...this.index.values()].map((e) => e.hash));
    const names: string[] = [];
    for await (const [name] of entries(this.cache)) names.push(name);
    const whole = new Set(names.filter((n) => !n.includes(".")));
    const old: string[] = [];
    for (const name of names) {
      const [hash, rest] = name.split(".");
      if (!current.has(hash) || (rest !== undefined && (!/^c\d+$/.test(rest) || whole.has(hash!)))) old.push(name);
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
  entry: Entry;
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

/** A file of MemDir: its bytes; written whole through createWritable (store). */
class MemFile {
  readonly kind = "file";
  data = new Uint8Array(0);
  constructor(readonly name: string) {}
  async getFile(): Promise<File> {
    return new File([this.data as BlobPart], this.name);
  }
  async createWritable() {
    const parts: Uint8Array[] = [];
    return {
      write: async (d: BufferSource | string) => {
        parts.push(typeof d === "string" ? new TextEncoder().encode(d) : ArrayBuffer.isView(d) ? new Uint8Array(d.buffer, d.byteOffset, d.byteLength).slice() : new Uint8Array(d).slice());
      },
      close: async () => {
        const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
        let at = 0;
        for (const p of parts) out.set(p, (at += p.length) - p.length);
        this.data = out;
      },
      abort: async () => {},
    };
  }
}

/** A directory in memory, with the part of FileSystemDirectoryHandle this file uses: where the
 * browser gives no OPFS (open). */
class MemDir {
  readonly kind = "directory";
  private items = new Map<string, MemDir | MemFile>();
  constructor(readonly name = "") {}
  private get(name: string, kind: "file" | "directory", create: boolean | undefined) {
    let h = this.items.get(name);
    if (!h) {
      if (!create) throw new DOMException(`${name} not found`, "NotFoundError");
      this.items.set(name, (h = kind === "file" ? new MemFile(name) : new MemDir(name)));
    } else if (h.kind !== kind) throw new DOMException(`${name} is not a ${kind}`, "TypeMismatchError");
    return h;
  }
  async getDirectoryHandle(name: string, o: { create?: boolean } = {}) {
    return this.get(name, "directory", o.create);
  }
  async getFileHandle(name: string, o: { create?: boolean } = {}) {
    return this.get(name, "file", o.create);
  }
  async removeEntry(name: string, o: { recursive?: boolean } = {}) {
    const h = this.items.get(name);
    if (!h) throw new DOMException(`${name} not found`, "NotFoundError");
    if (h instanceof MemDir && h.items.size && !o.recursive) throw new DOMException(`${name} is not empty`, "InvalidModificationError");
    this.items.delete(name);
  }
  async *entries(): AsyncIterable<[string, MemDir | MemFile]> {
    for (const e of [...this.items]) yield e;
  }
  async *keys(): AsyncIterable<string> {
    for (const k of [...this.items.keys()]) yield k;
  }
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
