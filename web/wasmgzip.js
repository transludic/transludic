// A dev-server plugin (vite.config.js; tools/vite.ipad.config.js in deusex-web can use it too): the
// programs' .wasm modules sent gzipped to a browser that accepts it. Vite's dev server sends files as
// they are, and Blood Money's module is 117 MB (24 MB gzipped): a first visit from an iPad over Wi-Fi
// downloads a fifth. The browser still compiles while it downloads (instantiateStreaming: the type stays
// application/wasm). Each module is compressed once per change (mtime and size), in the background of
// the first request, which gets it as it is meanwhile. A weak ETag lets a revalidation answer 304.
import { createReadStream, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { gzip } from "node:zlib";
import { promisify } from "node:util";

export function wasmGzip(root) {
  const cache = new Map(); // path -> { key, data?: Buffer, pending?: Promise }
  return {
    name: "wasm-gzip",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = new URL(req.url ?? "/", "http://x");
        if (!url.pathname.endsWith(".wasm") || !/\bgzip\b/.test(String(req.headers["accept-encoding"] ?? "")) || req.headers.range) return next();
        // A module import of the file (worker.ts's import.meta.glob "?import&url": a JavaScript
        // module exporting its URL) is vite's to answer, not the file itself.
        if (url.searchParams.has("import") || url.searchParams.has("url")) return next();
        const path = join(root, "public", decodeURIComponent(url.pathname));
        const alt = join(root, decodeURIComponent(url.pathname));
        let file, st;
        for (const p of [alt, path]) {
          try { st = statSync(p); file = p; break; } catch {}
        }
        if (!file || !st.isFile()) return next();
        const key = `${st.mtimeMs}:${st.size}`;
        let entry = cache.get(file);
        if (!entry || entry.key !== key) {
          entry = { key };
          cache.set(file, entry);
          entry.pending = readFile(file).then((b) => promisify(gzip)(b, { level: 6 })).then((d) => { entry.data = d; }, () => cache.delete(file));
        }
        res.setHeader("Content-Type", "application/wasm");
        res.setHeader("Cache-Control", "no-cache");
        res.setHeader("Vary", "Accept-Encoding");
        // Revalidation (the service worker fetches network-first; "no-cache"): unchanged, no body.
        const etag = `W/"${Math.round(st.mtimeMs)}-${st.size}"`;
        res.setHeader("ETag", etag);
        if (req.headers["if-none-match"] === etag) {
          res.statusCode = 304;
          return res.end();
        }
        if (!entry.data) return createReadStream(file).pipe(res);
        res.setHeader("Content-Encoding", "gzip");
        res.setHeader("Content-Length", String(entry.data.length));
        res.end(entry.data);
      });
    },
  };
}
