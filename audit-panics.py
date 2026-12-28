#!/usr/bin/env python3
"""Latent panics in a translated program, found before it runs: each one ends the program the
first time execution reaches it (a lost mission's CRT code hitting an untranslated fnstenv, a
timer's KillTimer still a todo!()).

Usage: audit-panics.py <generated dir> [--builtins <builtins.rs>] [--winapi <winapi src>]
                       [--ignore <file>]
  <generated dir>  tc's output, the directory of generated *.rs (e.g. out/foo/src, or out/foo/src/generated).
                   A crate translated in IR mode (TC_IR) has its functions in out/foo/ir, which
                   is read too
  --builtins       the program's builtins table (tc --emit-builtins): adds sections 2 and 3
  --winapi         winapi's sources (default: this checkout's win32/winapi/src, which stands for
                   every winapi crate's: win32/winapi_*/src too, convert/winapi_roots.py)
  --ignore         addresses (hex, one per line, # comments) already checked and found not to
                   be reachable code: listed apart and not counted as ungated

1. Instructions tc leaves untranslated: a translation gap in Rust text (`translation_gap`), a trap
   in IR (`tcir_trap`). (A call of either in a form this script can't read is an error.) The
   interpreter gets them, and ends the program at one it has no arm for, or at any of them in a
   build without it. Those ir/steps.txt has as `step` or `forced` it runs and goes on after: they
   are only counted apart. 64-bit code has no interpreter: it ends at the instructions of
   ir/gap_exits.txt, and at an int3 or ud2 whose exception the program doesn't take. They are
   split by whether the program can reach them on the CPU the runtime reports. The generated code
   says which cpuid it calls: cpuid_sse2 (tc --sse) or cpuid64 report SSE2 and nothing newer;
   plain cpuid reports FPU, TSC and MMX only. (IR has cpuid's table inline: the leaf-1 signature
   tells which.) Instructions beyond that sit behind the program's own CPU-feature checks (GATED).
   Everything else is UNGATED: it runs wherever its code does. A program that never calls cpuid
   gates nothing. SSE that ir/steps.txt has as `no-sse` (a build without --sse) has a line of its
   own: a call of cpuid somewhere doesn't show that this code depends on it. Untranslated instructions in data that tc's memory scan decoded as code also
   land here (outsb, aas, arpl... at addresses that read as ASCII): check the address before
   implementing one. An ungated mnemonic that this checkout's tc now translates (named in
   tc/src/codegen) is marked STALE: retranslating fixes it (SSE in 32-bit code: with --sse; system
   instructions in a flat DOS program: with TC_IR). Rewritten code (a gap for self-modified bytes)
   is counted apart. In IR mode the functions tc couldn't lower, and so left as Rust text, are
   listed with the reason.
2. Imports bound to panicking stubs (functions winapi doesn't have), by DLL.
3. Imported winapi functions whose body has todo!/unimplemented!/panic! (comments ignored).
   Most panic only for an unusual argument; read the line.

Exits 1 if any ungated or `no-sse` instruction is left, so a build script can stop on it, and 2 if there is
nothing to audit, a file is missing, tc's lists and its IR don't agree or its text isn't in a form
this script reads. (Python's own status for a crash is 1 too, with a message on stderr; the audit
itself writes nothing there.) Mnemonics are iced-x86's names. The gated tables are by name, so an
instruction missing from them is reported as ungated: on the safe side.
"""
import argparse
import collections
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "convert"))
import winapi_roots  # noqa: E402

