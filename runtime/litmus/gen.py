#!/usr/bin/env python3
"""Generate the x86-TSO litmus suite (issue 2460) for herd7.

Each test is written once, abstractly (per-thread lists of guest x86 memory operations), and
lowered through each *mapping*: how Theseus turns those guest operations into host operations on
a target. The mappings are read off the code (README.md's table cites file:line for each row);
change one there and here together.

  python3 runtime/litmus/gen.py        rewrite runtime/litmus/<mapping>/<test>.litmus
  python3 runtime/litmus/gen.py --check  exit 1 if a committed file differs from what gen writes

Guest operations (thread-private dummies are z0..z3):
  ("st", loc, v)       mov [loc], v                 plain store
  ("ld", r, loc)       mov r, [loc]                 plain load
  ("mfence",)          mfence
  ("xchg", loc, v)     xchg [loc], reg (reg = v)    locked store (InterlockedExchange)
  ("lockadd", z)       lock add [z], 0 on a private z: the "lock or [esp], 0" fence idiom
  ("cas_ld", r, loc)   eax = ecx = 0; lock cmpxchg [loc], ecx; r = eax: the
                       InterlockedCompareExchange(p, 0, 0) fenced read, which fails when [loc] != 0
"""

import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))

# name -> (threads, exists clause over abstract registers "T:rN" and final "loc" values, doc)
TESTS = {}


def test(name, threads, cond, doc):
    TESTS[name] = (threads, cond, doc)


# SB: x86 allows r0=0,r0=0 (the store buffer); a fence or locked op between forbids it.
test("SB", [[("st", "x", 1), ("ld", "r0", "y")], [("st", "y", 1), ("ld", "r0", "x")]],
     [("0:r0", 0), ("1:r0", 0)], "store buffering, no fence: allowed on x86")
test("SB+mfences", [[("st", "x", 1), ("mfence",), ("ld", "r0", "y")],
                    [("st", "y", 1), ("mfence",), ("ld", "r0", "x")]],
     [("0:r0", 0), ("1:r0", 0)], "Dekker with mfence")
test("SB+xchgs", [[("xchg", "x", 1), ("ld", "r0", "y")], [("xchg", "y", 1), ("ld", "r0", "x")]],
     [("0:r0", 0), ("1:r0", 0)], "Dekker with the flag stored by xchg (InterlockedExchange)")
test("SB+lockadds", [[("st", "x", 1), ("lockadd", "z0"), ("ld", "r0", "y")],
                     [("st", "y", 1), ("lockadd", "z1"), ("ld", "r0", "x")]],
     [("0:r0", 0), ("1:r0", 0)], "Dekker with lock add [private], 0 as the fence")
test("SB+cas_lds", [[("st", "x", 1), ("cas_ld", "r0", "y")], [("st", "y", 1), ("cas_ld", "r0", "x")]],
     [("0:r0", 0), ("1:r0", 0)], "Dekker reading the other flag with InterlockedCompareExchange(p,0,0)")
# SB+cas_lds with flags that start at 2 and are stored as 3, so each cmpxchg compares 0 with a
# nonzero flag and fails: x86 still locks (and writes back), so the earlier store is ordered
# before it; a CAS that only loads on failure need not be.
test("SB+cas_lds-fail", [[("st", "x", 3), ("cas_ld", "r0", "y")], [("st", "y", 3), ("cas_ld", "r0", "x")]],
     [("0:r0", 2), ("1:r0", 2)], "as SB+cas_lds with flags initially 2, so both cmpxchgs fail")

# MP: x86 forbids r0=1,r1=0 (stores in order, loads in order).
MP = [("1:r0", 1), ("1:r1", 0)]
test("MP", [[("st", "x", 1), ("st", "y", 1)], [("ld", "r0", "y"), ("ld", "r1", "x")]], MP,
     "message passing: data, then flag")
test("MP+mfences", [[("st", "x", 1), ("mfence",), ("st", "y", 1)],
                    [("ld", "r0", "y"), ("mfence",), ("ld", "r1", "x")]], MP, "MP, both sides fenced")
