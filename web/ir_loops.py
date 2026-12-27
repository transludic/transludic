#!/usr/bin/env python3
"""ir_loops.py [--jobs N] [--list <file>] <crate dir>...

Every loop in the finished tc IR (<crate>/ir/*.ll and *.ll-x86_64) of a build with loop barriers (TC_ATOMICS=1 or
TC_LOOP_BARRIER=1) stops at a barrier every time round, or is one tc left out on purpose (deusex-web issue 3037). tc
says which in <crate>/ir/loops.txt (tc/src/codegen/looplist.rs). Exit 0: no finding; 1: findings; 2: could not check.

A loop is covered only if NO way round it misses the barrier: take the blocks that read @tcir_safepoint_requests out of
a function's control flow graph (every br, switch and computed jump's switch in it), and what still has a cycle is not
covered. Each remaining cycle is then named by the game's loop it belongs to (function entry, head address), whichever
copy or outlined part of the function it was found in. Findings:
  barred   tc gives the loop a barrier, but some copy or path goes round without it;
  unseen   tc's list has no such loop, or not this jump back to its head: nothing decided it needs none.
The rest are counted by tc's reason ("recursion": a function's calls of itself, which the lowering turned into jumps;
no loop of the game's, and no barrier in Rust mode either), and written to --list one per line: "<crate> <entry> <head> <reason> <kinds>",
where a kind is "blocks" (the game's own blocks), or the name of a loop the lowering made ("scan", "x87loop", ...)."""
import argparse, collections, concurrent.futures as cf, os, re, sys

LABEL = re.compile(r'label %([-\w$.]+)')
CASE = re.compile(r'i32 (-?\d+), label %([-\w$.]+)')
DEFINE = re.compile(r'^define [^@]*@"?([\w$.]+)"?\(')
BLOCK = re.compile(r'b(\d+)(?:_(.*))?$')
GUEST = re.compile(r'tg?[a-z]*_([0-9a-f]+)(?:_|$)')
KIND = re.compile(r'x87loop|[a-z_]*')
# llvm_recurrence.rs folds a function's calls of itself into jumps: a call goes to the entry, a return to the block after
# the call, each from a block of one of these names; a block after the game's last one sorts out the returns.
FOLDED = re.compile(r'(descend|looped|resume|quick|ancestor)\d+$')
# Loops that the lowering puts on the jump to the game's loop they run for (llvm_scan.rs, llvm_reduce.rs).
AHEAD = {"scan", "copy", "pair", "bytecmp", "reduce", "desc", "fill", "bounded"}
ENDS = {"br", "switch", "ret", "unreachable", "resume"}
# Native unchecked rows fold Op::Barrier into the per-thread attention poll at ATTN_OFF (-8 from %st).
# Functions with compiled calls thread %st per block part (%st.<block>_<part>, llvm_body.rs thread_state).
ATTN_PTR = re.compile(r'^  (%[-\w$.]+) = getelementptr i8, ptr %st(?:\.\d+_\d+)?, i64 -8\b')
ATTN_LOAD = re.compile(r'\bload atomic\b.*?\bptr (%[-\w$.]+)(?![-\w$.])')


class Bad(Exception):
    pass