# Beyond SSE2: SSE3, SSSE3, SSE4.1/4.2, BMI/ABM/POPCNT and 3DNow!/AMD prefetch.
BEYOND_SSE2 = {
    "Addsubpd", "Addsubps", "Haddpd", "Haddps", "Hsubpd", "Hsubps", "Lddqu", "Movddup",
    "Movshdup", "Movsldup", "Fisttp", "Monitor", "Mwait",
    "Pabsb", "Pabsd", "Pabsw", "Palignr", "Phaddd", "Phaddsw", "Phaddw", "Phsubd", "Phsubsw",
    "Phsubw", "Pmaddubsw", "Pmulhrsw", "Pshufb", "Psignb", "Psignd", "Psignw",
    "Blendpd", "Blendps", "Blendvpd", "Blendvps", "Dppd", "Dpps", "Extractps", "Insertps",
    "Movntdqa", "Mpsadbw", "Packusdw", "Pblendvb", "Pblendw", "Pcmpeqq", "Pcmpgtq",
    "Pcmpestri", "Pcmpestrm", "Pcmpistri", "Pcmpistrm", "Pextrb", "Pextrd", "Pextrq",
    "Phminposuw", "Pinsrb", "Pinsrd", "Pinsrq", "Pmuldq", "Pmulld", "Ptest", "Roundpd",
    "Roundps", "Roundsd", "Roundss", "Crc32", "Popcnt", "Lzcnt",
    "Andn", "Bextr", "Blsi", "Blsmsk", "Blsr", "Bzhi", "Mulx", "Pdep", "Pext", "Rorx", "Sarx",
    "Shlx", "Shrx", "Prefetch", "Prefetchw", "Femms",
}
# SSE, SSE2 and the P6 additions plain cpuid doesn't report (CMOV, CX8, FXSR).
SSE_SSE2_P6 = {
    "Cmpxchg8b", "Fcomi", "Fcomip", "Fucomi", "Fucomip", "Fxsave", "Fxrstor", "Ldmxcsr",
    "Stmxcsr", "Sfence", "Lfence", "Mfence", "Clflush", "Pause", "Maskmovq", "Maskmovdqu",
    "Movntq", "Movnti", "Movntps", "Movntpd", "Movntdq", "Movdq2q", "Movq2dq", "Movdqa",
    "Movdqu", "Pshufd", "Pshufhw", "Pshuflw", "Pshufw", "Pextrw", "Pinsrw", "Pmovmskb",
    "Pavgb", "Pavgw", "Pmaxsw", "Pmaxub", "Pminsw", "Pminub", "Psadbw", "Pmulhuw", "Pmuludq",
    "Paddq", "Psubq", "Pslldq", "Psrldq", "Punpckhqdq", "Punpcklqdq",
    "Prefetchnta", "Prefetcht0", "Prefetcht1", "Prefetcht2",
}


# Names the patterns below would take for vector instructions, but none of them is behind a check for SSE or AVX.
PLAIN = {"Verr", "Verw", "Insd", "Outsd", "Lodsd", "Stosd", "Scasd", "Lss",
         "Vmcall", "Vmclear", "Vmfunc", "Vmgexit", "Vmlaunch", "Vmload", "Vmmcall", "Vmptrld", "Vmptrst", "Vmread",
         "Vmresume", "Vmrun", "Vmsave", "Vmwrite", "Vmxoff", "Vmxon"}
# iced-x86 has one name for the string instruction and the SSE2 one. The string one has no operands in tc's text.
STRINGS = {"movsd": "Movsd(string)", "cmpsd": "Cmpsd(string)"}


def beyond_sse2(m):
    return (m in BEYOND_SSE2 or m.startswith("V") and m not in PLAIN  # VEX/EVEX: AVX and later
            or re.fullmatch(r"P(min|max)(sb|sd|uw|ud)|Pmov[sz]x\w+", m) is not None)


def sse_sse2_p6(m):
    return (m in SSE_SSE2_P6 or m.startswith(("Cmov", "Fcmov"))
            or re.fullmatch(r"(?!P)\w+(ps|pd|ss|sd)", m) is not None and m not in PLAIN)


# What tc leaves to the interpreter as a trap (front.rs is_trap, and a far return), by opcode.
TRAPS = {0xCC: "Int3", 0xCD: "Int", 0xCE: "Into", 0xF1: "Int1", 0xF4: "Hlt", 0x62: "Bound",
         0x6C: "Insb", 0x6D: "Insd", 0x6E: "Outsb", 0x6F: "Outsd", 0xCA: "Retf", 0xCB: "Retf"}