test("MP+xchg", [[("st", "x", 1), ("xchg", "y", 1)], [("ld", "r0", "y"), ("ld", "r1", "x")]], MP,
     "MP, flag published by xchg (a lock release), read plainly")
test("MP+cas_ld", [[("st", "x", 1), ("st", "y", 1)], [("cas_ld", "r0", "y"), ("ld", "r1", "x")]], MP,
     "MP, flag read by InterlockedCompareExchange(p,0,0)")

# LB: x86 forbids r0=1,r0=1 (no load-store reordering).
LB = [("0:r0", 1), ("1:r0", 1)]
test("LB", [[("ld", "r0", "x"), ("st", "y", 1)], [("ld", "r0", "y"), ("st", "x", 1)]], LB, "load buffering")
test("LB+mfences", [[("ld", "r0", "x"), ("mfence",), ("st", "y", 1)],
                    [("ld", "r0", "y"), ("mfence",), ("st", "x", 1)]], LB, "LB, fenced")
test("LB+xchgs", [[("ld", "r0", "x"), ("xchg", "y", 1)], [("ld", "r0", "y"), ("xchg", "x", 1)]], LB,
     "LB, stores by xchg")

# IRIW: x86 forbids the readers disagreeing on the order of independent writes.
IRIW = [("2:r0", 1), ("2:r1", 0), ("3:r0", 1), ("3:r1", 0)]
test("IRIW", [[("st", "x", 1)], [("st", "y", 1)],
              [("ld", "r0", "x"), ("ld", "r1", "y")], [("ld", "r0", "y"), ("ld", "r1", "x")]], IRIW,
     "independent reads of independent writes")
test("IRIW+mfences", [[("st", "x", 1)], [("st", "y", 1)],
                      [("ld", "r0", "x"), ("mfence",), ("ld", "r1", "y")],
                      [("ld", "r0", "y"), ("mfence",), ("ld", "r1", "x")]], IRIW, "IRIW, readers fenced")
test("IRIW+xchgs", [[("xchg", "x", 1)], [("xchg", "y", 1)],
                    [("ld", "r0", "x"), ("ld", "r1", "y")], [("ld", "r0", "y"), ("ld", "r1", "x")]], IRIW,
     "IRIW, writes by xchg")

# 2+2W: x86 forbids both first stores ending up last (stores in order).
W22 = [("x", 2), ("y", 2)]
test("2+2W", [[("st", "x", 2), ("st", "y", 1)], [("st", "y", 2), ("st", "x", 1)]], W22, "two writers")
test("2+2W+mfences", [[("st", "x", 2), ("mfence",), ("st", "y", 1)],
                      [("st", "y", 2), ("mfence",), ("st", "x", 1)]], W22, "2+2W, fenced")
test("2+2W+xchgs", [[("st", "x", 2), ("xchg", "y", 1)], [("st", "y", 2), ("xchg", "x", 1)]], W22,
     "2+2W, second stores by xchg")

INIT = {"SB+cas_lds-fail": {"x": 2, "y": 2}}

# ---------------------------------------------------------------------------------------------
# x86 (herd7's x86-TSO model): the reference.


def lower_x86(name, threads):
    """herd7's X86_64 front end (AT&T operands; its X86 one has no cmpxchg). x86-TSO is the same
    model for 32- and 64-bit code, and these are all 32-bit accesses."""
    out, regs = [], []
    for t, ops in enumerate(threads):
        code, rmap, free = [], {}, ["ebx", "esi", "edi"]
        for op in ops:
            k = op[0]
            if k == "st":
                code.append(f"movl ${op[2]},({op[1]})")
            elif k == "ld":
                rmap[op[1]] = free.pop(0)
                code.append(f"movl ({op[2]}),%{rmap[op[1]]}")
            elif k == "mfence":
                code.append("mfence")
            elif k == "xchg":
                code += [f"movl ${op[2]},%ecx", f"xchgl %ecx,({op[1]})"]
            elif k == "lockadd":
                code.append(f"lock addl $0,({op[1]})")
            elif k == "cas_ld":
                rmap[op[1]] = "eax"
                code += ["movl $0,%eax", "movl $0,%edx", f"lock cmpxchgl ({op[2]}),%edx"]
        out.append(code)
        regs.append(rmap)
    return out, regs, ""