def functions(path):
    """(name, {block: successors}, blocks with a barrier's load, {block: guest pc}, whether calls of itself are folded
    into it) of each function in the file.
    Strict: a block that does not end in exactly one known terminator is an error, never a lost edge."""
    name = None
    with open(path) as fh:
        for n, s in enumerate(fh, 1):
            if name is None:
                if s.startswith("define"):
                    m = DEFINE.match(s)
                    if not m:
                        raise Bad(f"{path}:{n}: a define without a name")
                    name, graph, safe, pcs, folded = m[1], {}, set(), {}, False
                    cur, ended, cases, attn_ptrs = "entry", None, False, set()
                continue
            if cases:  # the lines of a switch
                graph[cur].update(LABEL.findall(s))
                if entry:
                    pcs.update((l, int(p) & 0xffffffff) for p, l in CASE.findall(s))
                cases = "]" not in s
                continue
            if s.startswith("  %"):
                if "@tcir_safepoint_requests" in s:
                    safe.add(cur)
                elif m := ATTN_PTR.match(s):
                    attn_ptrs.add(m[1])
                elif attn_ptrs and (m := ATTN_LOAD.search(s)) and m[1] in attn_ptrs:
                    safe.add(cur)
                folded |= s.startswith("  %active = alloca i32")
                if ended is None:
                    graph[cur], ended = set(), False
                if ended:
                    raise Bad(f"{path}:{n}: code after the end of block {cur}")
                continue
            t = s.split(None, 1)
            if not t or t[0][0] == ";":
                continue
            if s[0] == "}":
                missing = {x for v in graph.values() for x in v} - set(graph)
                if not ended or missing:
                    raise Bad(f"{path}:{n}: {name}: block {cur} has no end, or no block {missing}")
                yield name, graph, safe, pcs, folded
                name = None
                continue
            if not s[0].isspace():
                l = t[0].rstrip(":").strip('"')
                if not t[0].endswith(":") or ended is False or l in graph:
                    raise Bad(f"{path}:{n}: not a new block after a finished one: {t[0]}")
                cur, ended, attn_ptrs = l, False, set()
                graph[cur] = set()
                continue
            if ended is None:
                graph[cur], ended = set(), False
            if ended:
                raise Bad(f"{path}:{n}: code after the end of block {cur}")
            if t[0] in ENDS:
                ended = True
                graph[cur].update(LABEL.findall(s))
                if t[0] == "switch":
                    entry = "%pc_in," in s
                    if entry:
                        pcs.update((l, int(p) & 0xffffffff) for p, l in CASE.findall(s))
                    cases = "]" not in s
            elif t[0] in ("invoke", "indirectbr", "callbr", "catchswitch", "catchret", "cleanupret") or " invoke " in s:
                raise Bad(f"{path}:{n}: a terminator this check does not follow: {t[0]}")
    if name is not None:
        raise Bad(f"{path}: {name} has no end")


def cycles(graph, nodes):
    """The strongly connected parts of graph[nodes] that hold a cycle (Tarjan, no recursion)."""
    index, low, stack, on, out, n = {}, {}, [], set(), [], 0
    for root in nodes:
        if root in index:
            continue
        index[root] = low[root] = n
        n += 1
        stack.append(root)
        on.add(root)
        work = [(root, iter(graph[root]))]
        while work:
            v, it = work[-1]
            for t in it:
                if t not in nodes:
                    continue
                if t not in index:
                    index[t] = low[t] = n
                    n += 1
                    stack.append(t)
                    on.add(t)
                    work.append((t, iter(graph[t])))
                    break
                if t in on:
                    low[v] = min(low[v], index[t])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[v])
                if low[v] == index[v]:
                    part = set()
                    while True:
                        x = stack.pop()
                        on.discard(x)
                        part.add(x)
                        if x == v:
                            break
                    if len(part) > 1 or v in graph[v]:
                        out.append(part)
    return out


class Listed:
    """A function's line of loops.txt."""

    def __init__(self, line):
        t = line.split()
        self.entry, self.pcs, self.heads, self.reps, self.unseen, self.past = int(t[0], 16), {}, {}, {}, [], {}
        for x in t[1:]:
            if x[0] == "!":
                self.unseen.append(tuple(int(p, 16) for p in x[1:].split(">")))
                continue
            if x[0] == "~":  # a jump back tc counted, to `head`, led past the head's test
                u, v, head = (int(p, 16) for p in x[1:].split(">"))
                self.past[u, v] = head
                continue
            p = x.split(":")
            pc = int(p[1], 16)
            self.pcs[int(p[0])] = pc
            if p[-1] in ("rep", "rep-short"):
                self.reps[pc] = p.pop()
            if len(p) == 4:
                self.heads[pc] = (p[2], {int(q, 16) for q in p[3].split(",")})