PREFIXES = {0x26, 0x2E, 0x36, 0x3E, 0x64, 0x65, 0x66, 0x67, 0xF0, 0xF2, 0xF3}
# (White space: tc's text may have been through rustfmt.)
GAP = re.compile(r'\btranslation_gap(?:_cont)?\(\s*(?:ctx,\s*)?0x([0-9a-f]+),\s*"((?:[^"\\]|\\.)*)"')
GAP_CALL = re.compile(r"\btranslation_gap(?:_cont)?\s*\(")
TRAP = re.compile(r"\bcall i64 @tcir_trap\(ptr %\w+, i32 (-?\d+)\)")
TRAP_CALL = re.compile(r"\bcall\b[^\n@]*@tcir_trap\(")
# How IR leaves at the check of code bytes the program rewrites: EXIT_GUARD (11, runtime exit_kind.rs) << 32 | address.
# (Not any such number: a constant of the program's can have that value.)
GUARD_EXIT = re.compile(r"\bor\b[^\n]*%\w+, 47244640256\b")
GUARD = re.compile(r"%(\w+) = zext i32 (-?\d+) to i64\n\s*%\w+ = or i64 %\1, 47244640256\n")
# 64-bit code: a trap the runtime gives the program as an exception, and panics if the program doesn't take it, by the
# exception's code; and EXIT_GAP (9) << 32 | address, which ends the program.
LONG_TRAP = re.compile(r"\bcall i32 @tcir_long_trap\(ptr %\w+, i32 (-?\d+), i32 (-?\d+)\)")
LONG_TRAP_CALL = re.compile(r"\bcall\b[^\n@]*@tcir_long_trap\(")
LONG_TRAPS = {0x80000003: "Int3", 0x80000004: "Int1", 0xC000001D: "Ud2"}
RET = re.compile(r"\bret i64 (\d+)\b")
# cpuid's vendor string and leaf-1 signature (runtime ops/misc.rs cpuid_leaves), as IR selects.
CPUID_LL = re.compile(r"= select i1 %\w+, i32 1970169159,")
SSE2_LL = re.compile(r"= select i1 %\w+, i32 3881,")


def fail(why):
    print(f"audit-panics: {why}", file=sys.stderr)
    sys.exit(2)


def gap_mnemonic(what):
    """iced-x86's name for a gap's instruction: "<address> <instruction>: <why>", or without the address."""
    text = re.sub(r"^(?:[0-9a-f]{4}:[0-9a-f]{4}|[0-9a-f]{8}) ", "", what).split(":")[0].split()
    if text and text[-1] in STRINGS:
        return STRINGS[text[-1]]
    m = re.search(r": ([A-Z][A-Za-z0-9_]*) not implemented$", what)
    if m:
        return m[1]
    what = re.sub(r"^(?:[0-9a-f]{4}:[0-9a-f]{4}|[0-9a-f]{8}) ", "", what)
    words = [w for w in what.split(":")[0].split()
             if w not in ("lock", "rep", "repe", "repne", "xacquire", "xrelease", "bnd", "notrack")]
    if not words:
        return "Unknown"
    if words[0] == "int" and words[1:] in (["3"], ["1"]):
        return "Int" + words[1]
    return words[0].capitalize()


def trap_mnemonic(data, names, at):
    """The trap at `at`: by its opcode in the module's image as tc wrote it (data/<address>.raw), or an instruction
    tc doesn't lower, which ir/steps.txt names."""
    for base, image in data:
        if base <= at < base + len(image):
            code = image[at - base:at - base + 15]
            short = False
            while code and code[0] in PREFIXES:
                short |= code[0] == 0x66
                code = code[1:]
            if code[:2] == b"\x0f\x0b":
                return "Ud2"
            if short and code[:1] in (b"\x6d", b"\x6f"):  # (of 32-bit code; a real-mode program's are the other way round)
                return "Insw" if code[0] == 0x6D else "Outsw"
            if code and code[0] in TRAPS:
                return TRAPS[code[0]]
    return names.get(at, "Trap")


def found(call, read, text, f, what):
    """Everything `read` finds in f's text; an error when that isn't every `call`: this script no
    longer reads what tc writes, and would report nothing where there is something."""
    calls, got = [m.start() for m in call.finditer(text)], list(read.finditer(text))
    if len(calls) != len(got):
        odd = next((c for c in calls if not any(m.start() <= c < m.end() for m in got)), 0)
        line = text.count("\n", 0, odd)
        fail(f"{f}:{line + 1}: {len(calls)} {what}, but only {len(got)} in a form this script reads; not this one: "
             f"{text.splitlines()[line].strip()[:160]}")
    return [m.groups() for m in got]


