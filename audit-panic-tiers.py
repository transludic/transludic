#!/usr/bin/env python3
"""Reachability tiers of a crate's accepted implicit panics (audit-implicit-panics.py's list).

Usage: audit-panic-tiers.py [--crate win32/winapi|win32/winapi_d3dx9] [--entry <regex>] [--needs <api-needed.json>]
                            [--tsv <file>] [--md <file>]

For each key of <crate>/implicit-panics.accepted (file::function::category::code count  # why): the
function it sits in, the DLL exports that reach it, and whether a guest value reaches its operands.
Both are heuristics over the sources, by name:

- reach: calls by name (a name defined more than MAX_DEFS times, or common in std, is no
  evidence) or qualified (Type::name, matched against the callee's qualified name), transitive
  from every #[dllexport]; the call distance is kept;
- taint: an export's parameters (but ctx) are guest values; so is a local bound from a guest
  value or guest memory, and a callee's parameter at a call whose argument (or receiver, for
  self) names one, to a fixed point. Taint carried through stored state (an object the guest
  made earlier) isn't followed: such sites read as B.

  A  reachable from an export, in a category that panics in a release build (indexing,
     slicing, unwrap/expect, division, sub-feeds, str-slice, slice-api, clamp, abi-enum,
     dyn-export, explicit panics, guest-memory spans), on a guest-tainted value (in the export
     itself any explicit panic counts: the guest's call reaches it); or + - * on an export's
     tainted values (a wrong size in release, not a panic);
  B  the rest of the panicking categories: no export reaches the site, or no guest-tainted
     value is in the expression (taint heuristic);
  C  + - * outside A (no overflow checks in the release and fast profiles: it wraps; a
     subtraction that feeds an index or allocation is sub-feeds, never C), Mutex::lock()
     unwraps, test code.

The review file (--annotate) overrides these per key: the hand review's tier and reason.

--needs: coverage/api-needed-<date>.json (tools/api_coverage.py --json): demand of an export =
the catalog games that need it; a key's demand is the largest of the exports reaching it.
Exit 0.
"""
import argparse
import collections
import importlib.util
import json
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "convert"))
import winapi_roots  # noqa: E402
spec = importlib.util.spec_from_file_location("aip", HERE / "audit-implicit-panics.py")
aip = importlib.util.module_from_spec(spec)
spec.loader.exec_module(aip)

MAX_DEFS = 6
NEAR = 2  # calls from an export that count for demand and the sample
# Categories that panic in a release build (overflow-checks off): everything but plain arith.
PANICS_IN_RELEASE = {"slice", "index", "unwrap", "div", "sub-feeds", "str-slice", "slice-api", "clamp",
                     "abi-enum", "dyn-export", "explicit", "guest-mem", "index-guarded", "clamp-guarded"}
CATS = set(aip.WEIGHT)
# Guest memory in an expression: a span or read of the guest's address space.
GUEST_MEM = re.compile(r"\b(ctx\.)?(memory|mem)\b|read_from_prefix|ref_from_prefix|\.read\(&|\.write\(&|read_u(8|16|32)|guest")
LOCK_UNWRAP = re.compile(r"\.lock\(\)\.(unwrap|expect)")
# The proven reasons tier C keys get in the accepted list.
C_ARITH = ("tier C: + - * that cannot panic in a shipped build: the release and fast profiles (every game "
           "build, build-wasm.sh --release, conformance) have no overflow checks, so it wraps; a wrapped value "
           "that indexes, slices or divides is its own key")
C_LOCK = ("tier C: Mutex::lock() fails only when poisoned, which needs a panic while it was held: the web's "
          "panic=abort never unwinds, and natively that panic is the failure")


LET = re.compile(r"\b(?:let|if\s+let|while\s+let)\s+([^=;]*?)(?::[^=;]*)?=(?!=)([^;{]*)")


