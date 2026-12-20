#!/usr/bin/env python3
"""Implicit panics in winapi: code that panics on a value the guest program or the host chose,
found before a user hits it. On wasm a panic aborts the whole game: Halo's mouse handler ran
`x.clamp(0, w as i32 - 1)` while a mode change had the window 0 pixels wide (min > max).
audit-panics.py finds the explicit ones (todo!, untranslated instructions); this finds the rest.

Usage: audit-implicit-panics.py <clippy.json>... [--crate <path>] [--entry <regex>]
                                [--src <src>] [--accepted <file>] [--report <file>] [--top N]
                                [--accept]
  <clippy.json>  cargo clippy --message-format=json output with the restriction lints below
                 (audit-implicit-panics.sh runs it, natively and for wasm32); several are merged
  --crate        the crate audited, by its path in this checkout (default win32/winapi; the dos
                 crate is dos): its sources are <crate>/src, its accepted list
                 <crate>/implicit-panics.accepted
  --entry        a regex of function names that are the crate's entry points (tier 1), for a
                 crate without dllexports: the DOS layers' dispatchers and port handlers, which
                 translated code calls with the guest's registers
  --src          the crate's sources (default: <crate>/src)
  --accepted     the accepted findings (default: <crate>/implicit-panics.accepted)
  --report       write the full ranked list there (default: none; stdout gets the top N)
  --top          how many findings to print (default 40)
  --accept       rewrite the accepted file with the current findings (keeping '# why' comments);
                 only after looking at each new one
  --shrink       rewrite the accepted file without the keys no finding has any more and with
                 lower counts where fewer remain; it never adds a key or raises a count (the
                 burn-down's step after a fix; other lines and their '# why' stay as they are)
  --keys         write each finding's key, site (file:line), category and tier there, one per
                 line, tab-separated (audit-panic-tiers.py reads it)

Findings, by category (how they panic):
  clamp       x.clamp(lo, hi) with a bound that isn't a literal: panics when lo > hi (heuristic
              source scan: clippy has no lint for it)
  div         integer / or % by a computed value: panics on 0 in every profile
  abi-enum    a dllexport argument of a #[derive(ABIEnum)] type: win32_derive's from_abi
              unwraps TryFrom, so a value outside the enum panics before the function runs
  slice       a range slice [a..b] with computed bounds (clippy::indexing_slicing)
  index       an index [i] with a computed i (clippy::indexing_slicing)
  str-slice   a &str sliced by byte offsets: panics off a char boundary (clippy::string_slice)
  unwrap      unwrap()/expect(); try_into/from_utf8/parse ones weigh more, lock() ones less
  sub-feeds   a subtraction that can underflow, on a line that indexes, slices, clamps, divides
              or sizes an allocation with it: release builds (the web's) don't check overflow, so
              the wrapped value is what panics a moment later
  arith       other arithmetic that overflows: panics only with overflow checks (debug builds);
              in release it wraps silently, so these rank low
  index-guarded  an index or slice whose variables the function compared or bounded first
  clamp-guarded  a clamp whose bounds' variables the function compared or bounded first
  slice-api   split_at/copy_from_slice/chunks/step_by/windows/drain with a computed argument
              (heuristic source scan)
  dyn-export  a dynamic export's lookup (lookup_export/get_proc_address) unwrapped or panicking
              when the address is missing: a layout without "dynamic <dll>" turns a Win32 call
              into a crash (issue 302: CoCreateInstance(CLSID_DxDiagProvider) in Halo); refuse
              instead (com::try_new_object, can_make) (heuristic source scan)
  explicit    panic!/todo!/unimplemented!/unreachable! (audit-panics.py's territory; listed
              only so the gate sees new ones)

Ranked by reachability (from each finding's enclosing function, by name; a heuristic):
  tier 1  a #[win32_derive::dllexport] function (its arguments are the guest's), or one that
          reads host values (window size, host messages, file reads, the audio queue)
  tier 2  a function a tier-1 function calls, one or two calls away
  tier 3  the rest
and by subsystem: user32, d3d9, dsound, ddraw, kernel32's files and the window and mode paths
first. Score = category weight x tier weight (+ subsystem bonus).

The gate: each finding's key is file::function::category::code (the category as found, before
the guard checks above move it; the code with its whitespace taken out) and its count in that function, so editing other lines doesn't make a finding new.
Exits 1 if a key isn't in the accepted file or occurs more often than accepted, 0 if not, 2 on
bad input. The accepted file is one "key count" per line, '# why' optional after it.
"""
import argparse
import collections
import json
import os
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent

WEIGHT = {
    "clamp": 10, "dyn-export": 9, "div": 8, "abi-enum": 7, "slice": 7, "sub-feeds": 7, "str-slice": 6, "slice-api": 6,
    "index": 5, "unwrap": 4, "explicit": 3, "clamp-guarded": 2, "index-guarded": 2, "guest-mem": 2, "arith": 1,
}
TIER_WEIGHT = {1: 3, 2: 2, 3: 1}
# The subsystems that see degenerate host values: windows and mode changes, D3D9, DirectSound,
# DirectDraw, kernel32's file I/O, input.
FOCUS = re.compile(r"^(user32/|d3d9/|dsound|ddraw/|d3d6/|dinput|kernel32/(file|io|find|mapping))")
FOCUS_BONUS = 4

# A function that reads host values: its body names one of these.
HOST_MARKERS = re.compile(
    r"host_window_size\s*\(|\bscreen\s*\(\s*\)|host::Message\b|MouseMessage\b|KeyMessage\b"
    r"|\.read_file\s*\(|queued_bytes\s*\(|\.queued\s*\(|poll_message|wait_message"
    r"|resize_host_window\s*\(|\.poll\s*\(\s*\)|\.wait\s*\(\s*\)\s*;")
# Calls by these names say nothing about reachability (std methods, everywhere).
COMMON = set("""new default get get_mut set len is_empty push pop insert remove from into clone
borrow borrow_mut unwrap expect map ok err read write lock iter next min max clamp as_ref as_mut
to_string format fmt eq cmp hash drop with take replace contains find state note log info warn
trace debug error some none""".split())

# ---- source scanning -------------------------------------------------------------------------


