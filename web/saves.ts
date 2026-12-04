// Saves that last: the files a program wrote (its saves, settings) as one zip archive to keep
// somewhere else (Safari may delete a site's storage after 7 days without a visit, unless it's on
// the home screen), and back from one. The archive is a plain zip (stored, not compressed: saves
// are small, and the Files app on an iPad opens it); importing also takes deflated ones (an
// archive made again on a computer).

/** CRC-32 (zip's), table-driven. */
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(data: Uint8Array): number {
  let c = 0xffffffff;
  for (let i = 0; i < data.length; i++) c = CRC_TABLE[(c ^ data[i]!) & 0xff]! ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

/** A zip archive of `files` ([path, bytes], paths with /), stored. */
export function zip(files: [string, Uint8Array][], date = new Date()): Blob {
  const enc = new TextEncoder();
  // MS-DOS time and date.
  const time = (date.getHours() << 11) | (date.getMinutes() << 5) | (date.getSeconds() >> 1);
  const day = ((date.getFullYear() - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  const parts: BlobPart[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const [path, data] of files) {
    const name = enc.encode(path);
    const crc = crc32(data);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true); // version needed
    local.setUint16(6, 0x0800, true); // names in UTF-8
    local.setUint16(8, 0, true); // stored
    local.setUint16(10, time, true);
    local.setUint16(12, day, true);
    local.setUint32(14, crc, true);
    local.setUint32(18, data.length, true);
    local.setUint32(22, data.length, true);
    local.setUint16(26, name.length, true);
    parts.push(local.buffer, name, data as Uint8Array<ArrayBuffer>);
    const entry = new DataView(new ArrayBuffer(46 + name.length));
    entry.setUint32(0, 0x02014b50, true);
    entry.setUint16(4, 20, true); // made by
    entry.setUint16(6, 20, true);
    entry.setUint16(8, 0x0800, true);
    entry.setUint16(10, 0, true);
    entry.setUint16(12, time, true);
    entry.setUint16(14, day, true);
    entry.setUint32(16, crc, true);
    entry.setUint32(20, data.length, true);
    entry.setUint32(24, data.length, true);
    entry.setUint16(28, name.length, true);
    entry.setUint32(42, offset, true);
    new Uint8Array(entry.buffer).set(name, 46);
    central.push(new Uint8Array(entry.buffer));
    offset += 30 + name.length + data.length;
  }
  const size = central.reduce((n, c) => n + c.length, 0);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, files.length, true);
  end.setUint16(10, files.length, true);
  end.setUint32(12, size, true);
  end.setUint32(16, offset, true);
  return new Blob([...parts, ...(central as Uint8Array<ArrayBuffer>[]), end.buffer], { type: "application/zip" });
}

/** The files in zip archive `data`, as [path, bytes]: stored or deflated entries; folders and
 * a Mac's extras (__MACOSX/, .DS_Store) left out. */
export async function unzip(data: Uint8Array): Promise<[string, Uint8Array][]> {
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  // The end of central directory record: the last one, before a comment of up to 64 KB.
  let end = -1;
  for (let i = data.length - 22; i >= Math.max(0, data.length - 22 - 65535); i--) {
    if (view.getUint32(i, true) === 0x06054b50) {
      end = i;
      break;
    }
  }
  if (end < 0) throw new Error("not a zip archive");
  const count = view.getUint16(end + 10, true);
  let at = view.getUint32(end + 16, true);
  const dec = new TextDecoder();
  const out: [string, Uint8Array][] = [];
  for (let i = 0; i < count; i++) {
    if (view.getUint32(at, true) !== 0x02014b50) throw new Error("damaged zip archive");
    const method = view.getUint16(at + 10, true);
    const crc = view.getUint32(at + 16, true);
    const packed = view.getUint32(at + 20, true);
    const size = view.getUint32(at + 24, true);
    const nameLen = view.getUint16(at + 28, true);
    const extraLen = view.getUint16(at + 30, true);
    const commentLen = view.getUint16(at + 32, true);
    const local = view.getUint32(at + 42, true);
    const path = dec.decode(data.subarray(at + 46, at + 46 + nameLen));
    at += 46 + nameLen + extraLen + commentLen;
    if (path.endsWith("/") || path.startsWith("__MACOSX/") || /(^|\/)\.DS_Store$/.test(path)) continue;
    const start = local + 30 + view.getUint16(local + 26, true) + view.getUint16(local + 28, true);
    const raw = data.subarray(start, start + packed);
    let bytes: Uint8Array;
    if (method === 0) bytes = raw.slice();
    else if (method === 8) {
      const stream = new Blob([raw.slice()]).stream().pipeThrough(new DecompressionStream("deflate-raw"));
      bytes = new Uint8Array(await new Response(stream).arrayBuffer());
    } else throw new Error(`${path}: compression method ${method} isn't supported`);
    if (bytes.length !== size || crc32(bytes) !== crc) throw new Error(`${path}: damaged (size or CRC doesn't match)`);
    out.push([path, bytes]);
  }
  return out;
}

/** Paths from an archive made safe to write under the program's root: relative, no `..`, and
 * without a folder all of them are in that the export didn't have (the Files app or a computer
 * wraps an unpacked archive in a folder named after it, `<program>-saves-<date>/`). */
export function cleanPaths(files: [string, Uint8Array][], program: string): [string, Uint8Array][] {
  let list = files.map(([p, d]) => [p.replace(/\\/g, "/").replace(/^\/+/, ""), d] as [string, Uint8Array]);
  const first = new Set(list.map(([p]) => p.split("/")[0]));
  if (first.size === 1 && list.every(([p]) => p.includes("/"))) {
    const [top] = first;
    if (top!.startsWith(`${program}-saves`)) list = list.map(([p, d]) => [p.slice(top!.length + 1), d]);
  }
  for (const [p] of list) {
    if (!p || p.split("/").some((part) => part === ".." || part === "." || part === "")) throw new Error(`unsafe path in the archive: ${p}`);
  }
  return list;
}

/** The archive's file name: `<program>-saves-<date>.zip`. */
export function archiveName(program: string, date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${program}-saves-${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}.zip`;
}