def read_ir(ir):
    """An IR crate's functions (tc/src/codegen/tcir.rs): how many were lowered, the lines of
    unlowered.txt, the traps ({address: functions}), the instructions tc left to the interpreter
    ({address: (kind, mnemonic)}), the instructions 64-bit code ends at ({address: mnemonic}), the
    addresses of rewritten code, and the cpuid the code calls."""
    lists = []
    for name in ("lowered.txt", "unlowered.txt"):
        if not (ir / name).is_file():
            fail(f"{ir / name} is missing: not a finished IR translation")
        text = (ir / name).read_text()
        lists.append([x for x in text.splitlines() if x.strip() and not x.startswith("#")])
    traps = collections.defaultdict(list)
    rewritten = set()
    cpuids = collections.Counter()
    files = {f.stem.removeprefix("t_"): f for f in sorted(ir.glob("t_*.ll"))}
    listed = {x.split()[0] for x in lists[0]}
    if listed != set(files):
        gone, more = sorted(listed - set(files)), sorted(set(files) - listed)
        fail(f"{ir}: {len(gone)} functions of lowered.txt have no .ll file{': ' + ' '.join(gone[:4]) if gone else ''}, "
             f"{len(more)} .ll files are not in it{': ' + ' '.join(more[:4]) if more else ''}")
    long = "64-bit" in (ir / "lowered.txt").read_text().partition("\n")[0]
    ends = {}
    if long:  # (tcir_long.rs)
        if not (ir / "gap_exits.txt").is_file():
            fail(f"{ir}/gap_exits.txt is missing: not a finished IR translation")
        for x in (ir / "gap_exits.txt").read_text().splitlines():
            if x.strip() and not x.startswith("#"):
                w = x.split()
                if len(w) != 3 or not re.fullmatch(r"[0-9a-f]+", w[1]):
                    fail(f"{ir}/gap_exits.txt: a line this script doesn't read: {x[:160]}")
                ends[int(w[1], 16)] = w[2]
    gaps = set(ends)
    for f in files.values():
        text = f.read_text()
        if long:
            entry = f.stem.removeprefix("t_")
            for code, at in found(LONG_TRAP_CALL, LONG_TRAP, text, f, "traps"):
                at = int(at) & 0xFFFFFFFF
                ends[at] = LONG_TRAPS.get(int(code) & 0xFFFFFFFF, "Trap")
                traps[at].append(entry)
            for at in {int(n) & 0xFFFFFFFF for n in RET.findall(text) if int(n) >> 32 == 9}:
                if at not in gaps:
                    fail(f"{f}: ends at {at:x}, which {ir}/gap_exits.txt doesn't list")
                traps[at].append(entry)
            if "@tcir_long_cpuid(" in text:
                cpuids["cpuid64"] += 1
            continue
        for (a,) in found(TRAP_CALL, TRAP, text, f, "traps"):
            traps[int(a) & 0xFFFFFFFF].append(f.stem.removeprefix("t_"))
        rewritten.update(int(a) & 0xFFFFFFFF for _, a in found(GUARD_EXIT, GUARD, text, f, "checks of rewritten code"))
        if CPUID_LL.search(text):
            cpuids["cpuid_sse2" if SSE2_LL.search(text) else "cpuid"] += 1
    # function address bytes what loop reach instruction (tcir_steps.rs; a 64-bit crate and one of an older tc have no such file)
    steps = {}
    if (ir / "steps.txt").is_file():
        for x in (ir / "steps.txt").read_text().splitlines():
            if x.strip() and not x.startswith("#"):
                w = x.split(None, 6)
                if len(w) != 7 or w[3] not in ("step", "forced", "no-sse", "no-cpu", "stops"):
                    fail(f"{ir}/steps.txt: a line this script doesn't read: {x[:160]}")
                steps[int(w[1], 16)] = (w[3], gap_mnemonic(w[6]))
    missed = sorted(set(steps) - set(traps))
    if missed:
        fail(f"{ir}/steps.txt: no trap in the IR for {len(missed)} of its instructions: " + " ".join(f"{a:x}" for a in missed[:4]))
    return len(lists[0]), lists[1], traps, steps, ends, rewritten, cpuids


