"""Split DLLs' translated code out of a program's worker module (build-wasm.sh runs it).

A layout program's DLLs that the game loads one at a time (Blood Money's mission scripts) don't
need to be in the module the page compiles at start. Binaryen's wasm-split (--multi-split) moves
each such DLL's functions into a module of its own, `<name>.<dll>.wasm` beside the program's; the
program's module keeps everything else and all the static data. The code map's function
pointers are slots of the program's table, which stay where they are: a slot of a function moved
out holds a trampoline that calls through a second table, whose slots are empty (null) until the
DLL's module is instantiated on the same memory and tables (its element segment fills them).
No placeholders (wasm-split's imports that would load a module on their first call): 20,000
imported functions cost ~20 MB per instance, in every worker. Instead the program loads a DLL's
module before any thread enters its code: at LoadLibrary (winapi program.rs), and in every other
thread before it first calls into the DLL's address range (runtime set_code_hook), reading it as
the file /theseus-split/<dll>.wasm, which the page lists among the game's files (OPFS, offline),
and web/worker.ts compiles and instantiates it.

Which functions go where is decided by their names (the names section: wasm-opt -g keeps it):
a function whose Rust path starts with a crate the pattern matches goes to the module named by
the pattern's first group, e.g. 'hbm_(m\\d\\d|hideout)\\[[0-9a-f]+\\]::generated::part_\\d+::'
(hbm_m00[<hash>]::generated::part_03::f_10d1000: the translated code, not the crate's init, which
runs at startup).

Writes <name>.split.json beside the module: the build's id (also in a custom section of the
program's module, "theseus.split", which the page checks, and in the namespace the DLL modules
import from: pieces of different builds refuse to run instead of calling the wrong functions),
and each module's file, size and hash (the first 16 hex digits of its SHA-256, as
tools/web_index.py: the page's files are kept by it).

Usage: python3 web/wasm_split.py <module.wasm> <pattern> [wasm-split binary]
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile


def leb(d, p):
    r = s = 0
    while True:
        b = d[p]
        p += 1
        r |= (b & 0x7F) << s
        s += 7
        if b < 0x80:
            return r, p


def name(d, p):
    n, p = leb(d, p)
    return d[p : p + n].decode("utf-8", "replace"), p + n


def sections(d):
    p = 8
    while p < len(d):
        sid = d[p]
        size, q = leb(d, p + 1)
        yield sid, q, q + size
        p = q + size


def function_names(d):
    """The names section's function names, by function index."""
    for sid, a, b in sections(d):
        if sid != 0:
            continue
        n, p = name(d, a)
        if n != "name":
            continue
        while p < b:
            sub = d[p]
            size, p = leb(d, p + 1)
            if sub == 1:
                count, q = leb(d, p)
                for _ in range(count):
                    idx, q = leb(d, q)
                    n, q = name(d, q)
                    yield idx, n
            p += size


def short_hash(data):
    return hashlib.sha256(data).hexdigest()[:16]


def main():
    path, pattern = sys.argv[1], re.compile(sys.argv[2])
    tool = sys.argv[3] if len(sys.argv) > 3 else "wasm-split"
    out_dir = os.path.dirname(os.path.abspath(path))
    stem = os.path.basename(path).removesuffix("_bg.wasm")
    data = open(path, "rb").read()
    groups = {}
    for _, n in function_names(data):
        m = pattern.match(n)
        if m:
            groups.setdefault(m.group(1).lower(), []).append(n)
    if not groups:
        print(f"{path}: no function matches {pattern.pattern}; not split", file=sys.stderr)
        return
    build = short_hash(data + pattern.pattern.encode())[:8]
    imports_ns = f"primary.{build}"
    with tempfile.TemporaryDirectory() as tmp:
        manifest = os.path.join(tmp, "manifest")
        with open(manifest, "w") as f:
            for mod, names in sorted(groups.items()):
                f.write(mod + "\n" + "\n".join(names) + "\n\n")
        primary = os.path.join(tmp, "primary.wasm")
        subprocess.run(
            [tool, "--multi-split", "-g", "--manifest", manifest, "--out-prefix", os.path.join(tmp, "s_"),
             "-o", primary, "--no-placeholders", "--import-namespace", imports_ns, "--enable-threads", "--enable-bulk-memory",
             "--enable-mutable-globals", "--enable-nontrapping-float-to-int", "--enable-sign-ext",
             "--enable-simd", "--enable-reference-types", "--enable-multivalue", path],
            check=True,
        )
        # The build's id, for the page to check (a custom section: id 0, size, name, payload).
        pdata = open(primary, "rb").read()
        section = b"\x0dtheseus.split" + build.encode()
        pdata += b"\x00" + bytes([len(section)]) + section
        modules = []
        for mod in sorted(groups):
            sdata = open(os.path.join(tmp, f"s_{mod}.wasm"), "rb").read()
            file = f"{stem}.{mod}.wasm"
            with open(os.path.join(out_dir, file), "wb") as f:
                f.write(sdata)
            modules.append({"name": mod, "file": file, "size": len(sdata), "hash": short_hash(sdata),
                            "functions": len(groups[mod])})
        with open(path, "wb") as f:
            f.write(pdata)
    info = {"build": build, "imports": imports_ns, "modules": modules}
    with open(os.path.join(out_dir, f"{stem}.split.json"), "w") as f:
        json.dump(info, f, indent=1)
    moved = sum(m["size"] for m in modules)
    print(f"{path}: {len(data) / 2**20:.1f} MB split into {len(pdata) / 2**20:.1f} MB and "
          f"{len(modules)} modules ({moved / 2**20:.1f} MB: "
          + ", ".join(f"{m['name']} {m['size'] / 2**20:.1f}" for m in modules) + ")")


main()