def strip(src):
    """The source with comments, strings and char literals blanked (newlines kept), so braces and
    patterns in them don't count. Offsets are unchanged."""
    out = list(src)
    i, n = 0, len(src)

    def blank(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == "r" and re.match(r'r#*"', src[i:i + 8]) and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            m = re.match(r'r(#*)"', src[i:])
            end = src.find('"' + m.group(1), i + len(m.group(0)))
            end = n if end < 0 else end + 1 + len(m.group(1))
            blank(i + 1, end)
            i = end
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            blank(i + 1, j)
            i = j + 1
        elif c == "'":
            m = re.match(r"'(\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]+\}|.)|[^\\'])'", src[i:i + 12])
            if m:
                blank(i + 1, i + len(m.group(0)) - 1)
                i += len(m.group(0))
            else:
                i += 1  # a lifetime
        else:
            i += 1
    return "".join(out)


BLOCK = re.compile(r"\b(fn)\s+([A-Za-z_][A-Za-z0-9_]*)|\b(impl)\b|\b(mod|trait)\s+([A-Za-z_][A-Za-z0-9_]*)")
DLLEXPORT = re.compile(r"#\[\s*win32_derive::dllexport")


class Func:
    def __init__(self, name, qual, start, end, line0, line1, export):
        self.name, self.qual, self.start, self.end = name, qual, start, end
        self.line0, self.line1, self.export = line0, line1, export
        self.calls, self.host = set(), False


def match_brace(s, i):
    """The index after the } closing the { at i."""
    depth = 0
    for j in range(i, len(s)):
        if s[j] == "{":
            depth += 1
        elif s[j] == "}":
            depth -= 1
            if depth == 0:
                return j + 1
    return len(s)


def scan_file(rel, src):
    """The file's functions (with bodies), innermost-first lookup by line, and its stripped text."""
    s = strip(src)
    line_at = [0] * (len(s) + 1)
    ln = 1
    for k, ch in enumerate(s):
        line_at[k] = ln
        if ch == "\n":
            ln += 1
    line_at[len(s)] = ln
    blocks = []  # (start, end, kind, name)
    for m in BLOCK.finditer(s):
        # The block's body: the first { after the header at depth 0 of (), [] and <>, unless a ;
        # comes first (a declaration without a body).
        j, paren = m.end(), 0
        while j < len(s):
            ch = s[j]
            if ch in "([":
                paren += 1
            elif ch in ")]":
                paren -= 1
            elif ch == ";" and paren <= 0:
                j = -1
                break
            elif ch == "{" and paren <= 0:
                break
            j += 1
        if j < 0 or j >= len(s):
            continue
        end = match_brace(s, j)
        if m.group(1):
            kind, name = "fn", m.group(2)
        elif m.group(3):
            header = s[m.end():j]
            ids = re.findall(r"[A-Za-z_][A-Za-z0-9_]*", header.split(" for ")[-1])
            ids = [x for x in ids if x not in ("dyn", "mut", "const", "where", "Sized")]
            kind, name = "impl", ids[0] if ids else "impl"
        else:
            kind, name = m.group(4), m.group(5)
        blocks.append((m.start(), j, end, kind, name))
    funcs = []
    for (st, body, end, kind, name) in blocks:
        if kind != "fn":
            continue
        outer = [b for b in blocks if b[1] < st and b[2] >= end and b[3] != "fn"]
        outer.sort(key=lambda b: b[0])
        qual = "::".join([b[4] for b in outer] + [name])
        # The attributes right above the fn (doc comments are blank now).
        pre = s[max(0, st - 600):st]
        tail = pre[len(pre.rstrip()):]  # whitespace
        attrs = re.findall(r"(#\[[^\]]*\]\s*)+$", pre.rstrip() + " ")
        export = bool(DLLEXPORT.search(pre[-300:])) and bool(re.search(r"dllexport[^\n]*\]\s*(#\[[^\]]*\]\s*)*(pub(\([^)]*\))?\s+)?(unsafe\s+)?(extern\s+\"[^\"]*\"\s+)?$", pre))
        f = Func(name, qual, body, end, line_at[st], line_at[end - 1], export)
        f.sig = s[st:body]
        text = s[body:end]
        f.calls = set(re.findall(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*(?:::\s*<[^>]*>\s*)?\(", text))
        f.host = bool(HOST_MARKERS.search(text))
        funcs.append(f)
    return funcs, s, line_at


def enclosing(funcs, line):
    best = None
    for f in funcs:
        if f.line0 <= line <= f.line1 and (best is None or f.line1 - f.line0 < best.line1 - best.line0):
            best = f
    return best


# ---- heuristic source checks clippy has no lint for ------------------------------------------

LIT = r"\s*-?\*?(0x[0-9a-fA-F_]+(_?[iu](8|16|32|64|size))?|\d[\d_]*(\.\d*)?([eE][+-]?\d+)?(_?[iuf](8|16|32|64|128|size))?|[A-Z][A-Z0-9_]*(::[A-Z][A-Z0-9_]*)*|(i|u|f)(8|16|32|64|128|size)::(MIN|MAX))\s*"
CLAMP = re.compile(r"\.clamp\s*\(")
DYN_LOOKUP = re.compile(r"\b(lookup_export|get_proc_address)\s*\(")
DYN_PANIC = re.compile(r"\s*\.\s*(unwrap\s*\(|expect\s*\(|unwrap_or_else\s*\(\s*\|[^|]*\|\s*\{?\s*(panic|unreachable|todo|unimplemented)!)")
SLICE_API = re.compile(r"\.(split_at|split_at_mut|copy_from_slice|clone_from_slice|chunks|chunks_exact|chunks_mut|chunks_exact_mut|step_by|windows|drain|swap_remove|split_off|rotate_left|rotate_right)\s*\(")


def call_args(s, open_paren):
    """The top-level comma-separated arguments of the call whose ( is at open_paren."""
    depth, args, cur = 0, [], []
    for j in range(open_paren, min(len(s), open_paren + 400)):
        ch = s[j]
        if ch in "([{":
            depth += 1
            if depth == 1:
                continue
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                args.append("".join(cur))
                return args
        elif ch == "," and depth == 1:
            args.append("".join(cur))
            cur = []
            continue
        cur.append(ch)
    return None


def source_findings(rel, s, line_at):
    out = []
    for m in CLAMP.finditer(s):
        args = call_args(s, m.end() - 1)
        if not args or len(args) != 2:
            continue
        if all(re.fullmatch(LIT + r"(as\s+[iuf](8|16|32|64|size)\s*)?", a) for a in args):
            continue
        # clamp(lo, hi.max(lo)): hi can't be below lo.
        hm = re.search(r"\.max\(\s*([^()]*?)\s*\)\s*\)?\s*$", args[1])
        if hm and hm.group(1).replace(" ", "") == args[0].replace(" ", ""):
            continue
        line = line_at[m.start()]
        out.append((line, "clamp", ".clamp(" + ", ".join(a.strip() for a in args) + ")", "clamp with a computed bound"))
    for m in DYN_LOOKUP.finditer(s):
        if re.search(r"\bfn\s*$", s[max(0, m.start() - 8):m.start()]):
            continue
        args = call_args(s, m.end() - 1)
        if args is None:
            continue
        # The call's closing parenthesis: the arguments' text plus their commas.
        close = m.end() + sum(len(x) for x in args) + max(0, len(args) - 1) + 1
        tail = DYN_PANIC.match(s, close)
        if tail:
            line = line_at[m.start()]
            out.append((line, "dyn-export", f"{m.group(1)}(" + ", ".join(a.strip() for a in args) + ")." + tail.group(1).split("(")[0].strip(),
                        "a missing dynamic export panics: refuse instead (layout without its \"dynamic <dll>\")"))
    for m in SLICE_API.finditer(s):
        args = call_args(s, m.end() - 1)
        if args is None:
            continue
        name = m.group(1)
        if name in ("drain",) and args and re.fullmatch(r"\s*\.\.\s*", args[0]):
            continue
        if name not in ("copy_from_slice", "clone_from_slice") and args and all(re.fullmatch(LIT, a) for a in args if a.strip()):
            continue
        if name in ("copy_from_slice", "clone_from_slice") and args:
            # dst[..n].copy_from_slice(src): fine when n is a literal (the source a constant of
            # that size) or src.len() (the same slice).
            recv = s[max(0, m.start() - 160):m.start()]
            src_arg = args[0].strip().lstrip("&").strip()
            lm = re.search(r"\[\s*\.\.\s*([^\[\]]+?)\s*\]\s*$", recv)
            if lm and (re.fullmatch(LIT, lm.group(1)) or lm.group(1).replace(" ", "") == src_arg.replace(" ", "") + ".len()"):
                continue
        line = line_at[m.start()]
        out.append((line, "slice-api", f".{name}(" + ", ".join(a.strip() for a in args) + ")", f"{name} with a computed argument"))
    return out


# ---- clippy -----------------------------------------------------------------------------------

LINT_CAT = {
    "clippy::indexing_slicing": "index", "clippy::arithmetic_side_effects": "arith",
    "clippy::integer_division": "div", "clippy::modulo_arithmetic": "div",
    "clippy::unwrap_used": "unwrap", "clippy::expect_used": "unwrap", "clippy::get_unwrap": "unwrap",
    "clippy::string_slice": "str-slice", "clippy::panic": "explicit", "clippy::todo": "explicit",
    "clippy::unimplemented": "explicit", "clippy::unreachable": "explicit",
}
FEEDS = re.compile(r"\[|\.\.|clamp\s*\(|\.min\s*\(|with_capacity\s*\(|vec!\s*\[|/|%|\.resize\s*\(")


DIVISOR = re.compile(r"(?<![/*])[/%]=?\s*(\*?[A-Za-z0-9_.:]+(\s*\([^()]*\))?(\.[A-Za-z_]+\([^()]*\))*|\([^()]*\))")


def divisors(text):
    """The operands right of each / and % in an expression."""
    return [m.group(1) for m in DIVISOR.finditer(text)] or [""]


def safe_divisor(d):
    """A divisor that can't be 0: a nonzero literal or constant, or something .max(1)'d."""
    d = d.strip()
    while d.startswith("(") and d.endswith(")"):
        d = d[1:-1].strip()
    d = re.sub(r"\s+as\s+[iuf](8|16|32|64|size)$", "", d)
    if re.fullmatch(LIT, d) and not re.fullmatch(r"\s*-?0+\s*", d):
        return True
    return bool(re.search(r"\.max\(\s*[1-9][0-9_]*\s*\)$", d) or re.search(r"\.div_ceil|NonZero", d))


def span_text(sp):
    parts = []
    for k, t in enumerate(sp.get("text", [])):
        parts.append(t["text"][t["highlight_start"] - 1:t["highlight_end"] - 1])
    return " ".join(p.strip() for p in parts)


def clippy_findings(paths, src_root, prefix="win32/winapi/src/"):
    """{(rel, line, col): (category, code, message)} from clippy JSON, the audited crate's
    files only (`prefix`: its sources' path in the checkout)."""
    found = {}
    for p in paths:
        with open(p) as f:
            for raw in f:
                try:
                    d = json.loads(raw)
                except ValueError:
                    continue
                if d.get("reason") != "compiler-message":
                    continue
                m = d["message"]
                code = (m.get("code") or {}).get("code")
                if code not in LINT_CAT:
                    continue
                sp = next((x for x in m["spans"] if x["is_primary"]), None)
                if not sp:
                    continue
                # The span where the code is written, not inside a macro's expansion.
                while sp.get("expansion") and sp["expansion"].get("span") and prefix not in sp["file_name"]:
                    sp = sp["expansion"]["span"]
                fn = sp["file_name"]
                k = fn.find(prefix)
                if k < 0:
                    continue
                rel = fn[k + len(prefix):]
                cat = LINT_CAT[code]
                text = span_text(sp)
                if cat == "index" and re.search(r"\[[^\]]*\.\.[^\]]*\]\s*$", text):
                    cat = "slice"
                if cat == "arith" and re.search(r"(^|[^/])/[^/=]|%|/=|%=", text) and not re.search(r"\b[a-z_]+\s*-|-\s*[a-z_(]", text):
                    cat = "div"
                # Division by a constant can't panic (it only rounds): plain arithmetic.
                if cat == "div" and all(safe_divisor(d) for d in divisors(text)):
                    cat = "arith"
                cat = guest_cat(cat, text)
                key = (rel, sp["line_start"], sp["column_start"])
                prev = found.get(key)
                if prev is None or WEIGHT[cat] > WEIGHT[prev[0]]:
                    found[key] = (cat, text, m["message"])
    return found



def clippy_input_problems(paths, src_root, prefix):
    """Why the clippy JSON can't vouch for the audited crate, or [] when it can. Each input must
    have checked the crate (a compiler-artifact whose source is under `prefix`; target names don't
    tell the core from a leaf, both are `winapi`) and hold an audited-lint finding in the crate's
    own files (issue 2340): one in another crate (the core's, replayed when fresh) says nothing of
    this crate's lint config, and a crate-level allow, a [lints] table or RUSTFLAGS would turn the
    lints off here alone. A crate with no finding of its own carries a cfg(clippy) probe
    (win32/winapi_misc/src/lib.rs), accepted like any finding."""
    problems = []
    for p in paths:
        checked = False
        with open(p) as f:
            for raw in f:
                try:
                    d = json.loads(raw)
                except ValueError:
                    continue
                if d.get("reason") == "compiler-artifact" and \
                        "/" + prefix in "/" + (d.get("target") or {}).get("src_path", ""):
                    checked = True
                    break
        if not checked:
            problems.append(f"{p}: no compiler-artifact of {prefix} (a build error?)")
        elif not clippy_findings([p], src_root, prefix):
            problems.append(f"{p}: no audited-lint finding in {prefix}: the lints were off in this crate "
                            "(an allow of a lint group, a [lints] table, RUSTFLAGS?); a clean crate "
                            "carries a probe, as win32/winapi_misc/src/lib.rs does")
    return problems

# ---- ranking and the gate ---------------------------------------------------------------------


# A length that can't be the guest's: a literal, a CONSTANT or a size_of.
LITERAL_LEN = re.compile(r"^\s*\.\.=?\s*(\d+(usize|u32)?|[A-Z][A-Z0-9_]*|(std::mem::|mem::)?size_of::<[^>]+>\(\))\s*$")


def guest_cat(cat, text):
    """Guest memory at a guest pointer (memory[p], memory[p..]): out of range, Windows faults
    too (an access violation), so "guest-mem", ranked low. A second range whose length isn't a
    literal (memory[p..][..n]) is a slice by a computed or guest-returned length, which Windows
    doesn't fault on the same way (issue 0462: d3dx9 open_include's ID3DXInclude::Open byte
    count): "slice"."""
    if cat not in ("index", "slice") or not re.match(r"(ctx\.)?(memory|mem)\s*\[", text):
        return cat
    m = re.search(r"\]\s*\[([^\[\]]*)\]\s*$", text)
    if m and not LITERAL_LEN.match(m.group(1)):
        return "slice"
    return "guest-mem"


def unwrap_weight(line):
    if re.search(r"lock\(\)\s*\.\s*(unwrap|expect)", line):
        return 1
    if re.search(r"try_into\(\)|try_from\(|from_utf8|\.parse\b|from_str_radix|CString::new|\.last\(\)|\.first\(\)", line):
        return 6
    return WEIGHT["unwrap"]


def guarded(var, before):
    """Whether the function checked `var` before the line (a heuristic): compared it, or
    bound it with clamp/max/saturating arithmetic."""
    v = re.escape(var)
    return bool(re.search(rf"\b{v}\s*(==|!=|<=|>=|<|>)[^=]|[^=!<>](==|!=|<=|>=|<|>)\s*{v}\b"
                          rf"|\blet\s+(mut\s+)?{v}\b[^;]*\.(clamp|max|saturating_sub|checked_sub)\s*\("
                          rf"|\b{v}\s*\.\s*is_empty\s*\(", before))


def norm_code(t):
    return re.sub(r"\s+", "", t)[:120]


def is_test_file(rel):
    """A unit-test source: a tests.rs or *_tests.rs, or a file in a tests or *_tests directory
    (dos's svc_tests/)."""
    parts = rel.split("/")
    return any(p == "tests" or p.endswith("_tests") for p in parts[:-1]) or \
        parts[-1] == "tests.rs" or parts[-1].endswith("_tests.rs")


def load_accepted(path):
    """{key: (count, why)}. Keys have no spaces (the code's whitespace is taken out) but may
    hold '#', so a line is: key, count, then an optional '# why'."""
    acc = {}
    try:
        with open(path) as f:
            for line in f:
                if line.lstrip().startswith("#") or not line.strip():
                    continue
                key, _, rest = line.strip().partition(" ")
                count, _, why = rest.strip().partition(" ")
                if not count.isdigit():
                    count, why = "1", rest
                acc[key] = (int(count), why.strip().removeprefix("#").strip())
    except FileNotFoundError:
        pass
    return acc


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("clippy", nargs="+")
    ap.add_argument("--crate", default="win32/winapi")
    ap.add_argument("--entry")
    ap.add_argument("--src")
    ap.add_argument("--accepted")
    ap.add_argument("--report")
    ap.add_argument("--top", type=int, default=40)
    ap.add_argument("--accept", action="store_true")
    ap.add_argument("--keys")
    ap.add_argument("--shrink", action="store_true")
    a = ap.parse_args()
    crate = a.crate.strip("/")
    name = crate.rsplit("/", 1)[-1]
    prefix = crate + "/src/"
    a.src = a.src or str(HERE / crate / "src")
    a.accepted = a.accepted or str(HERE / crate / "implicit-panics.accepted")
    entry = re.compile(a.entry) if a.entry else None
    src_root = pathlib.Path(a.src)
    if not src_root.is_dir():
        print(f"audit-implicit-panics: no {src_root}", file=sys.stderr)
        return 2
    for p in a.clippy:
        if not os.path.exists(p):
            print(f"audit-implicit-panics: no {p}", file=sys.stderr)
            return 2

    # Every function in winapi, its calls, whether it's an entry point or reads host values.
    files, funcs_by_file, by_name = {}, {}, collections.defaultdict(list)
    for path in sorted(src_root.rglob("*.rs")):
        rel = str(path.relative_to(src_root))
        # Unit tests panic by design (their assertions) and never run in a game.
        if is_test_file(rel):
            continue
        src = path.read_text(errors="replace")
        funcs, s, line_at = scan_file(rel, src)
        files[rel] = (src.splitlines(), s, line_at)
        funcs_by_file[rel] = funcs
        for f in funcs:
            by_name[f.name].append(f)
    # Tiers: entry points and host readers, then one or two calls from them (by name; a name
    # defined more than 4 times or common in std is no evidence).
    tier = {}
    frontier = []
    for fs in funcs_by_file.values():
        for f in fs:
            if entry and entry.fullmatch(f.name):
                f.export = True
            if f.export or f.host:
                tier[id(f)] = 1
                frontier.append(f)
    for depth in (1, 2):
        nxt = []
        for f in frontier:
            for c in f.calls:
                if c in COMMON or len(by_name.get(c, ())) > 4:
                    continue
                for g in by_name.get(c, ()):
                    if id(g) not in tier:
                        tier[id(g)] = 2
                        nxt.append(g)
        frontier = nxt

    # Guest arguments of an ABIEnum type: win32_derive's from_abi unwraps the conversion, so a
    # value outside the enum (SetFilePointer's dwMoveMethod 3) panics before the body runs.
    abi_enums = set()
    for rel, (lines, s, line_at) in files.items():
        abi_enums |= set(re.findall(r"ABIEnum\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*pub\s+enum\s+([A-Za-z_][A-Za-z0-9_]*)", s))
    enum_args = []
    for rel, fs in funcs_by_file.items():
        for f in fs:
            if not f.export:
                continue
            for m in re.finditer(r"([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z_][A-Za-z0-9_:]*)", f.sig):
                ty = m.group(2).split("::")[-1]
                if ty in abi_enums:
                    line = f.line0 + f.sig[:m.start()].count("\n")
                    enum_args.append((rel, line, 0, "abi-enum", f"{m.group(1)}: {ty}",
                                      "a guest value outside the enum panics in from_abi"))

    clip = clippy_findings(a.clippy, src_root, prefix)
    # Each input must show clippy checked this crate with the audited lints on (issue 2340), or
    # its findings (or none) say nothing; --shrink would drop every accepted key.
    problems = clippy_input_problems(a.clippy, src_root, prefix)
    for why in problems:
        print(f"audit-implicit-panics: {why}", file=sys.stderr)
    if problems:
        return 2
    raw = [(rel, line, col, cat, text, msg) for (rel, line, col), (cat, text, msg) in clip.items()]
    for rel, (lines, s, line_at) in files.items():
        for (line, cat, text, msg) in source_findings(rel, s, line_at):
            raw.append((rel, line, 0, cat, text, msg))
    raw.extend(enum_args)

    findings = []
    for rel, line, col, cat, text, msg in raw:
        if rel not in files:
            continue
        # The gate's key takes the category as found, before the function's own checks move it
        # (index to index-guarded...): a fix that adds a bounds check mustn't make a new key.
        key_cat = cat
        lines = files[rel][0]
        src_line = lines[line - 1] if 0 < line <= len(lines) else ""
        stripped_line = files[rel][1].splitlines()[line - 1] if line - 1 < len(files[rel][1].splitlines()) else ""
        f = enclosing(funcs_by_file[rel], line)
        before = "\n".join(files[rel][1].splitlines()[(f.line0 - 1 if f else max(0, line - 40)):line - 1])
        if cat == "arith":
            sub = re.search(r"(^|[^-])-[^->=]|-=", text) and not re.match(r"\s*-\s*\d", text)
            if sub and FEEDS.search(re.sub(re.escape(text), "", stripped_line, count=1) if text else stripped_line):
                m = re.match(r"\s*\(?\s*([A-Za-z_][A-Za-z0-9_.]*)", text)
                cat = "arith" if m and guarded(m.group(1), before) else "sub-feeds"
        if cat == "div":
            # Divisors the function checked first (compared with something, or bounded).
            bases = [re.match(r"\(?\s*([A-Za-z_][A-Za-z0-9_.]*)", d.strip()) for d in divisors(text)]
            if all(b and guarded(b.group(1).removesuffix(".abs"), before) for b in bases):
                cat = "arith"
        if cat in ("index", "slice"):
            # The index's variables, all checked earlier in the function: a bounds check.
            m = re.search(r"\[([^\[\]]*)\]\s*$", text)
            ids = [x for x in re.findall(r"[A-Za-z_][A-Za-z0-9_.]*", m.group(1) if m else "")
                   if not re.fullmatch(r"as|[iuf](8|16|32|64|size)|usize|[A-Z][A-Z0-9_]*|len", x)]
            if ids and all(guarded(x, before) for x in ids):
                cat = "index-guarded"
        if cat == "clamp":
            # .clamp(lo, hi): its bounds' variables, checked earlier in the function.
            ids = [x for x in re.findall(r"[A-Za-z_][A-Za-z0-9_.]*", text[len(".clamp("):])
                   if not re.fullmatch(r"as|[iuf](8|16|32|64|size)|[A-Z][A-Z0-9_]*|min|max", x)]
            if ids and all(guarded(x, before) for x in ids):
                cat = "clamp-guarded"
        t = tier.get(id(f), 3) if f else 3
        w = unwrap_weight(src_line) if cat == "unwrap" else WEIGHT[cat]
        score = w * TIER_WEIGHT[t] + (FOCUS_BONUS if FOCUS.match(rel) else 0)
        why = (("entry" if entry else "dllexport") if f and f.export else "host values" if f and f.host else
               "called from an entry" if t == 2 else "")
        findings.append({
            "file": rel, "line": line, "fn": f.qual if f else "-", "cat": cat, "tier": t,
            "score": score, "code": text or src_line.strip(), "src": src_line.strip(), "why": why,
            "key_cat": key_cat,
        })
    findings.sort(key=lambda x: (-x["score"], x["file"], x["line"]))

    # Keys for the gate: file::fn::category::code, with a count.
    for x in findings:
        x["key"] = f'{x["file"]}::{x["fn"]}::{x["key_cat"]}::{norm_code(x["code"])}'
    counts = collections.Counter(x["key"] for x in findings)
    if a.keys:
        with open(a.keys, "w") as out:
            for x in findings:
                out.write(f'{x["key"]}\t{prefix}{x["file"]}:{x["line"]}\t{x["cat"]}\tt{x["tier"]}\n')

    by_cat = collections.Counter(x["cat"] for x in findings)
    by_tier = collections.Counter(x["tier"] for x in findings)
    head = (f"implicit panics in {name}: {len(findings)} findings; by category: "
            + ", ".join(f"{c} {n}" for c, n in sorted(by_cat.items(), key=lambda kv: -WEIGHT[kv[0]]))
            + f"; tier 1 {by_tier[1]}, tier 2 {by_tier[2]}, tier 3 {by_tier[3]}")

    def fmt(x):
        return (f'{x["score"]:3d} t{x["tier"]} {x["cat"]:<9} {prefix}{x["file"]}:{x["line"]}  '
                f'{x["fn"]}{" (" + x["why"] + ")" if x["why"] else ""}\n      {x["src"][:150]}')

    if a.report:
        with open(a.report, "w") as out:
            out.write(head + "\n\n")
            for x in findings:
                out.write(fmt(x) + "\n")

    acc = load_accepted(a.accepted)
    if a.shrink:
        out, dropped, lowered = [], 0, 0
        with open(a.accepted) as f:
            for line in f:
                if line.lstrip().startswith("#") or not line.strip():
                    out.append(line)
                    continue
                key, _, rest = line.rstrip("\n").partition(" ")
                n = acc.get(key, (1, ""))[0]
                have = counts.get(key, 0)
                if have == 0:
                    dropped += 1
                    continue
                if have < n:
                    lowered += 1
                    count, _, tail = rest.strip().partition(" ")
                    line = f"{key} {have}" + (f" {tail}" if tail else "") + "\n"
                out.append(line)
        with open(a.accepted, "w") as f:
            f.writelines(out)
        print(head)
        print(f"audit-implicit-panics: shrank {a.accepted}: {dropped} keys dropped, {lowered} counts lowered")
        return 0
    if a.accept:
        with open(a.accepted, "w") as out:
            out.write(f"# Implicit panics in {name}, accepted (audit-implicit-panics.py): one key and its count\n"
                      "# per line, '# why' after it. A finding not here (or more often) fails the gate.\n")
            for key in sorted(counts):
                why = acc.get(key, (0, ""))[1]
                out.write(f"{key} {counts[key]}" + (f"  # {why}" if why else "") + "\n")
        print(head)
        print(f"audit-implicit-panics: accepted {len(counts)} keys into {a.accepted}")
        return 0

    print(head)
    print(f"top {min(a.top, len(findings))} (score, tier, category, site, function):")
    for x in findings[:a.top]:
        print(fmt(x))
    new = [k for k in counts if counts[k] > acc.get(k, (0, ""))[0]]
    if not new:
        print(f"implicit-panic gate: pass ({len(counts)} keys, all accepted)")
        return 0
    newx = [x for x in findings if x["key"] in set(new)]
    seen = set()
    print(f"\nimplicit-panic gate: {len(new)} NEW (not in {a.accepted}):")
    for x in newx:
        if x["key"] in seen:
            continue
        seen.add(x["key"])
        print("  " + fmt(x).replace("\n", "\n  "))
    print("Fix them (saturating, checked, or the Win32 error return), or after review accept with --accept.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