# ---------------------------------------------------------------------------------------------
# AArch64. Location registers X1.. per thread; results W20..; scratch W4-W12.


def a64(plain_ld, plain_st, rmw):
    """An AArch64 mapping: plain load/store opcodes and the locked-op lowering ("tc", "interp",
    "llsc")."""

    def lower(name, threads):
        out, regs, init = [], [], []
        for t, ops in enumerate(threads):
            code, rmap, locs, nres, nlab = [], {}, {}, [20], [0]

            def loc(l):
                if l not in locs:
                    locs[l] = f"X{len(locs) + 1}"
                    init.append(f"{t}:{locs[l]}={l};")
                return locs[l]

            def res(r):
                rmap[r] = f"W{nres[0]}"
                nres[0] += 1
                return rmap[r]

            def label():
                nlab[0] += 1
                return f"L{t}{nlab[0]}"

            for op in ops:
                k = op[0]
                if k == "st":
                    code += [f"MOV W4,#{op[2]}", f"{plain_st} W4,[{loc(op[1])}]"]
                elif k == "ld":
                    code.append(f"{plain_ld} {res(op[1])},[{loc(op[2])}]")
                elif k == "mfence":
                    code.append("DMB ISH")
                elif k == "xchg":
                    a = loc(op[1])
                    code.append(f"MOV W5,#{op[2]}")
                    if rmw == "tc":  # atomic_swap: swap(SeqCst)
                        code.append(f"SWPAL W5,W6,[{a}]")
                    elif rmw == "interp":  # atomic_load(SeqCst) + atomic_cas(SeqCst) loop
                        code += [f"LDAR W6,[{a}]", "MOV W7,W6", f"CASAL W7,W5,[{a}]", "SUB W9,W7,W6"]
                    else:  # wasm32 LL/SC: atomic.fence (DMB ISH) around ldaxr/stlxr (#2848)
                        code += ["DMB ISH", f"LDAXR W6,[{a}]", f"STLXR W8,W5,[{a}]", "DMB ISH"]
                elif k == "lockadd":
                    a = loc(op[1])
                    if rmw in ("tc", "interp"):  # both: atomic_load + atomic_cas(old, old + 0)
                        code += [f"LDAR W6,[{a}]", "MOV W7,W6", f"CASAL W7,W6,[{a}]", "SUB W9,W7,W6"]
                    else:  # atomic_load (ldar) + atomic.fence-bracketed ldaxr/stlxr cmpxchg (#2848)
                        lab = label()
                        code += [f"LDAR W6,[{a}]", "DMB ISH", f"LDAXR W7,[{a}]", f"CMP W7,W6",
                                 f"B.NE {lab}", f"STLXR W8,W6,[{a}]", f"{lab}:", "DMB ISH"]
                elif k == "cas_ld":
                    a, r = loc(op[2]), res(op[1])
                    if rmw == "tc":  # atomic_cmpxchg: compare_exchange(SeqCst), and on a
                        # failed compare a CAS writing back the value seen (issue 2460)
                        lab = label()
                        code += [f"MOV {r},#0", "MOV W5,#0", f"CASAL {r},W5,[{a}]", f"CBZ {r},{lab}",
                                 f"MOV W7,{r}", f"CASAL W7,{r},[{a}]", f"SUB W9,W7,{r}", f"{lab}:"]
                    elif rmw == "interp":  # load, new = old == eax ? ecx : old, cas(old, new)
                        lab = label()
                        code += [f"LDAR {r},[{a}]", "MOV W5,#0", f"CBZ {r},{lab}", f"MOV W5,{r}",
                                 f"{lab}:", f"MOV W7,{r}", f"CASAL W7,W5,[{a}]", f"SUB W9,W7,{r}"]
                    else:  # i32.atomic.rmw.cmpxchg bracketed with atomic.fence (DMB ISH, #2848),
                        # then on a failed compare the fenced write-back cmpxchg of the value seen
                        fail, done = label(), label()
                        code += ["DMB ISH", f"LDAXR {r},[{a}]", f"CBNZ {r},{fail}", "MOV W5,#0",
                                 f"STLXR W8,W5,[{a}]", "DMB ISH", f"B {done}", f"{fail}:",
                                 "DMB ISH", f"LDAXR W7,[{a}]", f"SUB W9,W7,{r}", f"CBNZ W9,{done}",
                                 f"STLXR W8,{r},[{a}]", "DMB ISH", f"{done}:"]
            out.append(code)
            regs.append(rmap)
        return out, regs, " ".join(init)

    return lower


