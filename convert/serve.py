#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Serve a converted game's site on this machine:

    python3 convert/serve.py <site> [--port 8080] [--bind 127.0.0.1]

The page runs the game on several threads that share one wasm memory, which browsers allow only
on a cross-origin isolated page: every response here carries the headers that make it so
(Cross-Origin-Opener-Policy and Cross-Origin-Embedder-Policy). The page reads large game files in
parts, so byte ranges (Range: bytes=a-b) are answered too. Standard library only.

Only for your own use: it binds to 127.0.0.1 unless told otherwise, and the folder holds the game's
files, which are for you alone (docs/CONVERTING.md).
"""
import argparse
import functools
import http.server
import os
import re
import sys

TYPES = {".wasm": "application/wasm", ".js": "text/javascript", ".mjs": "text/javascript", ".json": "application/json",
         ".webmanifest": "application/manifest+json", ".html": "text/html; charset=utf-8", ".css": "text/css"}


class Handler(http.server.SimpleHTTPRequestHandler):
    def end_headers(self):
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Accept-Ranges", "bytes")
        # Game files are fetched as <path>?v=<hash> (a changed file is a new URL); the rest is
        # checked every time, so a rebuilt site is picked up on reload.
        if "?v=" not in self.path:
            self.send_header("Cache-Control", "no-cache")
        super().end_headers()

    def guess_type(self, path):
        return TYPES.get(os.path.splitext(path)[1].lower()) or super().guess_type(path)

    def send_head(self):
        self._remaining = None
        m = re.fullmatch(r"bytes=(\d*)-(\d*)", self.headers.get("Range", "").strip())
        path = self.translate_path(self.path)
        if not m or not os.path.isfile(path):
            return super().send_head()
        size = os.path.getsize(path)
        a, b = m.groups()
        if a == "":  # the last N bytes
            start, end = max(0, size - int(b or 0)), size - 1
        else:
            start, end = int(a), min(int(b) if b else size - 1, size - 1)
        if start >= size or start > end:
            self.send_response(416)
            self.send_header("Content-Range", f"bytes */{size}")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return None
        f = open(path, "rb")
        f.seek(start)
        self.send_response(206)
        self.send_header("Content-Type", self.guess_type(path))
        self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        self._remaining = end - start + 1
        return f

    def copyfile(self, source, outputfile):
        remaining = getattr(self, "_remaining", None)
        if remaining is None:
            return super().copyfile(source, outputfile)
        self._remaining = None
        while remaining > 0:
            chunk = source.read(min(1 << 16, remaining))
            if not chunk:
                break
            outputfile.write(chunk)
            remaining -= len(chunk)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("site")
    ap.add_argument("--port", type=int, default=8080)
    ap.add_argument("--bind", default="127.0.0.1")
    a = ap.parse_args()
    if not os.path.isfile(os.path.join(a.site, "play.html")):
        sys.exit(f"serve: {a.site} has no play.html: give the site folder convert.py printed")
    handler = functools.partial(Handler, directory=os.path.abspath(a.site))
    server = http.server.ThreadingHTTPServer((a.bind, a.port), handler)
    print(f"serving {a.site} at http://{'localhost' if a.bind == '127.0.0.1' else a.bind}:{a.port}/ (Ctrl-C stops it)", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