def read_file(f):
    """The text of a file named on the command line."""
    try:
        return f.read_text()
    except OSError as e:
        fail(f"{f}: {e.strerror}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("generated", type=pathlib.Path)
    ap.add_argument("--builtins", type=pathlib.Path)
    ap.add_argument("--winapi", type=pathlib.Path,
                    default=pathlib.Path(__file__).resolve().parent / "win32/winapi/src")
    ap.add_argument("--ignore", type=pathlib.Path)
    args = ap.parse_args()
    ignore = set()
    if args.ignore:
        for line in read_file(args.ignore).splitlines():
            line = line.split("#")[0].strip()
            if line:
                ignore.add(int(line, 16))

    # A large module's code is in src/generated/part_*.rs, a small one's (and the tables) in
    # src/generated.rs.
    src = args.generated.resolve()
    src = src.parent if src.name == "generated" else src
    files = [f for f in (src / "generated.rs", *sorted(src.glob("generated/*.rs"))) if f.is_file()]
    if not files:
        fail(f"{args.generated}: no generated *.rs")
    sites = {}  # address: mnemonic
    cpuids = collections.Counter()
    rewritten = set()
    dos = False
    for f in files:
        text = f.read_text(errors="replace")
        # tc's start for a flat DOS program: CS 0x170, or 0x177 since 0cd93ea07 (ring 3).
        dos = dos or re.search(r"regs\.cs = 0x17[07];", text) is not None
        for c in re.findall(r"ctx\.(cpuid(?:_sse2|64)?)\(\)", text):
            cpuids[c] += 1
        for a, what in found(GAP_CALL, GAP, text, f, "translation gaps"):
            if what.startswith("smc: "):
                rewritten.add(int(a, 16))
            else:
                sites[int(a, 16)] = gap_mnemonic(what)
    crate = src.parent
    lowered, steps = None, {}
    if (crate / "ir").is_dir():
        lowered, unlowered, traps, steps, ends, ir_rewritten, ir_cpuids = read_ir(crate / "ir")
        rewritten |= ir_rewritten
        cpuids += ir_cpuids
        data = [(int(f.stem, 16), f.read_bytes()) for f in crate.glob("data/*.raw")
                if re.fullmatch(r"[0-9a-f]+", f.stem)] if traps else []
        stepped = {at for at, (kind, _) in steps.items() if kind in ("step", "forced")}
        sites |= ends
        for at in set(traps) - stepped - set(ends):  # (those the interpreter runs, and goes on)
            sites[at] = trap_mnemonic(data, {a: m for a, (_, m) in steps.items()}, at)

    if cpuids["cpuid_sse2"] or cpuids["cpuid64"]:
        cpu, gated = "SSE2 (cpuid_sse2/cpuid64)", beyond_sse2
    elif cpuids["cpuid"]:
        cpu, gated = "FPU, TSC, MMX (cpuid)", lambda m: beyond_sse2(m) or sse_sse2_p6(m)
    else:
        cpu, gated = "none: the program never calls cpuid", lambda m: False
    ops, ungated = collections.Counter(), collections.Counter()
    fresh = set()  # the instructions this translation's tc knows and doesn't lower in some form
    where = collections.defaultdict(list)
    ignored, no_sse = collections.Counter(), collections.Counter()
    for at, m in sorted(sites.items()):
        if at in ignore:
            ignored[m] += 1
            continue
        ops[m] += 1
        # (tc's list says which instructions the cpuid it wrote doesn't report, whatever their names.)
        kind = steps.get(at, ("",))[0]
        if kind == "no-sse" and cpuids.total():
            # Its cpuid says no SSE, but nothing shows that this code asks: a C runtime's call is a cpuid too.
            no_sse[m] += 1
            continue
        if gated(m) or (kind == "no-cpu" and cpuids.total()):
            continue
        ungated[m] += 1
        where[m].append(f"{at:08x}")
        if kind in ("stops", "no-cpu"):
            fresh.add(m)
    codegen = pathlib.Path(__file__).resolve().parent / "tc/src/codegen"
    tc_src = " ".join(f.read_text(errors="replace") for f in codegen.glob("*.rs")
                      if not f.name.startswith("tests"))
    # tc translates some names only in a flat DOS program, whose module starts on DOS/4GW's selectors:
    # tc_supported_dos's, and the word port strings (string.rs). A real-mode program's never get the note.
    only_dos = "" if dos else "|dos"
    tc_src = re.sub(rf"\bfn tc_supported_(?:real{only_dos})\b.*?\n\}}", "", tc_src, flags=re.S)
    if not dos:
        tc_src = re.sub(r"\b(?:Insw|Outsw)\b", "", tc_src)
    # (tc names the traps to leave them alone.)
    stale = {m for m in ungated if m not in fresh and m not in TRAPS.values() and m not in ("Ud2", "Trap") and re.search(rf"\b{m}\b", tc_src)}
    print(f"1. instructions tc leaves untranslated: {sum(ops.values())} sites, {len(ops)} kinds; "
          f"cpu reported: {cpu}")
    print("   gated:", " ".join(f"{m}({n})" for m, n in (ops - ungated - no_sse).most_common())
          or "none")
    if ignored:
        print(f"   ignored ({args.ignore}):", " ".join(f"{m}({n})" for m, n in ignored.most_common()))
    if no_sse:
        print(f"   SSE in a build without --sse, reached unless the program asks cpuid first: {no_sse.total()} sites:",
              " ".join(f"{m}({n})" for m, n in no_sse.most_common()))
    print("   UNGATED (reachable on the reported CPU):" + ("" if ungated else " none"))
    for m, n in sorted(ungated.items(), key=lambda kv: -kv[1]):
        more = " ..." if n > 6 else ""
        note = "  STALE: tc translates it now, retranslate" if m in stale else ""
        print(f"     {m:12} {n:4}  at {' '.join(where[m][:6])}{more}{note}")

    if rewritten:
        print(f"   rewritten code the interpreter runs (self-modified): {len(rewritten)} sites")
    if lowered is not None:
        if stepped:
            print(f"   run by the interpreter, which goes on after them: {len(stepped)} sites (ir/steps.txt)")
        trapping = {e for es in traps.values() for e in es}
        print(f"   IR mode: {lowered} functions lowered to IR, {len(trapping)} with a trap: "
              + (" ".join(sorted(trapping)[:12]) or "none") + (" ..." if len(trapping) > 12 else ""))
        print(f"   IR mode: {len(unlowered)} functions left as Rust text (entry, why, at, mnemonic)"
              + (":" if unlowered else ""))
        for line in unlowered:
            print(f"     {line}")

    if args.builtins:
        b = read_file(args.builtins)
        stubs = sorted(set(re.findall(r"stubs::([a-z0-9_]+?)__([A-Za-z0-9_]+) as", b)))
        by_dll = collections.Counter(d for d, _ in stubs)
        print(f"2. imports bound to panicking stubs: {len(stubs)}",
              " ".join(f"{d}({n})" for d, n in by_dll.most_common()))
        for d, fn in stubs:
            if d != "opengl32":  # legacy GL 1.x: imported by the table, rarely called
                print(f"     {d}!{fn}")

        pairs = set(re.findall(
            r"winapi::([a-z0-9_]+)(?:::[a-z0-9_]+)*::([A-Za-z0-9_]+)_(?:stdcall|cdecl) as", b))
        hits = []
        roots = [pathlib.Path(r) for r in winapi_roots.roots(args.winapi)]
        if not any(True for _ in args.winapi.glob("*.rs")):
            fail(f"--winapi {args.winapi}: no Rust source there")
        for root, f in ((r, f) for r in roots for f in sorted(r.rglob("*.rs"))):
            mod = f.relative_to(root).parts[0].removesuffix(".rs")
            src = f.read_text(errors="replace")
            for m in re.finditer(r'#\[win32_derive::dllexport[^\]]*\]\s*\n\s*pub (?:unsafe )?'
                                 r'(?:extern "C" )?fn ([A-Za-z0-9_]+)\b', src):
                if (mod, m[1]) not in pairs:
                    continue
                nxt = src.find("#[win32_derive::dllexport", m.end())
                body = "\n".join(l.split("//")[0]
                                 for l in src[m.end():nxt if nxt > 0 else None].splitlines())
                kind = [t for t in ("todo!(", "unimplemented!(", "panic!(") if t in body]
                if kind:
                    line = src[:m.start()].count("\n") + 2
                    hits.append(f"     {f.relative_to(root.parent.parent.parent)}:{line} {m[1]} ({kind[0][:-2]})")
        print(f"3. imported winapi functions that can panic: {len(hits)} of {len(pairs)}")
        print("\n".join(hits) or "     none")

    sys.exit(1 if ungated or no_sse else 0)


if __name__ == "__main__":
    main()