def judge(listed, head, jumps):
    """(finding or None, reason) for a cycle through `head` by the jumps back from the blocks `jumps`."""
    if head in listed.reps:
        if jumps <= {head}:
            return None, listed.reps[head]
        jumps = jumps - {head}
    what, known = listed.heads.get(head, (None, set()))
    if what is None:
        return "unseen", "-"
    if what.startswith("bar"):
        return "barred", what
    return (None if jumps <= known else "unseen"), what


def check_file(path, table):
    """[(entry, head, finding or None, reason, kind)] of one .ll, and how many functions and barriers it has."""
    out, nfun, nbar = [], 0, 0
    for name, graph, safe, pcs, folded in functions(path):
        nfun += 1
        nbar += len(safe)
        left = cycles(graph, set(graph) - safe)
        if not left:
            continue
        m = GUEST.match(name)
        listed = table.get(int(m[1], 16)) if m else None
        if listed is None:
            out += [(name, 0, "unseen", "-", "not a function tc listed")] * len(left)
            continue

        def pc(label):
            k = BLOCK.match(label)
            if not k:
                return None
            own, theirs = pcs.get("b" + k[1]), listed.pcs.get(int(k[1]))
            if own is not None and theirs is not None and own != theirs:
                raise Bad(f"{path}: {name}: block b{k[1]} is {own:x}, loops.txt says {theirs:x}")
            return own if own is not None else theirs

        def recursion(u, v):
            """The jump is a call of the function by itself, or a return from one."""
            ku, kv = BLOCK.match(u), BLOCK.match(v)
            returns = f"b{len(listed.pcs)}"
            return folded and (
                returns in (u, v) or ku and ku[2] and FOLDED.match(ku[2])
                and (ku[2][0] not in "dl" or pc(v) == listed.entry))

        for part in left:
            # The jumps back between the game's blocks: every cycle that leaves a block has one.
            back, inner = collections.defaultdict(set), {u: graph[u] & part for u in part}
            for u in part:
                for v in graph[u] & part:
                    ku, kv = BLOCK.match(u), BLOCK.match(v)
                    if not kv or kv[2] and ku and ku[1] == kv[1]:
                        continue
                    if recursion(u, v):
                        pu, pv = pc(u), pc(v)
                        if pu is None or pv is None or pv <= pu:
                            out.append((f"{listed.entry:x}", listed.entry, None, "recursion", "blocks"))
                            inner[u] = inner[u] - {v}
                        continue
                    pu, pv = pc(u), pc(v)
                    if pu is None or pv is None:
                        out.append((f"{listed.entry:x}", 0, "unseen", "-", f"block {u} or {v} has no address"))
                    elif pv <= pu:
                        back[listed.past.get((pu, pv), pv)].add(pu)
                        inner[u] = inner[u] - {v}
            for head, jumps in back.items():
                out.append((f"{listed.entry:x}", head, *judge(listed, head, jumps), "blocks"))
            # What still goes round is a loop the lowering made; it runs for the game's loop it leads to.
            for loop in cycles(inner, part):
                kinds = {KIND.match((BLOCK.match(x) or [0, 0, x])[2] or "block")[0] for x in loop}
                kind = min(kinds, key=len)
                seen, todo, to = set(loop), list(loop), set()
                while todo:
                    for v in graph[todo.pop()]:
                        if v in seen:
                            continue
                        seen.add(v)
                        k = BLOCK.match(v)
                        if k and not k[2]:
                            to.add(pc(v))
                        else:
                            todo.append(v)
                own = {pc(x) for x in loop if BLOCK.match(x)}
                heads = [h for h in own | to if h in listed.heads or h in listed.reps] or [None]
                if folded and (None in own or kind in ("pop", "redirect", "retry")):  # among the returns: one frame less each time
                    out.append((f"{listed.entry:x}", listed.entry, None, "recursion", kind))
                    continue
                near = [h for h in heads if h in (to if kind in AHEAD and not to & own else own)] or heads
                for h in near:
                    f, why = judge(listed, h, set()) if h is not None else ("unseen", "-")
                    at = h if h is not None else min((p for p in own if p is not None), default=0)
                    out.append((f"{listed.entry:x}", at, f, why, kind))
    return out, nfun, nbar


