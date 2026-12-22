"""The wasm memory a program's module declares, against the memory the page creates for it.

wasm_memory.py <module.wasm>
    the module's imported memory limits, in MB ("min max"), as the page must create it.
wasm_memory.py --page <host.ts> --wasm <program>=<module.wasm> ... [--allow-unlisted]
    each built module instantiates with the memory that page creates for that program: the module's
    minimum is at most the page's initial size, the page's maximum at most the module's, and the
    module's memory is shared, as the page's is. Otherwise the start is a LinkError ("memory import
    has N pages which is smaller than the declared initial of M").
wasm_memory.py --page <host.ts> --build <build-wasm.sh> [--program <program> ...]
    without a build: the guest size build-wasm.sh (guest_feature) builds each program of the page
    with (or only the ones named) fits in the page's memory, leaving at least STATIC_MB for the
    module's other data. Necessary, not sufficient: that data's real size (4-54 MB) is only known
    from the module (--wasm).
wasm_memory.py --page <host.ts> --list
    the page's memory for each program, as JSON {program: [initial MB, maximum MB]}.

The page's side is read from the host.ts named, never repeated here: PROGRAMS' `memory`, or
DEFAULT_MEMORY for a program without one. The page and the build can come from different checkouts
(a hosted page's branch lists programs this one doesn't). A program the page doesn't list fails,
unless --allow-unlisted (then it is reported as not checked).
Exit: 0 all fit, 1 some don't, 2 the check couldn't run."""
import argparse
import json
import os
import re
import subprocess
import sys

PAGE = 64 << 10
PAGES_PER_MB = (1 << 20) // PAGE
# The least a module's data beside the guest takes (Duke Nukem 3D's: 4.4 MB; Deus Ex's 13.7).
STATIC_MB = 4


class CheckError(Exception):
    """The check couldn't run: an input isn't what it expects."""


def byte(data, i):
    if i >= len(data):
        raise CheckError("truncated module")
    return data[i], i + 1


def leb(data, i):
    result = shift = 0
    while True:
        b, i = byte(data, i)
        result |= (b & 0x7F) << shift
        shift += 7
        if b < 0x80:
            return result, i


def limits(data, i):
    """(flags, min, max or None, next index)"""
    flags, i = byte(data, i)
    low, i = leb(data, i)
    high, i = leb(data, i) if flags & 1 else (None, i)
    return flags, low, high, i


def imported_memory(data):
    """The module's imported memory: (initial pages, maximum pages or None, shared)."""
    if data[:4] != b"\0asm":
        raise CheckError("not a wasm module")
    i = 8
    while i < len(data):
        section, i = byte(data, i)
        size, i = leb(data, i)
        end = i + size
        if section == 2:  # imports
            count, i = leb(data, i)
            for _ in range(count):
                for _ in range(2):  # module, field
                    n, i = leb(data, i)
                    i += n
                kind, i = byte(data, i)
                if kind == 0:  # function: type index
                    _, i = leb(data, i)
                elif kind == 1:  # table: reftype, limits
                    _, _, _, i = limits(data, i + 1)
                elif kind == 2:
                    flags, low, high, i = limits(data, i)
                    if flags & 4:
                        raise CheckError("a 64-bit memory (memory64), which the page doesn't create")
                    return low, high, bool(flags & 2)
                elif kind == 3:  # global: valtype, mutability
                    i += 2
                else:
                    raise CheckError(f"import kind {kind}")
        i = end
    raise CheckError("no imported memory")


# The page's side: enough of a TypeScript scanner to read literals out of host.ts.
TOKEN = re.compile(r"""\s+|//[^\n]*|/\*.*?\*/
    |(?P<str>"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`)
    |(?P<word>[A-Za-z_$][\w$]*|\d[\w.]*)|(?P<punct>.)""", re.S | re.X)
OPEN = {"[": "]", "{": "}", "(": ")"}


def tokens(text):
    """[(kind, text)], kind "str" (its contents), "word" or "punct"; comments and spaces dropped."""
    out = []
    for m in TOKEN.finditer(text):
        if m.lastgroup == "str":
            out.append(("str", m.group()[1:-1]))
        elif m.lastgroup:
            out.append((m.lastgroup, m.group()))
    return out


def closing(toks, i):
    """The index of the bracket that closes the one at i."""
    depth = 0
    for j in range(i, len(toks)):
        kind, t = toks[j]
        if kind == "punct" and t in OPEN:
            depth += 1
        elif kind == "punct" and t in OPEN.values():
            depth -= 1
            if depth == 0:
                return j
    raise CheckError("unbalanced brackets in the page's PROGRAMS")