# ---------------------------------------------------------------------------------------------
# C11 (herd7 rc11.cat): the language-level mapping (Rust's atomics are C++20's; LLVM IR), which
# also stands in for the wasm threads spec, whose atomics are all seq_cst. Plain guest accesses
# are read_unaligned/write_unaligned, non-atomic: modelled here as relaxed, which is *stronger*
# than what Rust/LLVM or wasm promise for a racing non-atomic, so "allowed" here is allowed there
# too, and "forbidden" here is only an upper bound.


def c11(plain_ld_mo, plain_st_mo):
    def lower(name, threads):
        out, regs = [], []
        for t, ops in enumerate(threads):
            code, rmap = [], {}
            for op in ops:
                k = op[0]
                if k == "st":
                    code.append(f"atomic_store_explicit({op[1]}, {op[2]}, memory_order_{plain_st_mo});")
                elif k == "ld":
                    rmap[op[1]] = op[1]
                    code.append(f"int {op[1]} = atomic_load_explicit({op[2]}, memory_order_{plain_ld_mo});")
                elif k == "mfence":
                    code.append("atomic_thread_fence(memory_order_seq_cst);")
                elif k == "xchg":
                    code.append(f"int x{len(code)} = atomic_exchange_explicit({op[1]}, {op[2]}, memory_order_seq_cst);")
                elif k == "lockadd":  # expected value through the thread's private e<t>
                    n = len(code)
                    code += [f"int o{n} = atomic_load_explicit({op[1]}, memory_order_seq_cst);",
                             f"*e{t} = o{n};",
                             f"int c{n} = atomic_compare_exchange_strong_explicit({op[1]}, e{t}, o{n}, "
                             "memory_order_seq_cst, memory_order_seq_cst);"]
                elif k == "cas_ld":  # e<t> starts 0; a failed CAS leaves the value seen there
                    rmap[op[1]] = op[1]
                    n = len(code)
                    code += [f"int c{n} = atomic_compare_exchange_strong_explicit({op[2]}, e{t}, 0, "
                             "memory_order_seq_cst, memory_order_seq_cst);",
                             f"int {op[1]} = *e{t};",
                             f"if (c{n} == 0) {{ int w{n} = atomic_compare_exchange_strong_explicit("
                             f"{op[2]}, e{t}, {op[1]}, memory_order_seq_cst, memory_order_seq_cst); }}"]
            out.append(code)
            regs.append(rmap)
        return out, regs, ""

    return lower


# mapping -> (lowering, arch, herd7 model or None, what it stands for)
MAPPINGS = {
    "x86": (lower_x86, "X86_64", None, "the guest: x86-TSO"),
    "a64-tc": (a64("LDR", "STR", "tc"), "AArch64", None,
               "tc native on Apple M1 (LSE), default build; also wasm on an LSE engine"),
    "a64-tc-tso": (a64("LDAPR", "STLR", "tc"), "AArch64", None,
                   "tc native on M1 with runtime/tso-atomic (acquire loads are LDAPR with FEAT_LRCPC)"),
    "a64-interp": (a64("LDR", "STR", "interp"), "AArch64", None,
                   "interpreter (and the JIT, which leaves locked ops and mfence to it) on M1"),
    "a64-interp-tso": (a64("LDAPR", "STLR", "interp"), "AArch64", None,
                       "interpreter on M1 with runtime/tso-atomic"),
    "wasm-arm-llsc": (a64("LDR", "STR", "llsc"), "AArch64", None,
                      "wasm (tc/interp/JIT) on an ARM engine lowering RMWs to ldaxr/stlxr (assumed)"),
    "wasm-arm-tso": (a64("LDAR", "STLR", "tc"), "AArch64", None,
                     "wasm with tso-atomic on ARM: every plain access an i32.atomic (ldar/stlr, assumed)"),
    "c11": (c11("relaxed", "relaxed"), "C", "rc11.cat",
            "language level (Rust/LLVM, wasm spec), default build; plain as relaxed (optimistic)"),
    "c11-tso": (c11("acquire", "release"), "C", "rc11.cat",
                "language level with tso-atomic (Rust Acquire/Release; wasm makes them seq_cst)"),
}


