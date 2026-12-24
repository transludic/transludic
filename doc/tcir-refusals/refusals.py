#!/usr/bin/env python3
"""refusals.py: the functions tc's analyses refuse or guess about, by analysis and reason.

  refusals.py --tc TC --work DIR [--facts-tc TC2] [--sets a,b] [--list N] [--functions FILE] [--save]
  refusals.py --tc TC --work DIR --x87-guesses [--sets a,b]
  refusals.py --facts-tc TC2 --work DIR --bless-facts EXE
  refusals.py --replay

Translates each program with TC_IR=all and TC_DATAFLOW_STATS=1 (nothing is compiled or run), reads the
refused.tsv tc writes (tc/src/codegen/refused.rs) and prints one line per analysis and reason: the
functions, their instructions, their share of the profiled programs' samples, and the test cases that
have the reason (cases.tsv beside this file, which tc's test refused_functions_run_as_on_the_cpu checks). A reason without a
case says NO CASE, and the exit status is 1 if there is one.

  sets        cal (the calibration programs), halo, ut99 (deusex-web tools/ir_diff.py's modules)
  --facts-tc  a tc that writes the calling convention facts (TC_IR_FACTS, issue 2972); default: --tc
  --no-facts  leave those out: no lines for "calling convention" and "return flags"
  --save      write the table to table.tsv beside this file too, with the date and the tcs' commits
  --functions every row: set, program, function, analysis, reason, address, instructions, share, calls
  --x87-guesses  instead, the calls whose x87 result tc guesses and what else is known says it guesses
              wrong (x87calls.tsv): the callee's own code, a mangled import's result type, or the
              caller's own stack, which the guess leaves uneven or below what it started with; `accepted`
              where the caller has a static x87 plan all the same
  --bless-facts  write the cases' own calling convention rows into cases.tsv: EXE is the cases as one program
              (tc's test refused_functions_run_as_on_the_cpu writes it with TC_REFUSED_PE=EXE)
  --replay    replay the recorded inputs of real functions listed in ~/claude-work/ir-perf/refused-replay.txt:
              lines of `name <tab> directory <tab> command`. The code is other people's, so the list and
              everything it names stay outside git.

A share is the samples (perf report of the IR build) in the function's own code, as a percentage of all
samples in translated code, averaged over the profiled programs; a function inlined in its caller counts
there. Calls are a call profile's exact counts. Neither is a timing.
"""
import argparse
import collections
import datetime
import os
import re
import shutil
import subprocess
import sys