def params(f):
    """A function's parameter names, in order (self first for a method)."""
    sig = f.sig[f.sig.find("(") + 1:]
    depth, cur, out = 0, [], []
    for ch in sig:
        if ch in "(<[":
            depth += 1
        elif ch in ")>]":
            if depth == 0:
                break
            depth -= 1
        if ch == "," and depth == 0:
            out.append("".join(cur))
            cur = []
            continue
        cur.append(ch)
    out.append("".join(cur))
    names = []
    for a in out:
        a = a.strip()
        if re.match(r"&?\s*(mut\s+)?self\b", a) or a.startswith("&'"):
            names.append("self")
            continue
        m = re.match(r"(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:", a)
        if m:
            names.append(m.group(1))
    return names


def guest_names(f):
    """The guest-tainted names in f: its tainted parameters (an export's, but ctx; or a
    caller's guest value passed in) and the locals bound from them or from guest memory (let x
    = ...; a fixed point over the body's let bindings)."""
    if getattr(f, "_guest_of", None) == len(f.tainted):
        return f._guest
    names = set(f.tainted)
    binds = [(re.findall(r"[a-z_][A-Za-z0-9_]*", m.group(1)), m.group(2)) for m in LET.finditer(f.body)]
    changed = True
    while changed:
        changed = False
        for pats, rhs in binds:
            new = [p for p in pats if p not in names and p not in ("mut", "ref", "some", "ok", "err")]
            if new and (GUEST_MEM.search(rhs) or any(re.search(rf"\b{re.escape(n)}\b", rhs) for n in names)):
                names |= set(new)
                changed = True
    f._guest, f._guest_of = names, len(f.tainted)
    return names


def mentions(text, names):
    return bool(GUEST_MEM.search(text)) or any(re.search(rf"\b{re.escape(n)}\b", text) for n in names)


def guest_operand(f, code):
    """Whether the expression names guest memory or a guest-tainted value of f."""
    return mentions(code, guest_names(f))


def parse_key(key):
    """file, function, category, code of an accepted key (the code may hold '::')."""
    parts = key.split("::")
    for i in range(2, len(parts)):
        if parts[i] in CATS:
            return parts[0], "::".join(parts[1:i]), parts[i], "::".join(parts[i + 1:])
    return parts[0], "", "?", "::".join(parts[1:])