def cond_str(arch, regs, cond):
    parts = []
    for k, v in cond:
        if ":" in k:
            t, r = k.split(":")
            reg = regs[int(t)][r]
            if arch == "AArch64":
                reg = "X" + reg[1:]
            elif arch == "X86_64":
                reg = "r" + reg[1:]
            parts.append(f"{t}:{reg}={v}")
        else:
            parts.append(f"{k}={v}")
    return "exists (" + " /\\ ".join(parts) + ")"


def render(mapping, name):
    lower, arch, _, what = MAPPINGS[mapping]
    threads, cond, doc = TESTS[name]
    code, regs, init = lower(name, threads)
    inits = INIT.get(name, {})
    lines = [f"{arch} {name}", f'"{doc}; mapping {mapping}: {what}"']
    if arch == "C":
        cas = [t for t, ops in enumerate(threads) if any(op[0] in ("lockadd", "cas_ld") for op in ops)]
        inits = dict(inits, **{f"e{t}": 0 for t in cas})
        lines.append("{ " + " ".join(f"{k}={v};" for k, v in inits.items()) + " }")
        for t, c in enumerate(code):
            args = ", ".join(f"atomic_int* {l}" for l in sorted({op[1] if op[0] in ("st", "xchg", "lockadd")
                                                                 else op[2] for op in threads[t]
                                                                 if op[0] != "mfence"}))
            if t in cas:
                args += f", int* e{t}"
            lines.append(f"P{t} ({args}) {{")
            lines += [f"  {s}" for s in c]
            lines.append("}")
        lines.append(cond_str(arch, regs, cond))
        return "\n".join(lines) + "\n"
    head = " ".join(f"{k}={v};" for k, v in inits.items())
    if arch == "AArch64":
        head = (head + " " + init).strip()
    lines.append("{" + ((" " + head + " ") if head else " ") + "}")
    width = [max([len(f"P{t}")] + [len(s) for s in c]) for t, c in enumerate(code)]
    lines.append(" " + " | ".join(f"P{t}".ljust(width[t]) for t in range(len(code))) + " ;")
    for row in range(max(len(c) for c in code)):
        cells = [(c[row] if row < len(c) else "").ljust(width[t]) for t, c in enumerate(code)]
        lines.append(" " + " | ".join(cells) + " ;")
    if arch == "AArch64":
        # Keep only runs whose last try succeeded (the real code loops on a failed one): a
        # store-exclusive's status W8, or a load-then-CAS's W9 = seen - expected, is 0.
        st = [f"{t}:X{n}=0" for t, c in enumerate(code) for n in (8, 9)
              if any(s.startswith(f"STLXR W{n}") or s.startswith(f"SUB W{n}") for s in c)]
        c = cond_str(arch, regs, cond)
        if st:
            c = c[:-1] + " /\\ " + " /\\ ".join(st) + ")"
        lines.append(c)
    else:
        lines.append(cond_str(arch, regs, cond))
    return "\n".join(lines) + "\n"


def main():
    check = "--check" in sys.argv
    bad = 0
    for m in MAPPINGS:
        os.makedirs(os.path.join(HERE, m), exist_ok=True)
        for t in TESTS:
            path = os.path.join(HERE, m, t + ".litmus")
            text = render(m, t)
            if check:
                if not os.path.exists(path) or open(path).read() != text:
                    print(f"stale: {os.path.relpath(path, HERE)}")
                    bad += 1
            else:
                with open(path, "w") as f:
                    f.write(text)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