HOME = os.path.expanduser("~/claude-work")
HERE = os.path.dirname(os.path.abspath(__file__))
# The calibration programs, by name: other folders beside these hold programs nobody may look at.
CAL = {
    "bench-strings": "agrep anagram bc gawk lemon p2c spiff sqlite3 treecc trie",
    "bench-cats": "bullet health jpeg lencod nbench obsequi rijndael timberwolf",
    "bench-hard": "asmtok chunks fclip globm mmxsprite orrery rgbcode spiff vents vexpr",
}
# As tools/ir_diff.py GAMES.
GAMES = {
    "halo": ("halo/halo.layout", ["halo.exe"]),
    "ut99": ("ut99/ut.layout", ["Core.dll", "Engine.dll", "Render.dll", "SoftDrv.dll", "Fire.dll", "Galaxy.dll"]),
}
OPTIONS = ["--scan-memory", "--functions", "--no-rustfmt", "--sse", "--scan-immediates"]
PROFILES = f"{HOME}/ir-perf/runtime-work/prof"
CALLS = f"{HOME}/deusex-web-wt/perf-facts/scratch/cp"
REPLAY = f"{HOME}/ir-perf/refused-replay.txt"
SYM = re.compile(r"^(?:t|tg|tgp|tcc|tcic|tcipa)_([0-9a-f]+)(?:_[a-z0-9]+)*$|::f_([0-9a-f]+)$")
# The facts' variant that is the rule for shipped code, and their reasons in words.
FACTS = "strict+ptr"
FACTS_ROWS = ("calling convention", "return flags")
WORDS = {
    "from-memory": "saved register or ESP read back from memory that may have changed",
    "from-state": "value from the CPU state",
    "computed": "value computed",
    "and-esp": "ESP aligned",
    "esp-dynamic": "ESP moved by a value (alloca)",
    "edges-disagree": "paths disagree",
    "divide-error": "division that may fault",
    "indirect-call": "call through a pointer",
    "call-not-lowered": "callee isn't lowered",
    "callee-cleanup": "callee's own cleanup unknown",
    "callee-writes": "callee changes it",
    "written": "register changed",
    "dispatch-entry": "entered in the middle",
    "split": "split function",
    "indirect-jump": "computed jump",
    "tail-not-lowered": "tail jump to code that isn't lowered",
    "call-no-continuation": "call that doesn't come back",
    "returns-disagree": "returns pop different amounts",
    "ret-elsewhere": "returns to another address",
    "recursion": "recursion",
    "not-tc": "exit to the interpreter",
    "returned": "leaves the caller's",
    "read": "reads the caller's",
    "callee-flags": "a callee does",
    "side-exit": "the caller's, where it may fault",
}
# The C library's functions that return a float and that builtin_fpu_effect (tc codegen/func.rs) doesn't
# name (C99 7.12, 7.20.1; Microsoft's own).
FLOATS = set("""sinh cosh tanh hypot difftime _atold strtold _copysign _chgsign _scalb _logb _nextafter _cabs _j0
    _j1 _jn _y0 _y1 _yn""".split())


def programs(sets, root):
    """(set, name, exe, layout, profile) of each module to translate."""
    out = []
    for s in sets:
        if s == "cal":
            for folder, names in CAL.items():
                for n in names.split():
                    d = f"{HOME}/{folder}/tr-ir/{n}"
                    # spiff is in two folders; the profile is of the one in bench-strings.
                    hard = folder == "bench-hard"
                    out.append((s, f"{n}-hard" if hard else n, f"{d}/{n}.exe", f"{d}/{n}.layout", None if hard else n))
        else:
            layout, modules = GAMES[s]
            layout = os.path.join(root, layout)
            words = [line.split("#", 1)[0].split() for line in open(layout)]
            files = [w[0] for w in words if len(w) == 2]
            for m in modules:
                path = next(f for f in files if os.path.basename(f).lower() == m.lower())
                out.append((s, m, os.path.join(os.path.dirname(layout), path), layout, None))
    return out


def translate(tc, work, prog, facts):
    """Translate one module, keeping only the reports: a large one's IR is over 1 GB."""
    s, name, exe, layout, _ = prog
    out = os.path.join(work, s, name)
    done = os.path.join(out, "refusals.done")
    stamp = " ".join(str(os.path.getmtime(f)) for f in (tc, exe, layout) if f) + f" {facts}"
    if not (os.path.exists(done) and open(done).read() == stamp):
        env = {k: v for k, v in os.environ.items() if not k.startswith("TC_")}
        env |= {"TC_IR": "all", "TC_DATAFLOW_STATS": "1"}
        if facts:
            env["TC_IR_FACTS"] = "1"
        shutil.rmtree(out, ignore_errors=True)
        os.makedirs(out)
        with open(out + ".log", "w") as log:
            cmd = [tc, "--exe", exe, *(["--layout", layout] if layout else []), "--out", f"{s}/{name}", *OPTIONS]
            if subprocess.run(cmd, cwd=work, env=env, stdout=log, stderr=log).returncode:
                sys.exit(f"tc failed on {name}: {out}.log")
        for e in os.scandir(out):
            if e.is_dir() and e.name != "facts":
                shutil.rmtree(e.path)
        with open(done, "w") as f:
            f.write(stamp)
    return out


