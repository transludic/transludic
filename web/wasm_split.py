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
runs at startup). In tc's IR mode that function is only a wrapper, and the code is in LLVM's
functions, whose names have no crate: t_10d1000, tcc_10d1000, x87_slow_10d1000_b0_x871. Those go
where the wrapper at their address goes (ir_functions). A pattern that matches nothing fails the
build: the page would then compile every DLL's code at start, which is what it's there to prevent.

Writes <name>.split.json beside the module: the build's id (also in a custom section of the
program's module, "theseus.split", which the page checks, and in the namespace the DLL modules
import from: pieces of different builds refuse to run instead of calling the wrong functions),
and each module's file, size and hash (the first 16 hex digits of its SHA-256, as
tools/web_index.py: the page's files are kept by it).

A DLL's image can be split out too (build-wasm.sh split_images: its crate's init then leaves the
sections out, and winapi's loader places them at LoadLibrary): each `<name>=<path>` argument
after the binary is such an image (tc's data/split.img), copied to `<name>.<name>.img` beside the
module and listed under "images" (name, file, size, hash), which the page mounts as the file
/theseus-split/<name>.img.

Prune to profile (tc TC_KEEP_FUNCS): the module named "cold" holds the cold code, and the argument
`cold=<list>` is the cold functions' entries, copied to `<name>.cold.funcs` and listed as "cold"
(the page mounts it as /theseus-split/cold.funcs and sets THESEUS_COLD).

Usage: python3 web/wasm_split.py <module.wasm> <pattern> [wasm-split binary] [<name>=<image>...]
"""

import bisect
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


# A translated function's Rust name, in whichever crate and part; and the LLVM functions tc's IR mode
# names by the guest address of the function (or of the part of one) they hold.
RUST_NAME = re.compile(r"::generated::(?:(?:part|cold)_\d+::)?f_([0-9a-f]+)$")
IR_NAME = re.compile(r"^(?:t[a-z]{0,3}|x87_slow|tcir_[a-z]+|frame|r)_([0-9a-f]{4,8})(?:_|$)")


def ir_functions(names, group_of):
    """(name, group) of each IR function that belongs to a function that moves: the one of the last
    translated function at or before its address, since a part of a large function has an address
    inside it. The programs' modules are at addresses of their own, so an address is in one crate."""
    starts = sorted((int(m[1], 16), n) for n in names if (m := RUST_NAME.search(n)))
    addresses = [a for a, _ in starts]
    for n in names:
        if m := IR_NAME.match(n):
            i = bisect.bisect_right(addresses, int(m[1], 16)) - 1
            if i >= 0 and starts[i][1] in group_of:
                yield n, group_of[starts[i][1]]


def short_hash(data):
    return hashlib.sha256(data).hexdigest()[:16]


def check_no_direct_calls(primary, tool):
    """Fail if a function left in the program's module calls a moved one directly. Such a call
    goes through its trampoline (`trampoline_<name>`), whose table slot is null until the module
    is loaded: a trap if the call runs before (the code that stays must name moved code only
    through the code map, which dispatch guards). It happens when wasm-opt merged a function that
    stays with an identical one that moved and kept the moved one's name. The call graph is
    Binaryen's (wasm-opt --print-call-graph, beside wasm-split; skipped if it isn't there)."""
    opt = os.path.join(os.path.dirname(tool), "wasm-opt")
    if not os.path.isfile(opt):
        print(f"{primary}: no {opt}: direct calls into moved code not checked", file=sys.stderr)
        return
    graph = subprocess.run([opt, "--all-features", primary, "--print-call-graph", "-o", os.devnull],
                           check=True, capture_output=True, text=True).stdout
    bad = [line.strip() for line in graph.splitlines()
           if '-> "trampoline_' in line and not line.lstrip().startswith('"trampoline_')]
    if bad:
        sys.exit(f"{primary}: {len(bad)} direct calls into moved code, e.g.\n  " + "\n  ".join(bad[:10]))


def main():
    path, pattern = sys.argv[1], re.compile(sys.argv[2])
    tool = sys.argv[3] if len(sys.argv) > 3 else "wasm-split"
    image_args = [a.split("=", 1) for a in sys.argv[4:]]
    out_dir = os.path.dirname(os.path.abspath(path))
    stem = os.path.basename(path).removesuffix("_bg.wasm")
    data = open(path, "rb").read()
    names = [n for _, n in function_names(data)]
    group_of = {}
    for n in names:
        m = pattern.match(n)
        if m:
            # The first group that matched names the module (a pattern may join alternatives).
            group_of[n] = next(g for g in m.groups() if g is not None).lower()
    if not group_of:
        sys.exit(f"{path}: no function matches {pattern.pattern}: nothing to split out (WASM_SPLIT=0 builds one module)")
    from_ir = dict(ir_functions(names, group_of))
    groups = {}
    for n, mod in [*group_of.items(), *from_ir.items()]:
        groups.setdefault(mod, []).append(n)
    print(f"{path}: {len(group_of)} translated functions split out" + (f", with {len(from_ir)} of LLVM's" if from_ir else ""))
    # An image needs no code module of its own (the loader places it when the program loads the
    # DLL, code module or not: a profile-pruned build may leave a DLL no split code at all).
    # Otherwise its functions' names no longer match.
    missing = [n for n, _ in image_args if n.lower() not in groups and n != "cold"]
    if missing and "cold" not in groups:
        sys.exit(f"{path}: images split out, and no function of theirs matches {pattern.pattern}: {', '.join(missing)}")
    if missing:
        print(f"{path}: images split out without a code module of their own: {', '.join(missing)}",
              file=sys.stderr)
    if any(n == "cold" for n, _ in image_args) and "cold" not in groups:
        sys.exit(f"{path}: a cold list but no cold code (pattern {pattern.pattern})")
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
        check_no_direct_calls(primary, tool)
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
    images = []
    cold = None
    for img_name, img_path in image_args:
        if img_name == "cold":
            # Prune to profile: the cold functions' entries (runtime cold.rs, THESEUS_COLD), which
            # the page mounts as /theseus-split/cold.funcs.
            cdata = open(img_path, "rb").read()
            file = f"{stem}.cold.funcs"
            with open(os.path.join(out_dir, file), "wb") as f:
                f.write(cdata)
            cold = {"name": "cold", "file": file, "size": len(cdata), "hash": short_hash(cdata)}
            continue
        idata = open(img_path, "rb").read()
        file = f"{stem}.{img_name.lower()}.img"
        with open(os.path.join(out_dir, file), "wb") as f:
            f.write(idata)
        images.append({"name": img_name.lower(), "file": file, "size": len(idata), "hash": short_hash(idata)})
    info = {"build": build, "imports": imports_ns, "modules": modules, "images": images}
    if cold:
        info["cold"] = cold
    with open(os.path.join(out_dir, f"{stem}.split.json"), "w") as f:
        json.dump(info, f, indent=1)
    moved = sum(m["size"] for m in modules)
    print(f"{path}: {len(data) / 2**20:.1f} MB split into {len(pdata) / 2**20:.1f} MB and "
          f"{len(modules)} modules ({moved / 2**20:.1f} MB: "
          + ", ".join(f"{m['name']} {m['size'] / 2**20:.1f}" for m in modules) + ")"
          + (f"; {len(images)} images ({sum(i['size'] for i in images) / 2**20:.2f} MB)" if images else ""))


main()