def check_files(args):
    crate, names, table = args
    r, nf, nb = [], 0, 0
    for n in names:
        try:
            a, b, c = check_file(os.path.join(crate, "ir", n), table)
        except (Bad, OSError, ValueError) as e:
            return None, str(e), 0
        r, nf, nb = r + a, nf + b, nb + c
    return r, nf, nb


def load(crate):
    """{function: Listed} of the crate's loops.txt, its .ll names; raises Bad if they can't belong together."""
    ir = os.path.join(crate, "ir")
    names = sorted(n for n in os.listdir(ir) if n.endswith((".ll", ".ll-x86_64")))
    with open(os.path.join(ir, "loops.txt")) as f:
        table = {x.entry: x for x in map(Listed, f)}
    with open(os.path.join(ir, "lowered.txt")) as f:
        wrote = {int(l.split()[0], 16) for l in f if l.strip() and l[0] != "#"}
    if set(table) != wrote:
        raise Bad(f"{ir}: loops.txt has {len(table)} functions, lowered.txt {len(wrote)}")
    if {f"t_{e:x}.ll" for e in wrote} - set(names):
        raise Bad(f"{ir}: a function tc lowered has no .ll")
    return names, table


def main():
    ap = argparse.ArgumentParser(usage=__doc__)
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--list")
    ap.add_argument("crates", nargs="+")
    a = ap.parse_args()
    work, tables, bars, nfiles = [], {}, 0, 0
    try:
        for c in a.crates:
            names, table = load(c)
            tables[c] = table
            nfiles += len(names)
            bars += sum(w.startswith("bar") for x in table.values() for w, _ in x.heads.values())
            for i in range(0, len(names), 200):
                part = names[i:i + 200]
                work.append((c, part, table))
    except (Bad, OSError, ValueError, IndexError) as e:
        print(f"IR LOOPS: could not check: {e}")
        return 2
    loops, nf, nb = {}, 0, 0
    with cf.ProcessPoolExecutor(a.jobs) as pool:
        for (c, _, _), (r, f, b) in zip(work, pool.map(check_files, work)):
            if r is None:
                print(f"IR LOOPS: could not check: {f}")
                return 2
            nf, nb = nf + f, nb + b
            for entry, head, finding, why, kind in r:
                x = loops.setdefault((os.path.basename(os.path.normpath(c)), entry, head), [set(), set(), set()])
                x[0].add(finding)
                x[1].add(why)
                x[2].add(kind)
    # tc's own look at the lowered blocks (before the .ll was made) must not know more than the .ll shows.
    for c, table in tables.items():
        for x in table.values():
            for _, to in x.unseen:
                y = loops.setdefault((os.path.basename(os.path.normpath(c)), f"{x.entry:x}", to), [set(), set(), set()])
                y[0].add("unseen")
                y[2].add("tc")
    count, found = collections.Counter(), collections.Counter()
    rows = []
    for (c, entry, head), (f, why, kind) in sorted(loops.items()):
        f = f - {None}
        text = f"{c} {entry} {head:x} {','.join(sorted(why))} {','.join(sorted(kind))}"
        for x in f:
            found[x] += 1
            print(f"FINDING {x}: {text}")
        if not f:
            count[",".join(sorted(why))] += 1
            rows.append(text)
    if a.list:
        with open(a.list, "w") as f:
            f.writelines(r + "\n" for r in rows)
    for why, n in count.most_common():
        print(f"  left out by tc: {n} {why}")
    print(f"IR LOOPS: {nfiles} files, {nf} functions, {nb} barriers for {bars} barred loops; loops without one: "
          f"{sum(count.values())} left out by tc, {found['barred']} barred, {found['unseen']} unseen")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