def shares(profile, whole):
    """Percent of the translated code's samples, by whole function."""
    path = f"{PROFILES}/{profile}/report.txt"
    if not profile or not os.path.exists(path):
        return None
    w = collections.Counter()
    for line in open(path):
        if not line.startswith("#") and "%" in line and (m := SYM.search(line.split()[-1])):
            pc = int(m.group(1) or m.group(2), 16)
            w[whole.get(pc, pc)] += float(line.split()[0].rstrip("%"))
    total = sum(w.values())
    return {pc: 100 * n / total for pc, n in w.items()} if total else None


def calls(profile, whole):
    path = f"{CALLS}/{profile}/calls.txt"
    if not profile or not os.path.exists(path):
        return {}
    n = collections.Counter()
    for line in open(path):
        _, _, target, count = line.split()
        n[whole.get(int(target, 16), int(target, 16))] += int(count)
    return n


def facts(out):
    """(function, analysis, reason, None) from the calling convention facts."""
    path = os.path.join(out, "facts", "funcs.tsv")
    if not os.path.exists(path):
        sys.exit(f"{path}: not written: a tc with calling convention facts is needed (--facts-tc), or --no-facts")
    any_row = False
    with open(path) as f:
        head = f.readline().rstrip("\n").split("\t")
        for line in f:
            r = dict(zip(head, line.rstrip("\n").split("\t")))
            if r["variant"] != FACTS:
                continue
            any_row = True
            pc = int(r["pc"], 16)
            if r["cleanup"] == "?":
                yield pc, "calling convention", WORDS.get(r["root"], r["root"])
            if (r.get("flags_why") or "-") != "-":
                yield pc, "return flags", WORDS.get(r["flags_why"], r["flags_why"])
    if not any_row:
        sys.exit(f"{path}: no rows of the variant {FACTS}")


def read(prog, out, facts_out):
    funcs, whole, rows = {}, {}, []
    for line in open(os.path.join(out, "refused.tsv")):
        c = line.rstrip("\n").split("\t")
        if c[0] == "func":
            pc, of = int(c[1], 16), int(c[5], 16)
            whole[pc] = of
            funcs[of] = funcs.get(of, 0) + int(c[2])
        else:
            rows.append((int(c[1], 16), c[2], c[3], c[4]))
    if facts_out:
        rows += [(pc, a, why, "-") for pc, a, why in facts(facts_out)]
    rows = [(whole.get(pc, pc), a, why, at) for pc, a, why, at in rows]
    return funcs, dict.fromkeys(rows), shares(prog[4], whole), calls(prog[4], whole)


def bless(a):
    """The calling convention rows of cases.tsv, from the cases' own exe."""
    exe = os.path.realpath(a.bless_facts)
    of = {}
    for line in open(exe + ".tsv"):
        pc, name = line.split()
        of[int(pc, 16)] = name.split("/")
    out = translate(os.path.realpath(a.facts_tc), a.work, ("own", "cases", exe, None, None), True)
    path = os.path.join(HERE, "cases.tsv")
    old = open(path).read().splitlines()
    keep = [line for line in old if line.startswith("#") or line.split("\t")[2] not in FACTS_ROWS]
    head = [line for line in keep if line.startswith("#")]
    rows = {tuple(line.split("\t")) for line in keep if not line.startswith("#")}
    rows |= {(*of[pc], analysis, why) for pc, analysis, why in facts(out) if pc in of}
    with open(path, "w") as f:
        f.writelines(line + "\n" for line in head + ["\t".join(r) for r in sorted(rows)])


def import_float(name):
    """Whether an import returns a float: by its mangled name, or known. None: not known."""
    name = re.sub(r"_(stdcall|win64)$", "", name.split("::", 1)[-1])
    # Microsoft's mangling: the type after the calling convention's letter: a function not in a class
    # (Y A), a static member (S A, C, K) or a member (its const letter first); M float, N double, O long double.
    m = re.match(r"\?.*?@@(?:Y|[CKS]|[A-V][A-D])[A-J](\?[AB])?(.)", name)
    if m:
        return not m.group(1) and m.group(2) in "MNO"
    return True if name in FLOATS else None