def split(toks, i, end):
    """The comma-separated elements of the bracket at i (closed at end): [(from, to)]."""
    parts, start, j = [], i + 1, i + 1
    while j < end:
        if toks[j][0] == "punct" and toks[j][1] in OPEN:
            j = closing(toks, j)
        elif toks[j] == ("punct", ","):
            parts.append((start, j))
            start = j + 1
        j += 1
    return [p for p in parts + [(start, end)] if p[0] < p[1]]


def pair(toks, i, what):
    """The [initial, maximum] literal at i, in MB."""
    t = [x[1] for x in toks[i : i + 5]]
    if len(t) < 5 or t[0] != "[" or t[2] != "," or t[4] != "]" or not (t[1].isdigit() and t[3].isdigit()):
        raise CheckError(f"{what}'s memory isn't a literal [initial, maximum]: {' '.join(t)}")
    return int(t[1]), int(t[3])


def page_memory(text):
    """{program: (initial MB, maximum MB)} of a page's host.ts: every entry of PROGRAMS, whatever
    build flag it is behind."""
    m = re.search(r"^const DEFAULT_MEMORY\b[^=\n]*=", text, re.M)
    p = re.search(r"^const PROGRAMS\b[^=\n]*= new Map[^\n]*?\((?=\[)", text, re.M)
    if not m or not p:
        raise CheckError("the page has no PROGRAMS or DEFAULT_MEMORY where this script looks for them")
    default = pair(tokens(text[m.end() : m.end() + 200]), 0, "DEFAULT_MEMORY")
    toks = tokens(text[p.end() :])
    found = {}

    def add(name, memory):
        if found.setdefault(name, memory) != memory:
            raise CheckError(f"{name} is listed twice, with memory {found[name]} and {memory}")

    def is_punct(j, t):
        return j < len(toks) and toks[j] == ("punct", t)

    def memories(a, b):
        return [j + 2 for j in range(a, b) if toks[j] == ("word", "memory") and is_punct(j + 1, ":")]

    for a, b in split(toks, 0, closing(toks, 0)):
        entries, rows, j = [], [], a  # rows: names of a table that a .map() makes entries of
        while j < b:
            if is_punct(j, "[") and toks[j + 1][0] == "str" and is_punct(j + 2, ","):
                parts = split(toks, j, closing(toks, j))
                strings = [toks[x][1] for x, y in parts if y == x + 1 and toks[x][0] == "str"]
                if is_punct(j + 3, "{"):  # ["name", {...}]
                    end = closing(toks, j + 3)
                    own = [k for x, y in split(toks, j + 3, end) for k in memories(x, x + 1)]
                    if len(own) > 1 or memories(j, end) != own:
                        raise CheckError(f"{toks[j + 1][1]}'s memory isn't one plain key of its entry")
                    add(toks[j + 1][1], pair(toks, own[0], toks[j + 1][1]) if own else default)
                    entries.append((j, end))
                    j = end
                elif len(strings) == len(parts) and is_punct(closing(toks, j) + 1, "."):  # ["a", "b"].map(...)
                    rows += strings
                    j = closing(toks, j)
                elif len(strings) >= 2 and is_punct(parts[-1][0], "["):  # ["name", "dir", "title", [env]]
                    rows.append(strings[0])
                    j = closing(toks, j)
            j += 1
        loose = {pair(toks, k, ", ".join(rows) or "an entry")
                 for k in memories(a, b) if not any(x <= k <= y for x, y in entries)}
        if len(loose) > 1 or (loose and not rows):
            raise CheckError(f"can't tell whose memory these are: {sorted(loose)} (programs {rows})")
        for name in rows:
            add(name, loose.copy().pop() if loose else default)
    if not found:
        raise CheckError("the page's PROGRAMS has no entries")
    return found


# The build's side.
def guest_sizes(memory_rs):
    """runtime's GUEST_SIZE: ({feature: MB}, the default's MB)."""
    m = re.search(r"pub const GUEST_SIZE: usize = (.*?);", memory_rs, re.S)
    if not m:
        raise CheckError("no GUEST_SIZE in runtime/src/memory.rs")
    sizes = {f: (int(n) << int(s)) >> 20
             for f, n, s in re.findall(r'feature = "([\w-]+)"\)\s*\{\s*(\d+) << (\d+)', m.group(1))}
    default = re.search(r"else\s*\{\s*(\d+) << (\d+)\s*\}\s*$", m.group(1))
    if not sizes or not default:
        raise CheckError("runtime/src/memory.rs's GUEST_SIZE isn't the cfg!(feature) chain this script reads")
    return sizes, (int(default.group(1)) << int(default.group(2))) >> 20


