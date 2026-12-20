// Offline checks of the program files' loader (opfs.ts) against an in-memory OPFS and a fake
// server: reads offline after a visit that fetched files in chunks, transient Range failures, a
// server that ignores Range, the fill's progress and retries, and slow but steady bodies.
// Run: third_party/node22/bin/node web/opfs_test.mjs (needs web/node_modules: vite's oxc
// transform turns the TypeScript into JavaScript).
import { transformWithOxc } from "vite";
import { readFileSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const CHUNK = 256 << 10;
const sleep = (ms) => new Promise((ok) => setTimeout(ok, ms));

// ---- an in-memory OPFS
class FileH {
  kind = "file";
  constructor(name) { this.name = name; this.data = new Uint8Array(0); }
  async getFile() { await sleep(fs.getFileDelay); return new File([this.data], this.name); }
  async createWritable() {
    let buf = new Uint8Array(0);
    return {
      write: async (d) => {
        if (fs.failWrite) throw Object.assign(new Error("quota"), { name: "QuotaExceededError" });
        buf = new Uint8Array(d instanceof ArrayBuffer ? d : d.buffer.slice(d.byteOffset, d.byteOffset + d.byteLength)); },
      close: async () => { await sleep(fs.writeDelay); fs.writes++; this.data = buf; },
      abort: async () => { fs.aborts++; },
    };
  }
}
/** A file as Safari before 26 has it: no createWritable, only a sync access handle; a full disk
 * (fs.quota bytes) fails a truncate that grows the file and shortens a write past it. */
class SyncFileH {
  kind = "file";
  constructor(name) { this.name = name; this.data = new Uint8Array(0); }
  async getFile() { return new File([this.data], this.name); }
  async createSyncAccessHandle() {
    const f = this;
    fs.syncOpens++;
    fs.syncOpen++;
    const resize = (n) => { const d = new Uint8Array(n); d.set(f.data.subarray(0, n)); f.data = d; };
    // (Safari before 16.4: getSize, truncate, flush and close return promises.)
    const later = (f) => (fs.syncPromises ? (...a) => new Promise((ok) => ok(f(...a))) : f);
    return {
      getSize: later(() => f.data.length),
      truncate: later((n) => {
        if (n > fs.quota) throw Object.assign(new Error("quota"), { name: "QuotaExceededError" });
        resize(n);
      }),
      read(into, { at = 0 } = {}) {
        const part = f.data.subarray(at, at + into.length);
        into.set(part);
        return part.length;
      },
      write(bytes, { at = 0 } = {}) {
        const n = fs.shortWrite ? 0 : Math.max(0, Math.min(bytes.length, fs.quota - at));
        if (at + n > f.data.length) resize(at + n);
        f.data.set(bytes.subarray(0, n), at);
        return n;
      },
      flush: later(() => {}),
      close: later(() => { fs.syncOpen--; }),
    };
  }
}
class DirH {
  kind = "directory";
  constructor(name) { this.name = name; this.items = new Map(); }
  async getDirectoryHandle(name, o = {}) {
    let d = this.items.get(name);
    if (!d) {
      if (!o.create) throw Object.assign(new Error("not found"), { name: "NotFoundError" });
      this.items.set(name, (d = new DirH(name)));
    }
    return d;
  }
  async getFileHandle(name, o = {}) {
    let f = this.items.get(name);
    if (!f) {
      if (!o.create) throw Object.assign(new Error("not found"), { name: "NotFoundError" });
      this.items.set(name, (f = fs.syncOnly ? new SyncFileH(name) : new FileH(name)));
    }
    return f;
  }
  async removeEntry(name) {
    if (!this.items.delete(name)) throw Object.assign(new Error("not found"), { name: "NotFoundError" });
  }
  async *entries() { for (const e of [...this.items]) yield e; }
}
const fs = { root: new DirH(""), getFileDelay: 0, writeDelay: 0, writes: 0, syncOnly: false, quota: Infinity, failWrite: false, aborts: 0 };
globalThis.FileSystemFileHandle = FileH;
Object.defineProperty(globalThis, "navigator", {
  value: { storage: { getDirectory: async () => {
    // (WebKit's private browsing, issue 1598.)
    if (fs.noOpfs) throw new DOMException("The operation failed for an unknown transient reason (e.g. out of memory).", "UnknownError");
    return fs.root;
  }, estimate: async () => ({ quota: 1e12, usage: 0 }) } },
  configurable: true,
});
globalThis.location = { search: "?fetchtimeout=300", href: "http://x/" };
globalThis.self = globalThis;

// ---- a server: files by path; Range requests answered with 206 unless told otherwise
const server = {
  files: new Map(), // path -> bytes
  ignoreRange: false,
  offline: false,
  /** Per path: answers to give first (a status, or "drop": a failed request). */
  faults: new Map(),
  /** Per path: a body sent in this many pieces, this many ms apart. */
  slow: new Map(),
  log: [], // [path, range]
  urls: [], // each request's URL as sent
};
globalThis.fetch = async (url, init = {}) => {
  const u = new URL(url, "http://x/");
  server.urls.push(url);
  // (Offline, the page's service worker still answers with the index.)
  if (u.pathname === "/index.json") return new Response(JSON.stringify(server.index), { headers: { "Content-Type": "application/json" } });
  const path = decodeURIComponent(u.pathname.replace(/^\/files\//, ""));
  if (server.offline) {
    server.log.push([path, "offline"]);
    throw new TypeError("Failed to fetch");
  }
  const range = init.headers?.Range;
  server.log.push([path, range]);
  if (server.headerDelay) await sleep(server.headerDelay);
  const fault = server.faults.get(path)?.shift();
  if (fault === "drop") throw new TypeError("network error");
  if (typeof fault === "number") return new Response("no", { status: fault });
  const data = server.files.get(path);
  if (!data) return new Response("missing", { status: 404 });
  let status = 200, body = data, headers = {};
  const m = range && /bytes=(\d+)-(\d+)/.exec(range);
  if (m && !server.ignoreRange) {
    const [a, b] = [Number(m[1]), Number(m[2])];
    body = data.subarray(a, b + 1);
    status = 206;
    headers["Content-Range"] = `bytes ${a}-${b}/${data.length}`;
  }
  // ("short": the body cut off before its end, as by a proxy that dropped the connection.)
  if (fault === "short") body = body.subarray(0, body.length - 100);
  const slow = server.slow.get(path);
  if (slow) {
    const [pieces, ms] = slow;
    const step = Math.ceil(body.length / pieces);
    let at = 0;
    const stream = new ReadableStream({
      async pull(c) {
        await sleep(ms);
        // (A fetch's abort fails its body too.)
        if (init.signal?.aborted) return c.error(init.signal.reason ?? new DOMException("aborted", "AbortError"));
        if (at >= body.length) return c.close();
        c.enqueue(body.slice(at, at + step));
        at += step;
      },
    });
    return new Response(stream, { status, headers });
  }
  return new Response(body.slice(), { status, headers });
};

// ---- opfs.ts as JavaScript, diag.ts stubbed
const dir = mkdtempSync(join(tmpdir(), "opfs-test-"));
const src = readFileSync(new URL("./opfs.ts", import.meta.url), "utf8");
writeFileSync(join(dir, "diag.js"), "export function diag() {}\n");
writeFileSync(join(dir, "opfs.mjs"), (await transformWithOxc(src, "opfs.ts", { lang: "ts" })).code);
const { ProgramFiles } = await import(join(dir, "opfs.mjs"));

// ---- the game: files of the given sizes, with made-up content hashes
function game(sizes) {
  server.files.clear();
  server.index = [];
  let k = 1;
  for (const [path, size] of Object.entries(sizes)) {
    const data = new Uint8Array(size);
    for (let i = 0; i < size; i++) data[i] = (i * 7 + k) & 0xff;
    server.files.set(path, data);
    server.index.push([path, size, (0x1000 + k++).toString(16).padStart(16, "0")]);
  }
}
function reset() {
  fs.root = new DirH("");
  fs.getFileDelay = 0;
  fs.writeDelay = 0;
  fs.writes = 0;
  Object.assign(fs, { noOpfs: false, syncOnly: false, syncPromises: false, shortWrite: false, quota: Infinity, failWrite: false, aborts: 0, syncOpens: 0, syncOpen: 0 });
  Object.assign(server, { ignoreRange: false, offline: false, log: [], urls: [], headerDelay: 0 });
  server.faults.clear();
  server.slow.clear();
}
const logs = [];
const open = () => ProgramFiles.open("game", "http://x/index.json", "http://x/files", false, (t) => logs.push(t));
async function read(files, path, offset, len) {
  const into = new Uint8Array(len);
  if (!(await files.read(path, into, offset))) return false;
  const want = server.files.get(path).subarray(offset, offset + len);
  return into.every((v, i) => v === want[i]);
}
/** Until the loader's downloads under way are stored. */
async function settle(files) {
  for (let i = 0; i < 400 && (files.inflight.size || files.storing.size); i++) await sleep(5);
}

let failed = 0;
async function test(name, fn) {
  try {
    await Promise.race([fn(), sleep(15000).then(() => { throw new Error("timed out"); })]);
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
  }
}
function assert(c, what) { if (!c) throw new Error(what); }

await test("a file read in chunks reads offline, also when it's to be fetched whole now", async () => {
  reset();
  game({ "big.u": 3 << 20 });
  let files = await open();
  assert(await read(files, "big.u", 100, 1000), "first read");
  assert(await read(files, "big.u", CHUNK + 5, CHUNK), "second read");
  await settle(files);
  // The next visit, offline: the working set now says to fetch it whole; Range was given up.
  server.offline = true;
  files = await open();
  files.useWorkset({ v: 2, chunk: CHUNK, sets: [], whole: ["big.u"] });
  assert(await read(files, "big.u", 100, 1000), "offline read (whole first)");
  files.noRange = true;
  assert(await read(files, "big.u", CHUNK + 5, CHUNK), "offline read (no Range)");
});

await test("isHere: a file is here only once all of it is (a code module fetched in the background)", async () => {
  reset();
  game({ "cold.wasm": 3 << 20, "small.bin": 1000 });
  const files = await open();
  assert(!files.isHere("cold.wasm") && !files.isHere("small.bin"), "nothing here at first");
  assert(!files.isHere("nosuch"), "no such file");
  assert(await read(files, "cold.wasm", 100, 1000), "a chunk");
  await settle(files);
  assert(!files.isHere("cold.wasm"), "one chunk isn't the file");
  assert(await read(files, "cold.wasm", 0, 3 << 20), "all of it");
  await settle(files);
  assert(files.isHere("cold.wasm"), "every chunk");
  // Offline, the next visit: still here, without asking the server.
  server.offline = true;
  const again = await open();
  assert(again.isHere("cold.wasm") && !again.isHere("small.bin"), "next visit");
});

await test("transient failures and server errors on Range requests don't give Range up", async () => {
  reset();
  game({ "big.u": 40 << 20 });
  server.faults.set("big.u", ["drop", 503, "drop", 502]);
  const files = await open();
  assert(await read(files, "big.u", 100, 1000), "read");
  assert(!files.noRange && !files.stats.noRange, "Range still on");
  assert(await read(files, "big.u", 20 << 20, 1000), "later read");
  assert(server.log.every(([, r]) => r), "no whole download of the 40 MB file");
});

// Issue 961: a set's whole-file job dropped again and again restarted whole from byte 0.
await test("a working set's whole file dropped for chunks-only becomes the set's chunks", async () => {
  reset();
  game({ "big.u": 3 << 20 });
  const files = await open();
  files.pump = () => {};
  const i = files.addSet("level", [["big.u", -1]], CHUNK, false);
  const set = files.sets[i];
  const job = set.jobs.shift();
  assert(job.n === -1, "the set lists it whole");
  files.chunksOnly.add("big.u"); // (dropped WHOLE_RETRIES times)
  // The program's read drops it.
  files.fetchPiece = (path, entry, n) => {
    files.inflight.set(files.pieceName(entry, n), { aborted: true });
    return Promise.resolve(undefined);
  };
  files.run(job, "fill");
  await sleep(10);
  const chunks = (3 << 20) / CHUNK;
  assert(set.jobs.length === chunks && set.jobs.every((j) => j.n >= 0 && j.set === i), `the set's jobs: ${JSON.stringify(set.jobs.map((j) => j.n))}`);
  assert(set.left === chunks, `left ${set.left}`);
  assert(set.jobs.every((j) => files.setOf.get(files.pieceName(j.entry, j.n)) === i), "each chunk the set's");
});

// Issue 960: one short 206 body turned Range off for every file.
await test("a Range answer cut short is fetched again; Range stays on", async () => {
  reset();
  game({ "big.u": 40 << 20, "other.u": 40 << 20 });
  server.faults.set("big.u", ["short"]);
  const files = await open();
  assert(await read(files, "big.u", 100, 1000), "read");
  assert(!files.noRange && !files.stats.noRange, "Range still on");
  assert(await read(files, "other.u", 20 << 20, 1000), "another file");
  assert(server.log.every(([, r]) => r), "nothing fetched whole");
});

await test("a file too big to fetch whole whose Range answers keep coming short: Range given up, the read works", async () => {
  reset();
  game({ "big.u": 40 << 20 });
  server.faults.set("big.u", ["short", "short", "short", "short"]);
  const files = await open();
  assert(await read(files, "big.u", 100, 1000), "read");
  assert(files.noRange, "Range given up");
});

await test("a small file whose Range answers keep coming short is fetched whole; others keep Range", async () => {
  reset();
  game({ "small.u": 3 << 20, "big.u": 40 << 20 });
  server.faults.set("small.u", ["short", "short"]);
  const files = await open();
  assert(await read(files, "small.u", 100, 1000), "read");
  assert(!files.noRange, "Range still on");
  assert(server.log.some(([p, r]) => p === "small.u" && !r), "small.u fetched whole");
  assert(await read(files, "big.u", 20 << 20, 1000), "big.u");
  assert(server.log.filter(([p]) => p === "big.u").every(([, r]) => r), "big.u by Range");
});

// Issue 2202: vite's dev server (sirv) maps a URL path to a file with decodeURI, which leaves
// %40 (and %3A, %24, %26, %2C, %3B, %3D) encoded: Crysis's "WetLayer@WetPS.fxcb", sent as
// WetLayer%40WetPS.fxcb, came back as the page's HTML, so the game recompiled its shader cache.
await test("file names with @, ',', ';', '=', '$', '&' and spaces reach a decodeURI server as themselves", async () => {
  reset();
  const names = ["Shaders/Cache/D3D9/CGPShaders/WetLayer@WetPS.fxcb", "My Games/a,b;c=d$e&f.txt", "x+y#z%.bin"];
  game(Object.fromEntries(names.map((n) => [n, 300])));
  const files = await open();
  for (const n of names) assert(await read(files, n, 0, 300), `read ${n}`);
  const asked = server.urls.map((url) => new URL(url, "http://x/").pathname.replace(/^\/files\//, ""));
  for (const n of names.slice(0, 2)) assert(asked.map((p) => decodeURI(p)).includes(n), `${n}: sent as ${asked.join(" | ")}`);
  // '+', '#' and '%' stay encoded (a '+' may be read as a space; '#' would end the path).
  assert(asked.includes("x%2By%23z%25.bin"), `x+y#z%.bin sent as ${asked.join(" | ")}`);
});

await test("a server ignoring Range: the whole file is fetched and stored once, chunks copied", async () => {
  reset();
  game({ "big.u": 3 << 20 });
  server.ignoreRange = true;
  fs.writeDelay = 200; // (Still being stored when the next read comes.)
  const files = await open();
  assert(await read(files, "big.u", 100, 1000), "first read");
  assert(await read(files, "big.u", 5 * CHUNK + 3, 1000), "second read");
  const piece = await files.fetchPiece("big.u", files.index.get("big.u"), 7, "fg");
  assert(piece.buffer.byteLength === CHUNK, `a chunk holds ${piece.buffer.byteLength} bytes`);
  await settle(files);
  assert(server.log.length === 1, `${server.log.length} requests`);
  const cache = await (await fs.root.getDirectoryHandle("game")).getDirectoryHandle("cache");
  assert([...cache.items.keys()].join() === files.index.get("big.u").hash, `cache: ${[...cache.items.keys()]}`);
});

await test("pieces stored while the fill counts what's here are counted", async () => {
  reset();
  game({ "a.u": 3 << 20, "b.u": 1000, "c.u": 2000 });
  const files = await open();
  // An earlier visit's file, so the count has something to scan (slowly).
  assert(await read(files, "c.u", 0, 10), "c");
  await settle(files);
  fs.getFileDelay = 50;
  const counted = files.countPresent();
  await sleep(10);
  assert(await read(files, "a.u", 0, 10), "a");
  assert(await read(files, "b.u", 0, 10), "b");
  await settle(files);
  await counted;
  const want = CHUNK + 1000 + 2000;
  assert(files.stats.fill.have === want, `have ${files.stats.fill.have}, not ${want}`);
});

await test("Download for offline tries again what the fill failed", async () => {
  reset();
  const sizes = { "a.u": 100 };
  for (let k = 0; k < 6; k++) sizes[`z${k}.u`] = 200 + k;
  game(sizes);
  server.faults.set("a.u", [404]);
  for (let k = 0; k < 6; k++) server.slow.set(`z${k}.u`, [4, 60]);
  const files = await open();
  files.startFill(true);
  for (let i = 0; i < 300 && !(files.fill.failed.has("a.u") && files.fill.rest?.length); i++) await sleep(10);
  assert(files.fill.failed.has("a.u") && files.fill.rest?.length, "a.u failed with the fill under way");
  const r = await files.downloadAll(() => {});
  assert(r.failed.length === 0, `failed: ${r.failed}`);
  assert(r.have === r.total, `${r.have} of ${r.total}`);
});

await test("a set's piece dropped for the program's read is still the set's", async () => {
  reset();
  game({ "big.u": 3 << 20, "other.u": 3 << 20 });
  server.slow.set("big.u", [16, 80]);
  const files = await open();
  files.useWorkset({ v: 2, chunk: CHUNK, sets: [{ name: "start", pieces: [] }, { name: "level", pieces: [["big.u", 0]] }] });
  const name = `${files.index.get("big.u").hash}.c0`;
  files.startFill(true);
  for (let i = 0; i < 300 && files.inflight.get(name)?.cls !== "fill"; i++) await sleep(10);
  assert(files.inflight.get(name)?.cls === "fill", "the fill fetches the level's piece");
  await sleep(100);
  assert(await read(files, "other.u", 0, 10), "the program's read");
  assert(files.stats.aborted >= 1, "the fill's download dropped");
  await sleep(50);
  assert(files.setOf.get(name) === 1, "still the level's");
});

await test("a slow but steady body of a file with no hash isn't cut off as a stall", async () => {
  reset();
  game({ "log.txt": 4000 });
  server.index[0].length = 2; // (no hash: read from the server each time)
  server.slow.set("log.txt", [10, 100]); // 1 s in all, the fetch timeout 300 ms
  const files = await open();
  assert(await read(files, "log.txt", 0, 4000), "read");
  assert(server.log.length === 1, `${server.log.length} requests`);
});

await test("an old working set's chunks beyond a file's end (it got shorter) add nothing", async () => {
  reset();
  game({ "big.u": 3 << 20 });
  const files = await open();
  const sizes = [];
  await files.prefetch([["big.u", 2], ["big.u", 7], ["big.u", 40]], (have, total) => sizes.push(have, total));
  assert(sizes.every((v) => v >= 0), `progress: ${sizes}`);
  assert(sizes.at(-1) === 1 << 20, `total ${sizes.at(-1)}`);
});

await test("where nothing can be stored, a working set fetched ahead fits the memory kept", async () => {
  reset();
  const sizes = {};
  for (let k = 0; k < 5; k++) sizes[`p${k}.u`] = 40 << 20;
  game(sizes);
  const files = await open();
  files.canStore = false;
  await files.prefetch(Object.keys(sizes).map((p) => [p, -1]), () => {});
  const fetched = files.stats.fetched;
  assert(fetched <= 128 << 20, `${fetched >> 20} MB fetched ahead`);
  assert(await read(files, "p0.u", 5 << 20, 1000), "its first piece still here");
  assert(files.stats.fetched === fetched, "read from memory");
  assert(await read(files, "p4.u", 0, 1000), "the rest as read");
});

await test("a server ignoring Range: chunk requests sent together read the whole file once", async () => {
  reset();
  game({ "big.u": 8 << 20 });
  server.ignoreRange = true;
  server.slow.set("big.u", [8, 30]);
  const files = await open();
  const reads = [0, 9, 17, 25].map((n) => read(files, "big.u", n * CHUNK + 1, 100));
  assert((await Promise.all(reads)).every(Boolean), "reads");
  assert(files.stats.fetched === 8 << 20, `${files.stats.fetched >> 20} MB read`);
});

await test("a server ignoring Range: a read waiting on a dropped whole answer fetches it again", async () => {
  reset();
  game({ "big.u": 8 << 20 });
  server.ignoreRange = true;
  server.slow.set("big.u", [16, 30]);
  const files = await open();
  server.headerDelay = 40;
  const entry = files.index.get("big.u");
  // Both sent before the server's first answer: the fill's carries the whole file, and the
  // read's wait on the network drops the fill's download (netWait).
  const fill = files.fetchPiece("big.u", entry, 20, "fill");
  const r = read(files, "big.u", 3 * CHUNK, 100);
  assert(await r, "the read");
  assert(files.stats.aborted === 1, "the fill's download dropped");
  await fill.catch(() => {});
});

await test("a server ignoring Range: a chunk read while its whole answer comes waits for it", async () => {
  reset();
  game({ "big.u": 8 << 20 });
  server.ignoreRange = true;
  server.slow.set("big.u", [8, 30]);
  const files = await open();
  const first = read(files, "big.u", 1, 100);
  await sleep(10); // (its answer's headers: Range given up)
  assert(files.noRange, "Range given up");
  assert(await read(files, "big.u", 20 * CHUNK + 1, 100), "a later chunk");
  assert(await first, "the first read");
  assert(files.stats.fetched === 8 << 20, `${files.stats.fetched >> 20} MB read`);
});

// Issue 957: Safari's sync-handle path truncated the old save before writing the new one.
for (const promises of [false, true]) await test(`a save that fails for space (Safari's sync handle${promises ? ", methods returning promises" : ""}) leaves the previous save as it was`, async () => {
  reset();
  game({ "game.dat": 1000 });
  fs.syncOnly = true;
  fs.syncPromises = promises;
  const files = await open();
  const save = (n, v) => new Uint8Array(n).fill(v);
  const saved = async () => (await (await (await fs.root.getDirectoryHandle("game")).getDirectoryHandle("files")).getFileHandle("save.sav")).data;
  assert(await files.write("save.sav", save(3000, 1)), "first save");
  fs.quota = 4000;
  assert(!(await files.write("save.sav", save(5000, 2))), "a save that doesn't fit fails");
  let d = await saved();
  assert(d.length === 3000 && d.every((v) => v === 1), `the previous save is kept (${d.length} bytes, [0]=${d[0]})`);
  assert(await files.write("save.sav", save(1000, 3)), "a shorter save");
  d = await saved();
  assert(d.length === 1000 && d.every((v) => v === 3), `a shorter save replaces it whole (${d.length} bytes)`);
  fs.shortWrite = true;
  assert(!(await files.write("save.sav", save(1500, 5))), "a write that comes short fails");
  fs.shortWrite = false;
  d = await saved();
  assert(d.length === 1000 && d.every((v) => v === 3), `after a short write, the old length (${d.length} bytes)`);
  assert(await files.write("save.sav", save(3500, 4)), "a longer save that fits");
  d = await saved();
  assert(d.length === 3500 && d.every((v) => v === 4), `a longer save (${d.length} bytes)`);
});

await test("a save whose writable fails is aborted (the file stays as it was)", async () => {
  reset();
  game({ "game.dat": 1000 });
  const files = await open();
  assert(await files.write("save.sav", new Uint8Array(100).fill(1)), "first save");
  fs.failWrite = true;
  assert(!(await files.write("save.sav", new Uint8Array(200).fill(2))), "a failing save");
  assert(fs.aborts === 1, `writable aborted ${fs.aborts} times`);
});

await test("an index row with a URL of its own (a shared file) is fetched from there", async () => {
  reset();
  game({ "game.dat": 1000 });
  const font = new Uint8Array(5000).map((_, i) => (i * 13) & 0xff);
  server.files.set("/shared/fonts/abc/tahoma.ttf", font);
  server.index.push(["windows/Fonts/tahoma.ttf", font.length, "00000000000000ff", "../shared/fonts/abc/tahoma.ttf"]);
  const files = await open();
  const into = new Uint8Array(100);
  assert(await files.read("windows/Fonts/tahoma.ttf", into, 10), "read");
  assert(into.every((v, i) => v === font[10 + i]), "its bytes");
  assert(server.log.some(([p]) => p === "/shared/fonts/abc/tahoma.ttf"), "fetched from the shared URL");
  assert(!server.log.some(([p]) => p.includes("windows/Fonts")), "not from the program's files");
  assert(await read(files, "game.dat", 0, 100), "the program's own file");
});

// Issue 1598: WebKit's private browsing has no OPFS (getDirectory: UnknownError); the page died.
await test("no OPFS (private browsing): the files open in memory, reads and saves work, downloads stay bounded", async () => {
  reset();
  game({ "game.dat": 1000, "big.u": 8 << 20 });
  fs.noOpfs = true;
  logs.length = 0;
  const files = await open();
  assert(files.ephemeral?.includes("UnknownError"), `flagged: ${files.ephemeral}`);
  assert(logs.some((l) => l.includes("saves last only until the page closes")), "logged");
  assert(await read(files, "game.dat", 0, 100), "a read");
  assert(await read(files, "big.u", 3 * CHUNK + 5, 100), "a chunked read");
  assert(await files.write("dir/save.sav", new Uint8Array(300).fill(7)), "a save");
  assert(await files.write("dir/save.sav", new Uint8Array(200).fill(8)), "a save over it");
  assert(files.list().some(([p, n]) => p === "dir/save.sav" && n === 200), "listed with its size");
  const into = new Uint8Array(200);
  assert((await files.read("dir/save.sav", into, 0)) && into.every((v) => v === 8), "the save reads back");
  const out = await files.readWritten();
  assert(out.length === 1 && out[0][0] === "dir/save.sav" && out[0][1].length === 200, `exported: ${JSON.stringify(out.map(([p, d]) => [p, d.length]))}`);
  assert(files.memBytes > 0 && files.memBytes <= 256 << 20, `downloads in the bounded memory cache (${files.memBytes} bytes)`);
  files.startFill(true);
  assert(files.fill.rest.length === 0, "no fill into memory");
  let threw = false;
  await files.downloadAll(() => {}).catch(() => (threw = true));
  assert(threw, "Download for offline refused");
  assert(!(await fs.root.getDirectoryHandle("game").then(() => true, () => false)), "nothing in the (failing) OPFS");
});

// Issue 1880: a read that waits for a download held the program thread's turn, so its waveOut
// thread starved. A local read (host fs::local_only) answers WOULD_WAIT at once instead; the
// thread waits in fetch with its turn handed over, then reads what came without the network.
await test("a local read of bytes not here would wait; fetch brings them and it then reads locally", async () => {
  reset();
  game({ "big.u": 3 << 20, "small.bin": 5000 });
  const files = await open();
  for (const [path, at, len] of [["big.u", CHUNK + 5, 1000], ["big.u", 0, 2 << 20], ["small.bin", 10, 100]]) {
    const into = new Uint8Array(len);
    assert((await files.read(path, into, at, true)) === 3, `${path}@${at}: would wait`);
    assert(await files.fetch(path, at, len), `${path}@${at}: fetched`);
    const asked = server.log.length;
    const r = await files.read(path, into, at, true);
    const want = server.files.get(path).subarray(at, at + len);
    assert(r === true && into.every((v, i) => v === want[i]), `${path}@${at}: read locally after the fetch (${r})`);
    assert(server.log.length === asked, `${path}@${at}: without asking the server again`);
  }
  // The whole file (an open of a small one).
  assert(await files.fetch("small.bin", 0), "whole fetched");
  assert(files.stats.netWaits >= 3, `the fetches' waits are counted (${files.stats.netWaits})`);
});

// Issue 1880 review: a fetch waits for the pieces not here and copies nothing; it allocated and
// filled a buffer the size of the whole read (a 40 MB read: 40 MB more at once on an iPad).
await test("a fetch of pieces already here reads none of them", async () => {
  reset();
  game({ "big.u": 3 << 20 });
  let files = await open();
  assert(await read(files, "big.u", 0, 2 << 20), "first read");
  await settle(files);
  files = await open();
  const reads = () => files.stats.fileReads + files.stats.handleReads + files.stats.memReads;
  const before = reads(), asked = server.log.length;
  assert(await files.fetch("big.u", 0, 2 << 20), "fetched");
  assert(reads() === before, `nothing read from the store (${reads() - before} reads)`);
  assert(server.log.length === asked, "nothing asked of the server");
  // A fetch of a range partly here asks only for the rest.
  assert(await files.fetch("big.u", CHUNK, (3 << 20) - CHUNK), "the rest fetched");
  assert(reads() === before, `still nothing read (${reads() - before})`);
  assert(server.log.length - asked === 4, `the 4 chunks not here asked for (${server.log.length - asked})`);
  assert(await read(files, "big.u", CHUNK + 7, 2 << 20), "then read");
});

// Issue 1880 review: reads of one download at the same time (the program's threads now read
// while another waits) opened it once each; the second handle replaced the first unclosed
// (Safari's sync access handles are exclusive: the file was then refused for good).
await test("reads of a stored file at the same time open one handle on it", async () => {
  reset();
  fs.syncOnly = true;
  game({ "a.bin": 5000 });
  let files = await open();
  assert(await read(files, "a.bin", 0, 5000), "first read");
  await settle(files);
  files = await open();
  fs.syncOpens = fs.syncOpen = 0;
  const got = await Promise.all([read(files, "a.bin", 0, 100), read(files, "a.bin", 10, 100), read(files, "a.bin", 20, 100)]);
  assert(got.every((v) => v), "the reads");
  assert(fs.syncOpens === 1 && fs.syncOpen === 1, `one handle opened and open (${fs.syncOpens} opened, ${fs.syncOpen} open)`);
});

if (failed) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
process.exit(0);