def guesses(a):
    """--x87-guesses."""
    total, wrong = collections.Counter(), collections.Counter()
    names = collections.defaultdict(collections.Counter)
    for prog in programs(a.sets.split(","), a.root):
        out = translate(a.tc, a.work, prog, False)
        net, sites = {}, []
        with open(os.path.join(out, "refused.tsv")) as rows:
            refused = {c[1] for c in (r.split("\t") for r in rows) if c[0] == "why" and c[2] == "x87 depth"}
        plan = lambda f: "refused" if f in refused else "accepted"
        for line in open(os.path.join(out, "x87calls.tsv")):
            c = line.rstrip("\n").split("\t")
            if c[0] == "net":
                net[c[1]] = c[2:]
            else:
                sites.append(c[1:])
        for f, at, callee, taken, how in sites:
            if how != "guess":
                continue
            kind = "pointer" if callee == "-" else "code" if callee in net else "import"
            total[kind] += 1
            taken = int(taken)
            says = None
            if callee in net:
                effect, firm, uneven = net[callee]
                if firm == "firm" and uneven == "-" and effect != "?" and int(effect) != taken:
                    says = f"the callee's own effect is {effect}"
            elif kind == "import":
                names[callee][taken] += 1
                known = import_float(callee)
                if known is not None and known != taken:
                    says = f"{callee} returns {'a' if known else 'no'} float"
            if says:
                wrong[kind] += 1
                print(f"{prog[1]}\t{f}\t{at}\t{callee}\ttaken as {'a float' if taken else 'none'}\t{says}\t{plan(f)}")
        # Callers with a guess in them whose own stack doesn't come out: below zero, or uneven.
        with_guess = {f for f, _, _, _, how in sites if how == "guess"}
        for f, (effect, _, uneven) in net.items():
            if f in with_guess and (uneven != "-" or effect not in ("?", "0", "1")):
                wrong["caller"] += 1
                print(f"{prog[1]}\t{f}\t{uneven}\t-\tcaller\tits effect is {effect}, uneven at {uneven}\t{plan(f)}")
    print("guesses: " + ", ".join(f"{k} {total[k]}" for k in total))
    print("suspect: " + ", ".join(f"{k} {wrong[k]}" for k in wrong))
    for n, c in sorted(names.items()):
        if c[1]:
            print(f"import taken as a float {c[1]} times, as none {c[0]}: {n}")


def commit(tc):
    """The commit a tc was built in, as far as its checkout tells."""
    git = ["git", "-C", os.path.dirname(tc)]
    out = [subprocess.run([*git, *c], capture_output=True, text=True).stdout.strip()
           for c in (["rev-parse", "--short=9", "HEAD"], ["status", "--porcelain", "-uno"])]
    return out[0] + ("+" if out[1] else "")


