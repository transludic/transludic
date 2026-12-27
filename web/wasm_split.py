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
the pattern's first group, e.g. 'hbm_(m\\d\\d|hideout)\\[[0-9a-f]+\\]::generated::(?:part_\\d+::)?f_'
(hbm_m00[<hash>]::generated::part_03::f_10d1000: the translated code, not the crate's init, which
runs at startup). In tc's IR mode that function is only a wrapper, and the code is in LLVM's
functions, whose names have no crate: t_10d1000, tcc_10d1000, x87_slow_10d1000_b0_x871. Those go
where the wrapper at their address goes (ir_functions). A function without a name (LLVM's merging
of identical functions puts the body they share in one) goes where all its callers go, unless the
program's table has it. A pattern
that matches nothing fails the build: the page would then compile every DLL's code at start, which
is what it's there to prevent.

Each function must still be the only copy of its own code: wasm-opt's duplicate-function-elimination
keeps one of several identical functions, whichever module they are in, and if that one moves, the
others' callers and code-map entries lead to an empty slot (issue 3300). So build-wasm.sh doesn't
run it before the split, and it runs here afterwards, on each module by itself. And no function may
call one that goes to another module (check_calls), or nothing is written.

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
import collections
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


def function_imports(d):
    """How many functions the module imports: they have the first function indices."""
    for sid, a, _ in sections(d):
        if sid != 2:
            continue
        functions = 0
        count, p = leb(d, a)
        for _ in range(count):
            _, p = name(d, p)
            _, p = name(d, p)
            kind = d[p]
            p += 1
            if kind in (0, 4):  # a function's type; a tag: its attribute, then its type
                functions += kind == 0
                _, p = leb(d, p + (kind == 4))
                continue
            if kind in (1, 3):  # a table or a global: its type (0x63, 0x64: a heap type follows)
                heap = d[p] in (0x63, 0x64)
                p += 1
                if heap:
                    _, p = leb(d, p)
            if kind == 3:
                p += 1  # mutable
                continue
            flags = d[p]
            _, p = leb(d, p + 1)
            if flags & 1:
                _, p = leb(d, p)
        return functions
    return 0


def table_functions(d):
    """The function indices in the module's tables, one per slot."""
    def expr(p):  # an offset or a slot: i32.const, global.get, ref.func or ref.null, then end
        op = d[p]
        v, p = leb(d, p + 1)
        return (v if op == 0xD2 else None), p + 1
    for sid, a, _ in sections(d):
        if sid != 9:
            continue
        count, p = leb(d, a)
        for _ in range(count):
            flags, p = leb(d, p)
            if flags & 3 == 2:
                _, p = leb(d, p)  # the table
            if not flags & 1:
                _, p = expr(p)
            if flags & 3:
                p += 1  # what its slots are: functions, or a type
            n, p = leb(d, p)
            for _ in range(n):
                f, p = expr(p) if flags & 4 else leb(d, p)
                if f is not None:
                    yield f


# A translated function's Rust name, in whichever crate and part; and the LLVM functions of tc's IR
# mode, whatever their kind: tc names each <kind>_<guest address of the function, or of the part of
# one, that it holds>[_<more>], and ThinLTO adds .llvm.<hash> to an internal one that another module
# uses. The kinds aren't listed here: a new one would then stay behind.
RUST_NAME = re.compile(r"::generated::(?:(?:part|cold)_\d+::)?f_([0-9a-f]+)$")
IR_NAME = re.compile(r"^[a-z][a-z0-9]*(?:_[a-z][a-z0-9]*)*?_([0-9a-f]{4,8})(?:_\w*)?(?:\.[\w.]+)?$")
# How far past the start of a program's last translated function an address can still be in it.
LAST_FUNCTION = 1 << 20
# What the modules may use (the same for each of Binaryen's tools).
FEATURES = ["--enable-threads", "--enable-bulk-memory", "--enable-mutable-globals",
            "--enable-nontrapping-float-to-int", "--enable-sign-ext", "--enable-simd",
            "--enable-reference-types", "--enable-multivalue", "--enable-tail-call"]



def ir_functions(names, group_of):
    """The module (None: the program's) of each LLVM function named by a guest address, by name: the
    one of the last translated function at or before that address, since a part of a large function
    has an address inside it. The programs' modules are at addresses of their own, so an address is
    in one crate. Names whose address is in no translated function have no entry."""
    starts = sorted((int(m[1], 16), n) for n in names if (m := RUST_NAME.search(n)))
    addresses = [a for a, _ in starts]
    found = {}
    for n in names:
        if m := IR_NAME.match(n):
            address = int(m[1], 16)
            i = bisect.bisect_right(addresses, address) - 1
            if i >= 0 and address - addresses[-1] < LAST_FUNCTION:
                found[n] = group_of.get(starts[i][1])
    return found


def short_hash(data):
    return hashlib.sha256(data).hexdigest()[:16]