def dll_of(rel, f):
    """The DLL an export belongs to: its file's or directory's name (d3d9/mod.rs -> d3d9)."""
    top = rel.split("/")[0]
    return top.removesuffix(".rs")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--crate", default="win32/winapi")
    ap.add_argument("--entry")
    ap.add_argument("--needs")
    ap.add_argument("--tsv")
    ap.add_argument("--md")
    ap.add_argument("--annotate", metavar="REVIEW",
                    help="rewrite the accepted list's reasons: keys without one (or with a plain 'baseline') get "
                         "their tier's: the review file's verdict (key, tier, reason; tab-separated) where it has "
                         "one, else the helper's tier. Other reasons stay. Keys and counts never change.")
    ap.add_argument("--keys", help="audit-implicit-panics.py --keys output: the current findings (keys not there are stale)")
    a = ap.parse_args()
    crate = a.crate.strip("/")
    src_root = HERE / crate / "src"
    entry = re.compile(a.entry) if a.entry else None
    # A winapi crate (win32/winapi, win32/winapi_d3dx9...): the reach graph is over every winapi
    # crate's sources (convert/winapi_roots.py), the crate's own first, since a d3dx9_27 export
    # reaches core functions and the other way round; the root-relative paths name the same
    # modules in any of them. A path already seen (each crate's lib.rs) is the first root's.
    roots = [src_root]
    if crate == "win32/winapi" or crate.startswith("win32/winapi_"):
        roots += [r for r in map(pathlib.Path, winapi_roots.checkout_roots(HERE)) if r != src_root]

    funcs_by_file, by_name, by_qual = {}, collections.defaultdict(list), {}
    for root, path in ((r, p) for r in roots for p in sorted(r.rglob("*.rs"))):
        rel = str(path.relative_to(root))
        if aip.is_test_file(rel) or rel in funcs_by_file:
            continue
        funcs, s, line_at = aip.scan_file(rel, path.read_text(errors="replace"))
        for f in funcs:
            f.rel = rel
            f.body = s[f.start:f.end]
            if entry and entry.fullmatch(f.name):
                f.export = True
            by_name[f.name].append(f)
            by_qual.setdefault((rel, f.qual), []).append(f)
        funcs_by_file[rel] = funcs
    # Test modules inside a source file (mod tests { ... }): not reachable from games.
    for fs in funcs_by_file.values():
        for f in fs:
            f.test = bool(re.search(r"(^|::)tests?(::|$)|_tests(::|$)", f.qual))

    demand = {}
    if a.needs:
        d = json.load(open(a.needs))
        for g, info in d.get("games", {}).items():
            for n in info.get("needs", []):
                demand.setdefault(n.lower(), set()).add(g)
    by_tail = collections.defaultdict(set)
    for k, gs in demand.items():
        by_tail[k.partition("!")[2]] |= gs
    game_bit = {g: 1 << i for i, g in enumerate(sorted({g for gs in demand.values() for g in gs}))}

    def export_demand(lab):
        """The games needing an export: dll!Func or dll!IFace::Method in api-needed's names
        (d3d9/mod.rs's modules are the interfaces); failing that, any DLL with that name (d3d6
        lives in ddraw's names, d3dx9_27 serves every d3dx9_NN)."""
        dll, _, fn = lab.partition("!")
        n = demand.get(lab.lower(), set()) | demand.get(f"{dll}!{fn.split('::')[-1]}".lower(), set())
        if not n:
            n = by_tail.get(fn.lower(), set())
        m = 0
        for g in n:
            m |= game_bit[g]
        return m

    # Which exports reach each function: a walk from every export, by callee name. Per function:
    # how many exports reach it, a few of them, and the games needing any of them (a bitmask).
    label = {}
    for fs in funcs_by_file.values():
        for f in fs:
            if f.export and not f.test:
                quals = f.qual.split("::")
                label[id(f)] = f"{dll_of(f.rel, f)}!{'::'.join(quals[-2:]) if len(quals) > 1 else f.name}"
    # Calls by name (a name defined at most MAX_DEFS times) or qualified (Type::name, matched
    # against the callee's qualified name: Bitmap::parse, of a name defined everywhere), with
    # each call's argument texts (for the taint below).
    CALL = re.compile(r"(\.\s*)?\b(?:([A-Z][A-Za-z0-9_]*)\s*::\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*(?:::\s*<[^>]*>\s*)?\(")
    callees, call_sites = {}, {}
    for fs in funcs_by_file.values():
        for f in fs:
            out, sites_ = [], []
            for m in CALL.finditer(f.body):
                method, ty, c = m.group(1), m.group(2), m.group(3)
                if c in aip.COMMON or c in ("if", "while", "match", "for", "return", "Some", "Ok", "Err"):
                    continue
                cands = [g for g in by_name.get(c, ()) if not g.test]
                if ty:
                    q = [g for g in cands if g.qual.endswith(f"{ty}::{c}") or f"::{ty}::" in f"::{g.qual}"]
                    cands = q if q else (cands if len(cands) <= MAX_DEFS else [])
                elif len(cands) > MAX_DEFS:
                    continue
                if not cands:
                    continue
                args = aip.call_args(f.body, m.end() - 1) or []
                recv = f.body[max(0, m.start() - 80):m.start()] if method else ""
                recv = re.split(r"[;{}=(,]", recv)[-1]
                sites_.append((cands, args, recv))
                out.extend(id(g) for g in cands)
            callees[id(f)] = out
            call_sites[id(f)] = sites_
    # Guest taint: an export's parameters (but ctx); a callee's parameter at an argument that
    # names a tainted value or guest memory (self for a method whose receiver does), to a fixed
    # point.
    allf = [f for fs in funcs_by_file.values() for f in fs]
    for f in allf:
        f.tainted = {p for p in params(f) if p not in ("ctx", "_ctx", "self")} if (f.export and not f.test) else set()
    work = [f for f in allf if f.tainted]
    while work:
        f = work.pop()
        names = guest_names(f)
        for cands, args, recv in call_sites[id(f)]:
            hot = [i for i, a in enumerate(args) if mentions(a, names)]
            recv_hot = bool(recv.strip()) and mentions(recv, names)
            if not hot and not recv_hot:
                continue
            for g in cands:
                ps = params(g)
                off = 1 if ps and ps[0] == "self" else 0
                add = {ps[i + off] for i in hot if i + off < len(ps)}
                if recv_hot and off:
                    add.add("self")
                add -= {"ctx", "_ctx"}
                if not add <= g.tainted:
                    g.tainted |= add
                    work.append(g)
    n_reach = collections.Counter()
    sample = collections.defaultdict(list)
    games_mask = collections.defaultdict(int)
    dist = {}
    for fid, lab in label.items():
        gm = export_demand(lab)
        # Breadth first: the depth is the shortest call distance from this export. The name graph
        # over-approximates far from the export, so demand and the sample count near ones only.
        seen, level, depth = {fid}, [fid], 0
        while level:
            nxt = []
            for x in level:
                n_reach[x] += 1
                dist[x] = min(dist.get(x, 99), depth)
                if depth <= NEAR:
                    games_mask[x] |= gm
                    if len(sample[x]) < 5:
                        sample[x].append(lab)
                for g in callees.get(x, ()):
                    if g not in seen:
                        seen.add(g)
                        nxt.append(g)
            level, depth = nxt, depth + 1
    called = {g for cs in callees.values() for g in cs}

    sites = None
    found_cats = collections.defaultdict(set)
    if a.keys:
        sites = collections.defaultdict(list)
        for l in open(a.keys):
            k, site, *rest = l.rstrip("\n").split("\t")
            sites[k].append(site)
            if rest:
                found_cats[k].add(rest[0])
    rows = []
    acc_path = HERE / crate / "implicit-panics.accepted"
    for line in open(acc_path):
        if line.startswith("#") or not line.strip():
            continue
        key, _, rest = line.strip().partition(" ")
        count, _, why = rest.strip().partition(" ")
        count = int(count) if count.isdigit() else 1
        why = why.strip().removeprefix("#").strip()
        rel, qual, cat, code = parse_key(key)
        # A function may be named like a category (glsl.rs's Gen::arith): take the split whose
        # function exists.
        parts = key.split("::")
        for i in range(2, len(parts)):
            if parts[i] in CATS and (rel, "::".join(parts[1:i])) in by_qual:
                qual, cat, code = "::".join(parts[1:i]), parts[i], "::".join(parts[i + 1:])
                break
        # The key keeps the category as found; the audit may have moved it: a subtraction that
        # feeds an index, a slice or an allocation (sub-feeds) panics in release a moment later,
        # so it is never plain arithmetic here.
        if "sub-feeds" in found_cats.get(key, ()):
            cat = "sub-feeds"
        fs = by_qual.get((rel, qual), [])
        exps, nexp, gm, test, is_called, host, d0 = [], 0, 0, False, False, False, 99
        for f in fs:
            nexp += n_reach[id(f)]
            gm |= games_mask[id(f)]
            exps += sample[id(f)]
            d0 = min(d0, dist.get(id(f), 99))
            test = test or f.test
            is_called = is_called or id(f) in called or f.export
            host = host or f.host
        guest = any(guest_operand(f, code) for f in fs)
        if not fs or (sites is not None and key not in sites):
            tier, note = "stale", "no finding has this key any more"
        elif test:
            tier, note = "C", "test code"
        elif cat == "unwrap" and LOCK_UNWRAP.search(code):
            tier, note = "C", C_LOCK
        elif cat not in PANICS_IN_RELEASE:
            if d0 == 0 and guest:
                tier, note = "A", "arithmetic in the export on its arguments or guest memory (heuristic; wraps in release builds, so the risk is a wrong size, not a panic)"
            else:
                tier, note = "C", C_ARITH
        elif d0 == 0 and (guest or cat == "explicit" or cat == "abi-enum"):
            tier, note = "A", "in the export, on its arguments or guest memory (heuristic)" if guest else "in the export: the guest's call reaches it"
        elif nexp and guest:
            tier, note = "A", f"{d0} call(s) from an export, on a guest value passed in or guest memory (taint heuristic)"
        elif d0 == 0:
            tier, note = "B", "in an export, on no guest-tainted value (taint heuristic: emulator state)"
        elif nexp:
            tier, note = "B", f"{d0} call(s) from an export, on no guest-tainted value (taint heuristic)"
        elif host:
            tier, note = "B", "host values only (no export reaches it)"
        else:
            tier, note = "B", "internal only (no export reaches it by name)"
        ex_sorted = sorted(set(exps))
        rows.append({"key": key, "count": count, "why": why, "file": rel, "fn": qual, "cat": cat,
                     "tier": tier, "note": note, "dll": rel.split("/")[0].removesuffix(".rs"),
                     "exports": ex_sorted, "sites": (sites or {}).get(key, []), "n_exports": nexp, "dist": d0, "demand": bin(gm).count("1")})

    if a.annotate:
        review = {}
        for l in open(a.annotate):
            if l.startswith("#") or not l.strip():
                continue
            k, t, why = l.rstrip("\n").split("\t")[:3]
            review[k] = (t, why)  # (a later line wins)
        by_key = {r["key"]: r for r in rows}
        out, n = [], collections.Counter()
        for line in open(acc_path):
            if line.startswith("#") or not line.strip():
                out.append(line)
                continue
            key, _, rest = line.rstrip("\n").partition(" ")
            count, _, why = rest.strip().partition(" ")
            why = why.strip().removeprefix("#").strip()
            if why and why.lower() != "baseline":
                out.append(line)
                n["kept"] += 1
                continue
            r = by_key.get(key)
            if key in review:
                t, reason = review[key]
            elif r is None or r["tier"] == "stale":
                t, reason = "B", "baseline, tier B: no current finding to classify"
            elif r["tier"] == "C":
                t, reason = "C", r["note"] if r["note"].startswith("tier C") else f"tier C: {r['note']}"
            elif r["tier"] == "B":
                t, reason = "B", f"baseline, tier B: {r['note']}"
            else:
                ex = ", ".join(r["exports"][:3])
                t, reason = "A", f"baseline, tier A: {r['note']} ({ex}); to fix (deusex-web plans/panicburn)"
            n[t] += 1
            out.append(f"{key} {count}  # {reason}\n")
        with open(acc_path, "w") as f:
            f.writelines(out)
        print("annotated:", dict(n))

    tc = collections.Counter(r["tier"] for r in rows)
    print("tiers:", dict(sorted(tc.items())), "keys", len(rows), "findings", sum(r["count"] for r in rows))
    if a.tsv:
        with open(a.tsv, "w") as out:
            out.write("tier\tdemand\tdll\tfunction\tcat\tcount\tn_exports\texports(near, first 5)\tnote\twhy\tkey\tdist\n")
            for r in sorted(rows, key=lambda r: (r["tier"], -r["demand"], r["dll"], r["fn"])):
                out.write(f'{r["tier"]}\t{r["demand"]}\t{r["dll"]}\t{r["fn"]}\t{r["cat"]}\t{r["count"]}\t{r["n_exports"]}\t'
                          f'{",".join(r["exports"][:5])}\t{r["note"]}\t{r["why"]}\t{r["key"]}\t{r["dist"]}\n')
    if a.md:
        agg = collections.defaultdict(lambda: [0, 0, collections.Counter()])
        for r in rows:
            k = (r["tier"], r["dll"], r["fn"])
            agg[k][0] += r["count"]
            agg[k][1] = max(agg[k][1], r["demand"])
            agg[k][2][r["cat"]] += r["count"]
        with open(a.md, "w") as out:
            out.write("| tier | demand | DLL | function | findings | categories |\n|---|---:|---|---|---:|---|\n")
            for (t, dll, fn), (n, dem, cats) in sorted(agg.items(), key=lambda kv: (kv[0][0], -kv[1][1], -kv[1][0], kv[0][1], kv[0][2])):
                out.write(f"| {t} | {dem} | {dll} | `{fn}` | {n} | {', '.join(f'{c} {k}' for c, k in cats.most_common())} |\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
