# SPDX-License-Identifier: Apache-2.0
"""Write the web page's index of a program's file tree:
convert/web_index.py <root> <out.json> [--shared <mount> <url> <dir>]...

The page (web/opfs.ts) mounts each file at its path under C:\\ and fetches it from the
server when the program opens it. Each entry is
[path, size, hash], the hash the first 16 hex digits of the file's SHA-256: the page keeps
downloads under it, so a file that changes here is downloaded again. Regenerate the index whenever
the tree changes (a native run rewrites its .ini files, for one): a size that doesn't match the
server's file fails the read.

--shared lists the fonts (*.ttf) of <dir>, a directory the site keeps once for every program, at
<mount>/<name> (e.g. windows/Fonts), each row with a fourth element: <url>/<name>, the file's
URL relative to the program's files (e.g. ../shared/fonts; convert/convert.py's package stage).
A program's own file at the same path wins.
"""
import hashlib
import json
import os
import sys


def digest(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()[:16]


args = sys.argv[1:]
root, out = args[0], args[1]
shared = []
rest = args[2:]
while rest:
    if rest[0] != "--shared" or len(rest) < 4:
        sys.exit("usage: web_index.py <root> <out.json> [--shared <mount> <url> <dir>]...")
    shared.append(tuple(rest[1:4]))
    rest = rest[4:]
files = []
for d, _, names in os.walk(root):
    for n in names:
        p = os.path.join(d, n)
        files.append([os.path.relpath(p, root), os.path.getsize(p), digest(p)])
own = {f[0].lower() for f in files}
for mount, url, sdir in shared:
    for n in sorted(os.listdir(sdir)):
        p = os.path.join(sdir, n)
        path = f"{mount.strip('/')}/{n}"
        if n.lower().endswith(".ttf") and path.lower() not in own:
            files.append([path, os.path.getsize(p), digest(p), f"{url.rstrip('/')}/{n}"])
files.sort()
with open(out, "w") as f:
    json.dump(files, f)
print(f"{len(files)} files, {sum(f[1] for f in files) >> 20} MB")