def call_graph(path, opt):
    """The direct calls in a module, (caller, callee) by name, from Binaryen (wasm-opt
    --print-call-graph). A function without a name is called by its number among the
    functions the module defines (its index less the imported ones), as in wasm-split's manifest.
    Fails at a call it can't read, and where there is none: such a module would pass unchecked."""
    graph = subprocess.run([opt, *FEATURES, path, "--print-call-graph", "-o", os.devnull],
                           check=True, capture_output=True, text=True).stdout
    plain = lambda n: re.sub(r"\\([0-9a-f]{2})", lambda m: chr(int(m[1], 16)), n)
    calls = []
    for line in graph.split("\n"):
        if not line.rstrip().endswith("// call"):
            continue
        # (Newer versions print a name's quotes as they are: <fn as extern "C">::call.)
        m = re.fullmatch(r'\s*"(.+)" -> "(.+)"; // call\s*', line)
        if not m or line.count('" -> "') != 1:
            sys.exit(f"{path}: can't read this call in Binaryen's call graph: {line.strip()}")
        calls.append((plain(m[1]), plain(m[2])))
    if not calls:
        sys.exit(f"{path}: no call in Binaryen's call graph: the calls between the modules can't be checked")
    return calls


def place_unnamed(calls, group_of, in_table):
    """Add the functions without a name to group_of that only one module's functions call (or other
    such functions that go there). Not those in the program's table (in_table, by such number): anything
    can call them there, before that module is loaded too."""
    callers = {}
    for a, b in calls:
        if b.isdigit() and a != b and int(b) not in in_table:
            callers.setdefault(b, set()).add(a)
    while True:
        new = {}
        for b, by in callers.items():
            to = {group_of.get(a) for a in by}
            if b not in group_of and len(to) == 1 and None not in to:
                new[b] = to.pop()
        if not new:
            return
        group_of.update(new)


def check_calls(path, calls, group_of):
    """Fail if a function calls one that goes to another module, from the program's module or from
    a DLL's. wasm-split makes such a call an indirect one through its second table, whose slot is
    null until that module is loaded: a trap if the call runs before (the code that stays must name
    moved code only through the code map, which dispatch guards), or if it never is."""
    bad = sorted({(a, b) for a, b in calls if group_of.get(b) and group_of.get(a) != group_of[b]})
    if bad:
        sys.exit(f"{path}: {len(bad)} calls into code of a module that may not be loaded, e.g.\n  " + "\n  ".join(
            f"{a} ({group_of.get(a) or 'the program'}) -> {b} ({group_of[b]})" for a, b in bad[:10]))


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
    opt = os.path.join(os.path.dirname(tool), "wasm-opt")
    if not os.path.isfile(opt):
        sys.exit(f"{path}: no {opt}: the calls between the modules can't be checked")
    translated = len(group_of)
    from_ir = ir_functions(names, group_of)
    group_of.update((n, g) for n, g in from_ir.items() if g)
    # A function that moves is at one slot of the table. At two, it stands for a merged one as well.
    index = dict(function_names(data))
    merged = [index[f] for f, n in collections.Counter(table_functions(data)).items()
              if n > 1 and index.get(f) in group_of]
    if merged:
        sys.exit(f"{path}: {len(merged)} functions to split out stand for identical ones too (wasm-opt's "
                 f"duplicate-function-elimination before the split), e.g.\n  " + "\n  ".join(merged[:10]))
    lost = [n for n in names if IR_NAME.match(n) and n not in from_ir]
    if from_ir and lost:
        print(f"{path}: {len(lost)} functions named by an address outside the translated code stay in "
              f"the program's module: {', '.join(lost[:5])}", file=sys.stderr)
    calls = call_graph(path, opt)
    imports = function_imports(data)
    place_unnamed(calls, group_of, {f - imports for f in table_functions(data)})
    check_calls(path, calls, group_of)
    groups = {}
    for n, mod in group_of.items():
        groups.setdefault(mod, []).append(n)
    print(f"{path}: {translated} translated functions split out"
          + (f", with {len(group_of) - translated} of LLVM's" if len(group_of) > translated else ""))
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
             "-o", primary, "--no-placeholders", "--import-namespace", imports_ns, *FEATURES, path],
            check=True,
        )
        # Identical functions of one module merged (see above). Not in a pruned build: the runtime
        # tells a cold function from a hot one by its pointer (cold.rs).
        if "cold" not in groups:
            for file in [primary, *(os.path.join(tmp, f"s_{mod}.wasm") for mod in groups)]:
                subprocess.run([opt, *FEATURES, "-g", "--optimize-level=2", "--shrink-level=2",
                                "--duplicate-function-elimination", file, "-o", file], check=True)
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
    # calls_checked: check_calls passed, which deusex-web's publish/build.py asks for.
    info = {"build": build, "imports": imports_ns, "calls_checked": True, "modules": modules, "images": images}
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