def guest_mb(build, programs):
    """{program: the guest's MB} as build-wasm.sh's guest_feature has them (run, in a clean environment)."""
    fn = re.search(r"^guest_feature\(\) \{\n.*?^\}\n", open(build).read(), re.S | re.M)
    if not fn:
        raise CheckError(f"no guest_feature() in {build}")
    sizes, default = guest_sizes(open(os.path.join(os.path.dirname(os.path.abspath(build)), "runtime/src/memory.rs")).read())
    r = subprocess.run(["bash", "-c", fn.group() + 'for p; do echo "$p $(guest_feature "$p")"; done', "-", *programs],
                       env={"PATH": os.environ.get("PATH", "/usr/bin:/bin")}, capture_output=True, text=True)
    if r.returncode or r.stderr:
        raise CheckError(f"guest_feature failed: {r.stderr.strip()}")
    out = {}
    for line in r.stdout.splitlines():
        program, *flags = line.split()
        features = re.findall(r"runtime/([\w-]+)", " ".join(flags))
        unknown = [f for f in features if f not in sizes and f != "guest-fold"]
        if unknown:
            raise CheckError(f"{program}: build-wasm.sh builds it with {unknown}, not a guest size this script knows")
        chosen = [f for f in sizes if f in features]  # GUEST_SIZE's order: the first set wins
        out[program] = sizes[chosen[0]] if chosen else default
    return out


def misfit_static(guest, memory):
    if guest + STATIC_MB > memory[0]:
        return (f"build-wasm.sh gives it a {guest} MB guest, and the page only {memory[0]} MB of memory "
                f"(it needs the guest and at least {STATIC_MB} MB of static data): it can't instantiate. "
                "Add its guest size to guest_feature, or raise the page's memory")


def misfit_module(module, memory):
    low, high, shared = module
    initial, maximum = (mb * PAGES_PER_MB for mb in memory)
    if low > initial:
        return (f"the module declares {low} pages ({low / PAGES_PER_MB:.2f} MB) of initial memory, and the page creates "
                f"{initial} ({memory[0]} MB): a LinkError at start. Is its guest size in build-wasm.sh's guest_feature?")
    if high is not None and maximum > high:
        return f"the page's maximum is {maximum} pages ({memory[1]} MB), more than the module's {high}: a LinkError at start"
    if not shared:
        return "the module's memory isn't shared, and the page creates a shared one: a LinkError at start"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("module", nargs="?")
    ap.add_argument("--page", metavar="HOST_TS")
    ap.add_argument("--wasm", action="append", default=[], metavar="PROGRAM=MODULE")
    ap.add_argument("--build", metavar="BUILD_WASM_SH")
    ap.add_argument("--program", action="append", default=[])
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--allow-unlisted", action="store_true")
    a = ap.parse_args()
    if a.module:
        if a.page or a.wasm or a.build:
            ap.error("a module alone, or --page with --wasm PROGRAM=MODULE")
        low, high, _ = imported_memory(open(a.module, "rb").read())
        print(f"{low / PAGES_PER_MB:.2f} {high / PAGES_PER_MB if high is not None else 'none'}")
        return 0
    if not a.page or not (a.wasm or a.build or a.list):
        ap.error("--page and one of --wasm, --build and --list")
    page = page_memory(open(a.page).read())
    if a.list:
        print(json.dumps(page, indent=1))
        return 0
    bad = 0

    def report(program, check):
        nonlocal bad
        memory = page.get(program)
        why = check(memory) if memory else "the page lists no such program (host.ts PROGRAMS)"
        if not memory and a.allow_unlisted:
            print(f"memory check: {program}: NOT CHECKED, {why}")
        elif why:
            bad += 1
            print(f"memory check: {program}: FAILED, {why}")
        else:
            print(f"memory check: {program}: ok, the page's {memory[0]} MB")

    if a.build:
        programs = a.program or sorted(page)
        guests = guest_mb(a.build, programs)
        for p in programs:
            report(p, lambda memory: misfit_static(guests[p], memory))
    for arg in a.wasm:
        p, _, path = arg.partition("=")
        module = imported_memory(open(path, "rb").read())
        report(p, lambda memory: misfit_module(module, memory))
    return 1 if bad else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (CheckError, OSError, UnicodeDecodeError) as e:
        print(f"memory check: couldn't run: {e}", file=sys.stderr)
        sys.exit(2)
