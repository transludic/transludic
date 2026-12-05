"""Split DLLs' translated code out of a program's worker module (build-wasm.sh runs it).

A layout program's DLLs that the game loads one at a time (Blood Money's mission scripts) don't
need to be in the module the page compiles at start. Binaryen's wasm-split (--multi-split) moves
each such DLL's functions into a module of its own, `<name>.<dll>.wasm` beside the program's; the
program's module keeps everything else, all the static data (the code map included: its function
pointers are slots of the program's table, which stay where they are) and a placeholder for each
function moved out. The page (web/worker.ts) gives the placeholders as imports: the first call
of one, in a worker, instantiates that DLL's module there on the same memory and tables (its
element segment replaces the placeholders), then calls on. The program instantiates a DLL's
module itself at LoadLibrary (winapi program.rs, host load_code_module), reading it as the file
/theseus-split/<dll>.wasm, which the page lists among the game's files (OPFS, offline).

Which functions go where is decided by their names (the names section: wasm-opt -g keeps it):
a function whose Rust path starts with a crate the pattern matches goes to the module named by
the pattern's first group, e.g. 'hbm_(m\\d\\d|hideout)\\[[0-9a-f]+\\]::generated::part_\\d+::'
(hbm_m00[<hash>]::generated::part_03::f_10d1000: the translated code, not the crate's init, which
runs at startup).

Writes <name>.split.json beside the module: the build's id (in the import namespaces, so a
program module and DLL modules of different builds refuse to link instead of calling the wrong
functions), the namespaces, the placeholders' table (its export name) and each module's file,
size and hash (the first 16 hex digits of its SHA-256, as tools/web_index.py: the page's files
are kept by it).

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


def limits(d, p):
    flags, p = leb(d, p)
    _, p = leb(d, p)
    if flags & 1:
        _, p = leb(d, p)
    return p


def imports_exports(d):
    """[(module, field, kind, type index or None)], [(name, kind, index)], [func types]."""
    imports, exports, types = [], [], []
    for sid, a, _ in sections(d):
        if sid == 1:
            count, p = leb(d, a)
            for _ in range(count):
                assert d[p] == 0x60, "only plain function types are handled"
                n, p = leb(d, p + 1)
                params = bytes(d[p : p + n])
                p += n
                n, p = leb(d, p)
                results = bytes(d[p : p + n])
                p += n
                types.append((params, results))
        elif sid == 2:
            count, p = leb(d, a)
            for _ in range(count):
                m, p = name(d, p)
                f, p = name(d, p)
                kind = d[p]
                p += 1
                t = None
                if kind == 0:
                    t, p = leb(d, p)
                elif kind == 1:
                    p = limits(d, p + 1)
                elif kind == 2:
                    p = limits(d, p)
                elif kind == 3:
                    p += 2
                imports.append((m, f, kind, t))
        elif sid == 7:
            count, p = leb(d, a)
            for _ in range(count):
                f, p = name(d, p)
                kind = d[p]
                idx, p = leb(d, p + 1)
                exports.append((f, kind, idx))
    return imports, exports, types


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
    # (wasm-split names a module's placeholder namespace <prefix>.<module>.)
    imports_ns, placeholder_prefix = f"primary.{build}", f"split.{build}"
    placeholder_ns = placeholder_prefix + "."
    with tempfile.TemporaryDirectory() as tmp:
        manifest = os.path.join(tmp, "manifest")
        with open(manifest, "w") as f:
            for mod, names in sorted(groups.items()):
                f.write(mod + "\n" + "\n".join(names) + "\n\n")
        primary = os.path.join(tmp, "primary.wasm")
        subprocess.run(
            [tool, "--multi-split", "-g", "--manifest", manifest, "--out-prefix", os.path.join(tmp, "s_"),
             "-o", primary, "--placeholdermap", "--import-namespace", imports_ns,
             "--placeholder-namespace-prefix", placeholder_prefix, "--enable-threads", "--enable-bulk-memory",
             "--enable-mutable-globals", "--enable-nontrapping-float-to-int", "--enable-sign-ext",
             "--enable-simd", "--enable-reference-types", "--enable-multivalue", path],
            check=True,
        )
        # The placeholders' table: the map's first line, "table <index>".
        table_index = int(open(primary + ".placeholders").readline().split()[1])
        pdata = open(primary, "rb").read()
        imports, exports, types = imports_exports(pdata)
        table = next(n for n, kind, idx in exports if kind == 1 and idx == table_index)
        # A placeholder is called from JavaScript (worker.ts): no v128 in its signature.
        for m, f, kind, t in imports:
            if m.startswith(placeholder_ns) and 0x7B in types[t][0] + types[t][1]:
                sys.exit(f"{path}: placeholder {m}.{f} has a v128 parameter or result; can't split")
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
    info = {"build": build, "imports": imports_ns, "placeholders": placeholder_ns, "table": table, "modules": modules}
    with open(os.path.join(out_dir, f"{stem}.split.json"), "w") as f:
        json.dump(info, f, indent=1)
    moved = sum(m["size"] for m in modules)
    print(f"{path}: {len(data) / 2**20:.1f} MB split into {len(pdata) / 2**20:.1f} MB and "
          f"{len(modules)} modules ({moved / 2**20:.1f} MB: "
          + ", ".join(f"{m['name']} {m['size'] / 2**20:.1f}" for m in modules) + ")")


main()