def replay():
    if not os.path.exists(REPLAY):
        sys.exit(f"{REPLAY}: no such file (it isn't in git)")
    bad = 0
    for line in open(REPLAY):
        line = line.rstrip("\n")
        if line.startswith("#") or not line:
            continue
        name, folder, command = line.split("\t")
        r = subprocess.run(command, shell=True, cwd=os.path.expanduser(folder), stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, text=True)
        bad += r.returncode != 0
        print(f"{'ok  ' if r.returncode == 0 else 'FAIL'} {name}: {(r.stdout.strip().splitlines() or ['no output'])[-1]}")
    return bad


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--tc")
    p.add_argument("--facts-tc")
    p.add_argument("--no-facts", action="store_true")
    p.add_argument("--work")
    p.add_argument("--sets", default="cal,halo,ut99")
    p.add_argument("--root", default=f"{HOME}/deusex-web", help="deusex-web checkout with the games")
    p.add_argument("--list", type=int, default=0, metavar="N", help="and each reason's N largest functions")
    p.add_argument("--functions", metavar="FILE")
    p.add_argument("--save", action="store_true")
    p.add_argument("--x87-guesses", action="store_true")
    p.add_argument("--bless-facts", metavar="EXE")
    p.add_argument("--replay", action="store_true")
    a = p.parse_args()
    if a.replay:
        sys.exit(replay() != 0)
    if a.bless_facts:
        a.work = os.path.realpath(a.work)
        return bless(a)
    if not a.tc or not a.work:
        p.error("--tc and --work are needed")
    a.tc = os.path.realpath(a.tc)
    a.work = os.path.realpath(a.work)
    if a.x87_guesses:
        return guesses(a)
    a.facts_tc = os.path.realpath(a.facts_tc or a.tc)

    cases = collections.defaultdict(list)
    path = os.path.join(HERE, "cases.tsv")
    for line in open(path) if os.path.exists(path) else []:
        if not line.startswith("#"):
            case, _, analysis, reason = line.rstrip("\n").split("\t")
            if case not in cases[analysis, reason]:
                cases[analysis, reason].append(case)

    sets = a.sets.split(",")
    count = collections.defaultdict(collections.Counter)  # (analysis, reason) -> set -> functions
    size, share, best = collections.Counter(), collections.Counter(), collections.defaultdict(list)
    total, profiled, listing = collections.Counter(), 0, []
    for prog in programs(sets, a.root):
        out = translate(a.tc, a.work, prog, False)
        facts_out = None if a.no_facts else translate(a.facts_tc, a.work + "-facts", prog, True)
        funcs, rows, w, n = read(prog, out, facts_out)
        total[prog[0]] += len(funcs)
        profiled += w is not None
        seen = set()
        for pc, analysis, why, at in rows:
            key = analysis, why
            instrs = funcs.get(pc, 0)
            pct = (w or {}).get(pc, 0.0)
            listing.append((*prog[:2], f"{pc:x}", analysis, why, at, instrs, f"{pct:.2f}", n.get(pc, "-")))
            if (key, pc) not in seen:
                seen.add((key, pc))
                count[key][prog[0]] += 1
                size[key] += instrs
                share[key] += pct
                best[key].append((pct, instrs, f"{prog[1]}:{pc:x}"))
    if a.functions:
        with open(a.functions, "w") as f:
            f.write("set\tprogram\tfunction\tanalysis\treason\tat\tinstructions\tshare\tcalls\n")
            f.writelines("\t".join(map(str, r)) + "\n" for r in listing)

    table = []

    def say(line):
        print(line)
        table.append(line + "\n")

    say("functions: " + ", ".join(f"{s} {total[s]}" for s in sets) + f"; {profiled} programs with a profile")
    say("\t".join(["analysis", "reason", *sets, "instructions", "share%", "cases"]))
    missing = 0
    order = {k: i for i, k in enumerate(dict.fromkeys(k[0] for k in sorted(count)))}
    for key in sorted(count, key=lambda k: (order[k[0]], -sum(count[k].values()))):
        have = cases.get(key)
        missing += not have
        say("\t".join([*key, *(str(count[key][s]) for s in sets), str(size[key]),
                         f"{share[key] / profiled:.1f}" if profiled else "-", ",".join(have) if have else "NO CASE"]))
        for pct, instrs, name in sorted(best[key], reverse=True)[: a.list]:
            print(f"\t  {name}\t{instrs} instructions\t{pct:.2f}%")
    # A case whose reason no program has any more is no failure; it says the analysis got better.
    for key in sorted(set(cases) - set(count)):
        say(f"case only: {key[0]}: {key[1]} ({','.join(cases[key])})")
    if missing:
        say(f"{missing} reasons have no case")
    if a.save:
        by = f"tc {commit(a.tc)}" + (", no facts" if a.no_facts else f", facts by tc {commit(a.facts_tc)}")
        with open(os.path.join(HERE, "table.tsv"), "w") as f:
            f.write(f"# refusals.py --save, {datetime.date.today()}: {by}. What the columns are: refusals.py.\n")
            f.writelines(table)
    sys.exit(missing != 0)


if __name__ == "__main__":
    main()
