#!/usr/bin/env python3
"""census.py: the tables of doc/tcir-facts.md, from tc's TC_IR_FACTS dumps (deusex-web issue 2972).

  census.py MANIFEST [--details DIR] [--only NAME,...]

MANIFEST: one program per line, `name facts-dir [calls.txt [report.txt]]` (`-` for a file there isn't):
  facts-dir   <outdir>/facts of an IR-mode translation with TC_IR_FACTS=1
              (funcs, sites, partfuncs, rustcalls, regflow .tsv)
  calls.txt   the Rust-mode build's call profile (TC_CALL_PROFILE=1 at translation, THESEUS_CALL_PROFILE at run
              time): `kind site target count` in hex, kind 0 indirect call, 1 indirect jump, 2 direct call
  report.txt  `perf report` of the IR build by symbol (instruction samples): `pct% binary [.] symbol`

Counts are static unless a column says "executed" (the call profile's exact counts) or "weighted" (a function's
static count times its share of the samples). Nothing here is a timing.
"""
import argparse
import collections
import csv
import os
import re
import statistics

SAVED = 1 << 3 | 1 << 4 | 1 << 5 | 1 << 7  # ebx esi edi ebp, block-parameter order
ARITH = 1 | 1 << 2 | 1 << 6 | 1 << 7 | 1 << 11  # CF PF ZF SF OF
FLAG_NAMES = {0: "CF", 2: "PF", 6: "ZF", 7: "SF", 10: "DF", 11: "OF"}
REGS = ["eax", "ecx", "edx", "ebx", "esi", "edi", "esp", "ebp"]
HOT = 90.0  # hot functions: the fewest that hold this share of the translated-code samples
SYM = re.compile(r"^(?:t|tg|tgp|tcc|tcic|tcipa)_([0-9a-f]+)(?:_[a-z0-9]+)*$|::f_([0-9a-f]+)$")


def rows(path):
    with open(path, newline="") as f:
        return list(csv.DictReader(f, delimiter="\t", quoting=csv.QUOTE_NONE))


def regs(mask):
    return "+".join(r for k, r in enumerate(REGS) if mask >> k & 1) or "none"


def flagset(mask):
    return "+".join(n for b, n in FLAG_NAMES.items() if mask >> b & 1) or "none"


def pct(a, b):
    return 100.0 * a / b if b else None


def fmt(x):
    return "-" if x is None else f"{x:.1f}"


class Prog:
    def __init__(self, name, facts, calls, report):
        self.name = name
        self.funcs = collections.defaultdict(dict)  # variant -> pc -> row
        for r in rows(os.path.join(facts, "funcs.tsv")):
            self.funcs[r["variant"]][int(r["pc"], 16)] = r
        self.sites = collections.defaultdict(list)  # variant -> rows
        for r in rows(os.path.join(facts, "sites.tsv")):
            r["caller"] = int(r["caller"], 16)
            r["at"] = int(r["at"], 16)
            r["target"] = None if r["target"] == "-" else int(r["target"], 16)
            r["after"] = [int(r[k], 16) for k in ("after_read", "after_side", "after_pass")]
            r["windows"] = None if r["windows"] == "-" else r["windows"]
            r["callee"] = None if r["callee"] == "-" else int(r["callee"], 16)
            self.sites[r["variant"]].append(r)
        self.live = collections.defaultdict(dict)  # variant -> pc -> row
        if os.path.exists(os.path.join(facts, "live.tsv")):
            for r in rows(os.path.join(facts, "live.tsv")):
                self.live[r["variant"]][int(r["pc"], 16)] = r
        self.x87 = {}
        if os.path.exists(os.path.join(facts, "x87.tsv")):
            self.x87 = {int(r["pc"], 16): r for r in rows(os.path.join(facts, "x87.tsv"))}
        self.x87plan = {}
        if os.path.exists(os.path.join(facts, "x87plan.tsv")):
            self.x87plan = {int(r["pc"], 16): r for r in rows(os.path.join(facts, "x87plan.tsv"))}
        self.unset = None
        if os.path.exists(os.path.join(facts, "unset.tsv")):
            self.unset = list(rows(os.path.join(facts, "unset.tsv")))
        self.module = {r["variant"]: r for r in rows(os.path.join(facts, "module.tsv"))}
        self.rule = {int(r["pc"], 16): r for r in rows(os.path.join(facts, "flags.tsv"))}
        self.part = {int(r["entry"], 16): r for r in rows(os.path.join(facts, "partfuncs.tsv"))}
        self.rustcalls = [
            (
                int(r["caller"], 16),
                int(r["at"], 16),
                r["kind"],
                None if r["target"] == "-" else int(r["target"], 16),
                None if r["windows"] == "-" else r["windows"],
            )
            for r in rows(os.path.join(facts, "rustcalls.tsv"))
        ]
        self.regflow = collections.defaultdict(dict)  # shipped / no-guess -> pc -> (cleanup, changes)
        for r in rows(os.path.join(facts, "regflow.tsv")):
            if r["entry"] != "-":
                cleanup = None if r["cleanup"] == "?" else int(r["cleanup"])
                self.regflow[r["guess"]][int(r["entry"], 16)] = (cleanup, int(r["changes"], 16))
        self.calls = []  # (kind, site, target, count)
        if calls != "-":
            with open(calls) as f:
                for line in f:
                    k, s, t, n = line.split()
                    self.calls.append((int(k), int(s, 16), int(t, 16), int(n)))
        self.direct = [(s, t, n) for k, s, t, n in self.calls if k == 2]
        self.weight = collections.Counter()  # whole function -> percent of all samples
        if report != "-":
            with open(report) as f:
                for line in f:
                    if line.startswith("#") or "%" not in line:
                        continue
                    m = SYM.search(line.split()[-1])
                    if m:
                        pc = int(m.group(1) or m.group(2), 16)
                        self.weight[self.whole(pc)] += float(line.split()[0].rstrip("%"))
        total, acc, self.hot = sum(self.weight.values()), 0.0, []
        for pc, w in self.weight.most_common():
            if acc >= total * HOT / 100:
                break
            self.hot.append(pc)
            acc += w
        self.idx = {}
        for r in self.sites["private"]:
            self.idx.setdefault(r["at"], []).append(r)

    def whole(self, pc):
        r = self.part.get(pc)
        return int(r["func"], 16) if r else pc

    def callee(self, variant, target, need_kept):
        """(ok, reason): whether a call to `target` has a known cleanup (and, with need_kept, ebx esi edi ebp
        kept), else the first reason."""
        r = self.funcs[variant].get(target)
        if r is None:
            p = self.part.get(target)
            if p is None:
                return False, "target is no function entry"
            return False, "target not lowered: " + p["status"]
        if r["split"] == "1":
            return False, "split function"
        if r["cleanup"] == "noreturn":
            return True, "doesn't return"
        if r["cleanup"] == "?":
            return False, r["root"]
        if need_kept and int(r["kept"], 16) & SAVED != SAVED:
            return False, r["root"]
        return True, ""


# ---- 1. Flags

def site_kind(p, r):
    """Whose flags a call's continuation gets."""
    if r["windows"]:
        return "windows"
    if r["target"] is None:
        return "indirect"
    return "direct" if r["callee"] is not None else "direct, not lowered"


# The rule for flags (tc's `FlagFacts`), and what else was counted beside it. Under every one of them a
# breakpoint's context (`int3`) is no reader of flags.
RULE = "strict+ptr"
FLAG_VARIANTS = (
    (
        RULE,
        "the rule",
        "strict frame; a callee reached through a pointer is a function whose address is in the image (or "
        "exported), with its own facts, and any other reads the direction flag only (a Windows function, a "
        "function that wasn't lowered, another image's); a jump through a pointer with esp at the entry esp (a "
        "virtual thunk's `jmp [eax+0x30]`) goes to such a callee as a call does",
    ),
    ("strict", "pointer callees unknown", "a callee reached through a pointer may read every flag it gets"),
    (
        "private+ptr-fault",
        "the rule, no fault view",
        "as the rule (private frame), and the flags a divide error's handler is shown don't count",
    ),
    (
        "strict+ptr-tail",
        "the rule, pointer jumps read all",
        "as the rule, but every jump through a pointer reads every flag",
    ),
)
TWIN = {RULE: "private+ptr", "strict": "private"}


def flags(p, details, variant=RULE):
    out = {}
    F = p.funcs[variant]
    S = [r for r in p.sites[variant] if r["kind"] == "call"]
    m = p.module[variant]
    out["pointer callee: reads"] = flagset(int(m["pointer_read"], 16))
    out["pointer callee: shows"] = flagset(int(m["pointer_side"], 16))
    out["pointer callee: returns"] = flagset(int(m["pointer_pass"], 16))
    out["functions a pointer may reach"] = int(m["open"])
    out["of them not lowered"] = int(m["open_not_lowered"])
    out["functions with a block another has too"] = int(m["sharing"])
    out["functions with a ret that pops another word"] = sum(int(r["rets_elsewhere"]) > 0 for r in F.values())
    out["indirect continuations read"] = flagset(int(m["indirect"], 16))
    # The frame mode shouldn't change the flags facts: count the functions where it does.
    other = p.funcs[TWIN[variant]] if variant in TWIN else {}
    cols = ("flags_read", "flags_side", "flags_pass", "ret_flags", "ret_flags_ir")
    out["flags facts differ between strict and private"] = sum(
        any(r[c] != other[pc][c] for c in cols) for pc, r in F.items() if pc in other
    )
    executed = sum(n for _, _, n in p.direct)
    at = collections.Counter()  # executed calls by site, direct and indirect
    for k, s, t, n in p.calls:
        if k != 1:
            at[s] += n

    # The checks: the backward pass agrees with the forward one; where the front end found the flags dead
    # after a call, no reader is found.
    bad = [f"{pc:x}" for pc, r in F.items() if r["flags_check"] != "1" and r["flags_why"] not in ("recursion", "not-tc")]
    for r in S:
        live = (r["after"][0] | r["after"][1] | r["after"][2]) & ARITH
        if (r["flags_dead"] == "1" and live) or (r["flags_carry_only"] == "1" and live & ~1):
            bad.append(f"site {r['at']:x}")
    # tc's own table of the rule (`FlagFacts`) says what the census reads from the rule's rows.
    if variant == RULE:
        for pc, r in F.items():
            t = p.rule.get(pc)
            if (
                t is None
                or int(t["after_return"], 16) != int(r["ret_flags"], 16)
                or t["kills_incoming"] != r["kills_flags"]
                or t["returns_placed"] != r["returns_placed"]
            ):
                bad.append(f"flags.tsv {pc:x}")
    out["checks failed"] = bad

    # Call sites whose continuation reads the callee's flags (or leaves with them by a trap, a gap, a divide
    # error), before it overwrites them.
    for kind in ("direct", "direct, not lowered", "indirect", "windows"):
        here = [r for r in S if site_kind(p, r) == kind]
        reading = [r for r in here if (r["after"][0] | r["after"][1]) & ARITH]
        passing = [r for r in here if not (r["after"][0] | r["after"][1]) & ARITH and r["after"][2] & ARITH]
        out[f"sites: {kind}"] = len(here)
        out[f"sites: {kind}: continuation reads flags"] = len(reading)
        out[f"sites: {kind}: hands them to its own return"] = len(passing)
        out[f"sites: {kind}: no continuation"] = sum(r["cont"] == "-" for r in here)
        out[f"executed: {kind}"] = sum(at[r["at"]] for r in here)
        out[f"executed: {kind}: continuation reads flags"] = sum(at[r["at"]] for r in reading)
        out[f"readers: {kind}"] = reading
    out["rust-mode call sites (continuation not analysed)"] = sum(k == "call" and w is None for _, _, k, _, w in p.rustcalls)
    out["functions not lowered"] = sum(r["status"] != "ir" for r in p.part.values())

    # Functions that must leave flags at their returns.
    returns = collections.Counter()  # executed calls, direct and indirect, by target
    for k, s, t, n in p.calls:
        if k != 1:
            returns[t] += n
    total = sum(returns.values())
    lowered = sum(n for t, n in returns.items() if t in F)
    out["executed calls (direct and indirect)"] = total
    out["executed calls to lowered functions"] = pct(lowered, total)
    jumps = collections.defaultdict(set)  # jumper -> lowered functions it ends in
    for r in p.sites[variant]:
        if r["kind"] == "jump" and r["callee"] is not None and not r["windows"]:
            jumps[r["caller"]].add(r["callee"])
    with_ret = {pc for pc, r in F.items() if int(r["rets"]) > 0}
    out["functions"] = len(F)
    out["functions with a ret"] = len(with_ret)
    out["functions whose returns are placed"] = pct(sum(F[pc]["returns_placed"] == "1" for pc in with_ret), len(with_ret))
    out["executed returns in functions whose returns are placed"] = pct(
        sum(n for t, n in returns.items() if t in F and F[t]["returns_placed"] == "1"), lowered
    )
    for col, label in (("ret_flags", "all"), ("ret_flags_ir", "ir")):
        need = {pc: int(r[col], 16) & ARITH for pc, r in F.items()}
        # A function that leaves through a jump executes the target's return.
        eff = dict(need)
        changed = True
        while changed:
            changed = False
            for j, ts in jumps.items():
                more = eff[j]
                for t in ts:
                    more |= eff[t]
                if more != eff[j]:
                    eff[j] = more
                    changed = True
        out[f"need {label}"] = need
        out[f"functions that must leave flags ({label})"] = sum(need[pc] != 0 for pc in with_ret)
        out[f"functions that need none ({label})"] = pct(sum(need[pc] == 0 for pc in with_ret), len(with_ret))
        free = sum(n for t, n in returns.items() if t in F and not eff[t])
        out[f"executed returns that need none ({label})"] = pct(free, lowered)
        out[f"executed returns that need none ({label}), of all calls"] = pct(free, total)
        # Of them: in functions every `ret` of which is shown to pop the return address they were entered with
        # (esp known at each); in the others that is taken, not shown.
        shown = sum(n for t, n in returns.items() if t in F and not eff[t] and F[t]["returns_placed"] == "1")
        out[f"executed returns that need none ({label}), returns placed"] = pct(shown, lowered)
        why = collections.Counter()
        for t, n in returns.items():
            if t in F and eff[t]:
                w = F[t][col.replace("flags", "why")] if need[t] else "leaves through a jump to one that must"
                why[w] += n
        out[f"why needed ({label})"] = why
        out[f"eff {label}"] = eff
    # The per-site form: a call whose own continuation neither reads the callee's flags nor hands them to a
    # return of its function that needs them. A site in blocks two functions share counts for both.
    need = out["need all"]
    wants = collections.Counter()
    for r in S:
        wants[r["at"]] |= (r["after"][0] | r["after"][1] | r["after"][2] & int(F[r["caller"]]["ret_flags"], 16)) & ARITH
    quiet = unmatched = 0
    for k, s, t, n in p.calls:
        if k != 1 and t in F:
            if s not in wants:
                unmatched += n
            elif not wants[s]:
                quiet += n
    out["executed calls whose continuation drops the flags"] = pct(quiet, lowered)
    out["executed calls from sites the IR doesn't have"] = pct(unmatched, lowered)
    # The profile against the facts: no executed call may reach a function that needn't leave flags from a
    # site whose continuation wants them.
    eff = out["eff all"]
    out["executed calls that contradict the facts"] = sum(
        n for k, s, t, n in p.calls if k != 1 and t in F and wants.get(s, 0) & ~eff[t]
    )
    # The closed set against the profile: every function an executed call or jump through a pointer reached
    # has its address in the image or is exported.
    for kind, label in ((0, "calls"), (1, "jumps")):
        reached = collections.Counter()
        for k, s, t, n in p.calls:
            if k == kind:
                reached[t] += n
        inside = {t: n for t, n in reached.items() if t in p.part}
        closed = {t for t in inside if p.part[t]["in_image"] == "1" or F.get(t, {}).get("exported") == "1"}
        out[f"pointer {label}: targets"] = len(reached)
        out[f"pointer {label}: targets that are functions of the image"] = len(inside)
        out[f"pointer {label}: of them outside the closed set"] = len(inside) - len(closed)
        out[f"pointer {label}: executed, outside the closed set"] = sum(n for t, n in inside.items() if t not in closed)
        out[f"pointer {label}: executed, not a function entry of the image"] = sum(n for t, n in reached.items() if t not in p.part)
        out[f"pointer {label}: outside"] = sorted(f"{t:x}" for t in inside if t not in closed)

    # Kills incoming flags.
    kills = {pc for pc, r in F.items() if r["kills_flags"] == "1"}
    out["kill: functions"] = pct(len(kills), len(F))
    out["executed direct calls"] = executed
    out["kill: executed direct calls"] = pct(sum(n for s, t, n in p.direct if t in kills), executed)
    ind_calls = [(t, n) for k, s, t, n in p.calls if k == 0]
    n_ind = sum(n for _, n in ind_calls)
    out["executed indirect calls"] = n_ind
    out["kill: executed indirect calls"] = pct(sum(n for t, n in ind_calls if t in kills), n_ind)
    out["executed indirect calls to lowered functions"] = pct(sum(n for t, n in ind_calls if t in F), n_ind)
    fails = collections.Counter()
    for t, n in returns.items():
        if t in F and t not in kills:
            fails[F[t]["flags_root"]] += n
    out["kill: why not"] = fails
    if details:
        with open(os.path.join(details, f"{p.name}.{variant}.flags.tsv"), "w") as f:
            f.write(
                "function\texecuted_calls\trets\tmust_leave\twhy\tat\tmust_leave_ir\twhy_ir\tat_ir\tin_image\t"
                "kills_incoming\treads\tside\tpasses\twhy_not_killed\tin_function\n"
            )
            order = sorted(F, key=lambda t: (-returns[t], t))
            for t in order:
                r = F[t]
                f.write(
                    f"{t:x}\t{returns[t]}\t{r['rets']}\t{flagset(int(r['ret_flags'], 16))}\t{r['ret_why']}\t{r['ret_at']}\t"
                    f"{flagset(int(r['ret_flags_ir'], 16))}\t{r['ret_why_ir']}\t{r['ret_at_ir']}\t{r['in_image']}\t"
                    f"{r['kills_flags']}\t{flagset(int(r['flags_read'], 16))}\t{flagset(int(r['flags_side'], 16))}\t"
                    f"{flagset(int(r['flags_pass'], 16))}\t{r['flags_root']}\t{r['flags_root_at']}\n"
                )
        with open(os.path.join(details, f"{p.name}.{variant}.readers.tsv"), "w") as f:
            f.write("kind\tcaller\tsite\tcallee\tcontinues_at\treads\tside\thands_on\texecuted\n")
            for kind in ("direct", "direct, not lowered", "indirect", "windows"):
                for r in sorted(out[f"readers: {kind}"], key=lambda r: (-at[r["at"]], r["at"])):
                    callee = r["windows"] or ("-" if r["target"] is None else f"{r['target']:x}")
                    f.write(
                        f"{kind}\t{r['caller']:x}\t{r['at']:x}\t{callee}\t{r['cont']}\t{flagset(r['after'][0])}\t"
                        f"{flagset(r['after'][1])}\t{flagset(r['after'][2])}\t{at[r['at']]}\n"
                    )
    return out


# ---- 2. Cleanup, and the old package C shares

def cleanup(p, details):
    out = {}
    hot = set(p.hot)
    executed = sum(n for _, _, n in p.direct)
    out["executed direct calls"] = executed
    out["hot functions"] = len(hot)
    unmatched = collections.Counter()
    sites = 0
    for s, t, n in p.direct:
        here = p.idx.get(s, [])
        if any(r["kind"] == "call" and r["target"] == t for r in here):
            continue
        sites += 1
        if any(r["kind"] == "jump" for r in here):
            why = "the IR has a jump there"
        elif here:
            why = "the IR's call there has another target"
        elif t not in p.funcs["private"]:
            why = "no IR call there; target not lowered"
        else:
            why = "no IR call there"
        unmatched[why] += n
    out["executed sites"] = len(p.direct)
    out["executed sites without an IR call"] = sites
    out["executed calls there"] = pct(sum(unmatched.values()), executed)
    out["unmatched"] = unmatched
    for variant in ("strict", "private", "private+div", "private-table"):
        for need_kept, label in ((False, "cleanup"), (True, "contract")):
            here = [
                r
                for r in p.sites[variant]
                if r["kind"] == "call" and r["target"] is not None and p.whole(r["caller"]) in hot
            ]
            ok = sum(p.callee(variant, r["target"], need_kept)[0] for r in here)
            out[f"{variant} {label} static"] = pct(ok, len(here))
            out["direct call sites in hot functions"] = len(here)
            good, why = 0, collections.Counter()
            for s, t, n in p.direct:
                k, reason = p.callee(variant, t, need_kept)
                if k:
                    good += n
                else:
                    why[reason] += n
            out[f"{variant} {label} executed"] = pct(good, executed)
            out[f"{variant} {label} reasons"] = why
    # All lowered functions.
    F = p.funcs["private"]
    out["functions with a known cleanup (private)"] = pct(
        sum(r["cleanup"] not in ("?",) and r["split"] != "1" for r in F.values()), len(F)
    )
    S = p.funcs["strict"]
    out["functions with a known cleanup (strict)"] = pct(
        sum(r["cleanup"] not in ("?",) and r["split"] != "1" for r in S.values()), len(S)
    )
    if details:
        with open(os.path.join(details, f"{p.name}.callees.tsv"), "w") as f:
            f.write(
                "callee\texecuted_direct_calls\tcleanup_strict\tcleanup_private\twhy_unknown\tkept_strict\t"
                "kept_private\tbody_changes\trestored_from_memory\n"
            )
            per = collections.Counter()
            for s, t, n in p.direct:
                per[t] += n
            own_s, own_p = p.funcs["strict+own"], p.funcs["private+own"]
            for t, n in per.most_common():
                r, s = F.get(t), S.get(t)
                if r is None:
                    f.write(f"{t:x}\t{n}\t-\t-\t{p.callee('private', t, False)[1]}\t-\t-\t-\t-\n")
                    continue
                changes = SAVED & ~int(own_s[t]["kept"], 16)
                restored = changes & int(own_p[t]["kept"], 16)
                f.write(
                    f"{t:x}\t{n}\t{s['cleanup']}\t{r['cleanup']}\t{p.callee('private', t, False)[1] or '-'}\t"
                    f"{regs(int(s['kept'], 16))}\t{regs(int(r['kept'], 16))}\t{regs(changes)}\t{regs(restored)}\n"
                )
    return out


# ---- 3. Registers the body changes, and restores from memory

def guard(p):
    """Per executed call to a lowered function: of ebx, esi, edi, ebp, how many the function's own body
    changes (their value at some return isn't the entry value by copies alone: a check at the return has to
    compare them), and how many of those the private-frame rule shows restored."""
    out = {}
    own_s, own_p = p.funcs["strict+own"], p.funcs["private+own"]
    returns = collections.Counter()
    for k, s, t, n in p.calls:
        if k != 1 and t in own_s:
            returns[t] += n
    total = sum(returns.values())
    by_count = collections.Counter()
    compares = restored = unrestored_calls = 0
    for t, n in returns.items():
        changes = SAVED & ~int(own_s[t]["kept"], 16)
        back = changes & int(own_p[t]["kept"], 16)
        k = bin(changes).count("1")
        by_count[k] += n
        compares += k * n
        restored += bin(back).count("1") * n
        unrestored_calls += n * (changes != back)
    out["executed calls to lowered functions"] = total
    for k in range(5):
        out[f"body changes {k}"] = pct(by_count[k], total)
    out["registers to compare per call"] = compares / total if total else None
    out["of them shown restored (private)"] = pct(restored, compares)
    out["calls where one isn't shown restored"] = pct(unrestored_calls, total)
    fn = collections.Counter(bin(SAVED & ~int(r["kept"], 16)).count("1") for r in own_s.values())
    for k in range(5):
        out[f"functions: body changes {k}"] = pct(fn[k], len(own_s))
    return out


# ---- 4. Frame loads

def frame_loads(p):
    out = {}
    for variant in ("strict", "private"):
        F = p.funcs[variant]
        chunks = collections.defaultdict(list)
        for pc, r in F.items():
            chunks[p.whole(pc)].append(r)
        num = den = clean = 0.0
        loads_all = known_all = clean_all = 0
        for whole, rs in chunks.items():
            loads = known = 0
            escapes = any(r["escape"] != "-" for r in rs)
            for r in rs:
                loads += int(r["loads"]) - int(r["ret_loads"])
                # A later chunk's offsets are from its own entry, not the function's: not known.
                if int(r["pc"], 16) == whole:
                    known += int(r["loads_frame"]) - int(r["ret_loads_frame"])
            loads_all += loads
            known_all += known
            clean_all += 0 if escapes else known
            w = p.weight[whole] if whole in p.hot else 0.0
            if w and loads:
                den += w
                num += w * known / loads
                clean += 0 if escapes else w * known / loads
        out[f"{variant}: loads"] = loads_all
        out[f"{variant}: known offset"] = pct(known_all, loads_all)
        out[f"{variant}: known offset, frame doesn't escape"] = pct(clean_all, loads_all)
        out[f"{variant}: hot, weighted: known offset"] = pct(num, den)
        out[f"{variant}: hot, weighted: known offset, frame doesn't escape"] = pct(clean, den)
        out[f"{variant}: functions whose frame escapes"] = pct(
            sum(any(r["escape"] != "-" for r in rs) for rs in chunks.values()), len(chunks)
        )
    return out


# ---- 5. Calling convention: registers and stack arguments used

SCRATCH = 0b111  # eax ecx edx
EAX, ECX, EDX = 1, 2, 4
CONV_P, CONV_S = "private+ptr", "strict+ptr"
CONV_THRU = "private+ptr-thru"


def h(r, c):
    return int(r[c], 16)


def bits(m):
    return bin(m).count("1")


def label(l, f):
    """The convention a function looks like, for the report only: by the registers its own instructions and
    the functions it calls directly use of those it is entered with (private frame), and its cleanup."""
    known = h(l, "known")
    if known & (EAX | SAVED) or known & SCRATCH == EDX:
        return "custom register arguments"
    if known & SCRATCH == ECX | EDX:
        return "fastcall"
    if known & SCRATCH == ECX:
        return "thiscall"
    if f["cleanup"] == "0":
        return "cdecl"
    if f["cleanup"] in ("?", "noreturn"):
        return "unknown"
    return "stdcall"


def nargs(m):
    """Argument words used: None when the number isn't known."""
    if m >> 31:
        return None
    return m.bit_length()


AFTER_SET = "computed by the callee"
AFTER_LOADED = "loaded from memory by the callee on some path"
AFTER_SAME = "may be as the callee was entered with it"


def convention(p, details):
    out = {}
    LP, LS, LT = p.live[CONV_P], p.live[CONV_S], p.live[CONV_THRU]
    FP = p.funcs[CONV_P]
    if not LP:
        return out
    # The checks: a private frame finds no more used than a strict one; what is known used is used; a
    # register kept isn't one that is always written.
    bad = []
    for pc, l in LP.items():
        s = LS.get(pc)
        if s is not None:
            if h(l, "live") & ~h(s, "live"):
                bad.append(f"{pc:x}: live private {regs(h(l, 'live'))} strict {regs(h(s, 'live'))}")
            if h(l, "args") & ~h(s, "args") and not h(s, "args") >> 31:
                bad.append(f"{pc:x}: args private {h(l, 'args'):x} strict {h(s, 'args'):x}")
        if h(l, "known") & ~h(l, "live"):
            bad.append(f"{pc:x}: known and not live")
        f = FP.get(pc)
        if f is not None and f["why"] == "-" and f["cleanup"] != "noreturn" and h(f, "kept") & h(l, "must_write"):
            bad.append(f"{pc:x}: kept and always written")
        t = LT.get(pc)
        if t is not None and h(l, "live") & ~h(t, "live"):
            bad.append(f"{pc:x}: live with results the callee's own, not without")
    out["checks failed"] = bad

    calls = {"direct": collections.Counter(), "indirect": collections.Counter()}  # target -> executed calls
    for k, s, t, n in p.calls:
        if k != 1 and t in LP:
            calls["direct" if k == 2 else "indirect"][t] += n
    every = calls["direct"] + calls["indirect"]
    for kind, c in list(calls.items()) + [("all", every)]:
        total = sum(c.values())
        out[f"{kind}: executed calls to lowered functions"] = total
        dead = {v: collections.Counter() for v in ("private", "strict", "thru", "not exposed")}
        per = collections.Counter()
        save_only = partial = 0
        for t, n in c.items():
            l, s = LP[t], LS.get(t, LP[t])
            live = h(l, "live") & SCRATCH
            dead["private"][3 - bits(live)] += n
            dead["strict"][3 - bits(h(s, "live") & SCRATCH)] += n
            dead["thru"][3 - bits(h(LT.get(t, l), "live") & SCRATCH)] += n
            # Without the registers that are only in bytes a callee or a pointer may read.
            dead["not exposed"][3 - bits(h(l, "used") & SCRATCH)] += n
            for k, name in enumerate(("eax", "ecx", "edx")):
                per[name] += n * (live >> k & 1)
            save_only += n * bool(h(s, "live") & SCRATCH & ~live)
            partial += n * bool(live and int(l.get("partial_stores") or 0))
        for v, d in dead.items():
            for k in range(4):
                out[f"{kind}: {v}: {k} dead"] = pct(d[k], total)
        for name in ("eax", "ecx", "edx"):
            out[f"{kind}: {name} live at entry"] = pct(per[name], total)
        out[f"{kind}: fewer live with a private frame"] = pct(save_only, total)
        out[f"{kind}: a live register, and a value with some of a register's bits stored to the frame"] = pct(partial, total)

        # Stack arguments.
        count = collections.Counter()
        fwd = collections.Counter()
        block = collections.Counter()
        labels = collections.Counter()
        for t, n in c.items():
            l = LP[t]
            a = nargs(h(l, "args"))
            count["?" if a is None else min(a, 4)] += n
            labels[label(l, FP[t])] += n
            if a is None:
                if h(l, "escaped") & 2:
                    block["an argument's address goes somewhere"] += n
                elif l["args_indexed"] == "1":
                    # Why the offset isn't known: an index, esp after a callee whose cleanup isn't known
                    # (callee-cleanup), a register a callee handed a stack address back in (callee-writes).
                    why = l.get("args_why") or "-"
                    block["an access at an unknown offset" + (f" ({why})" if why != "-" else "")] += n
                else:
                    block["more than 31 words"] += n
                continue
            if a == 0:
                continue
            for k in (1, 2, 3):
                first = (1 << min(a, k)) - 1
                if h(l, "args_dirty") & first:
                    if k == 1:
                        block["read after a store that may alias it"] += n
                elif h(l, "args_stored") & first:
                    if k == 1:
                        block["the callee stores to it"] += n
                else:
                    fwd[k] += n
        for a in (0, 1, 2, 3, 4, "?"):
            out[f"{kind}: argument words {a if a != 4 else '4 or more'}"] = pct(count[a], total)
        for k in (1, 2, 3):
            out[f"{kind}: first {k} forwardable"] = pct(fwd[k], total)
        out[f"{kind}: uses no stack argument"] = pct(count[0], total)
        out[f"{kind}: first argument not forwardable: why"] = block
        for name in ("cdecl", "stdcall", "thiscall", "fastcall", "custom register arguments", "unknown"):
            out[f"{kind}: {name}"] = pct(labels[name], total)

    # Live after a return, per executed call from a site the IR has: what the continuation uses of eax, ecx
    # and edx, and whether the callee always sets it.
    sites = {r["at"]: r for r in p.sites[CONV_P] if r["kind"] == "call" and r["cont"] != "-"}
    after = collections.Counter()
    total = 0
    odd = collections.Counter()
    for k, s, t, n in p.calls:
        r = sites.get(s)
        if k == 1 or r is None or t not in LP:
            continue
        total += n
        used = h(r, "regs_used") | h(r, "regs_side")
        # Three cases per register: the callee always computes it; it may come back with a value the
        # callee loaded from memory, which the analysis doesn't follow (a result, or a saved copy of
        # what the callee was entered with); it may come back as the callee was entered with it.
        sets, wild = h(LP[t], "must_write"), h(LP[t], "ret_wild")
        # By bits where the tables have them: the bits of the register the continuation uses against
        # those the callee may return with as they were (a bool in al leaves the rest of eax).
        uses = [int(x, 16) for x in r["bits_after"].split(",")] if r.get("bits_after") else [0xFFFFFFFF] * 3
        thru = [int(x, 16) for x in LP[t]["pass_bits"].split(",")] if LP[t].get("pass_bits") else [0 if sets >> i & 1 else 0xFFFFFFFF for i in range(3)]
        after["eax"] += n * bool(used & EAX)
        after[f"eax, {AFTER_SAME}"] += n * bool(used & EAX and uses[0] & thru[0] and not wild & EAX)
        for j, bit, name in ((1, ECX, "ecx"), (2, EDX, "edx")):
            if used & bit:
                which = AFTER_SET if not uses[j] & thru[j] else AFTER_LOADED if wild & bit else AFTER_SAME
                after[f"{name}, {which}"] += n
                if name == "ecx" or which != AFTER_SET:
                    odd[f"{s:x} -> {t:x} reads {name}, {which}"] += n
        after["none of the three"] += n * (not used & SCRATCH)
    out["after: executed calls with a continuation"] = total
    for c in ["eax", f"eax, {AFTER_SAME}"] + [f"{r}, {w}" for r in ("edx", "ecx") for w in (AFTER_SET, AFTER_LOADED, AFTER_SAME)] + ["none of the three"]:
        out[f"after: continuation uses {c}"] = pct(after[c], total)
    out["after: exceptions"] = odd
    # By function: what something after one of its returns may use (`need_regs`).
    need = collections.Counter()
    for t, n in every.items():
        m = h(LP[t], "need_regs") & SCRATCH
        need["none" if not m else "eax" if m == EAX else "eax+edx" if m == EAX | EDX else "ecx too"] += n
    for c in ("none", "eax", "eax+edx", "ecx too"):
        out[f"by function: callers use {c}"] = pct(need[c], sum(every.values()))

    custom = collections.Counter()
    for t, n in every.items():
        if label(LP[t], FP[t]) == "custom register arguments":
            custom[f"{t:x} ({regs(h(LP[t], 'known'))})"] += n
    out["custom"] = custom
    out["custom functions"] = sum(label(l, FP[pc]) == "custom register arguments" for pc, l in LP.items() if pc in FP)
    out["functions"] = len(LP)
    for name in ("cdecl", "stdcall", "thiscall", "fastcall", "custom register arguments", "unknown"):
        out[f"functions: {name}"] = sum(label(l, FP[pc]) == name for pc, l in LP.items() if pc in FP)
    if details:
        with open(os.path.join(details, f"{p.name}-convention.txt"), "w") as f:
            f.write("# pc label known live exposed must_write args executed_calls\n")
            for t, n in every.most_common():
                l = LP[t]
                f.write(
                    f"{t:x}\t{label(l, FP[t])}\t{regs(h(l, 'known'))}\t{regs(h(l, 'live'))}\t"
                    f"{regs(h(l, 'exposed'))}\t{regs(h(l, 'must_write'))}\t{h(l, 'args'):x}\t{n}\n"
                )
            f.write("# continuations that use ecx, or edx the callee doesn't always set\n")
            for k, n in odd.most_common():
                f.write(f"{k}\t{n}\n")
    return out


# ---- 7. Stores that pass argument words

def low_run(m):
    """The words stored from the first up without a gap."""
    k = 0
    while m >> k & 1:
        k += 1
    return k


ARG_CONDS = ("a: an address of the argument area (caller)", "a: an address of the arguments, or their number unknown (callee)", "b: an exception handler registered or setjmp", "c: the caller reads the slots again", "d: more words than dead registers")


def argstores(p, details):
    """Per executed call from a site the IR has: the whole-word stores the call's own block makes to the
    words the callee takes as arguments (`pushed`; a callee with facts: the words it uses; any other: the
    words stored from the first up without a gap, an estimate). Stores made in an earlier block aren't
    counted."""
    out = {}
    LP, FP = p.live[CONV_P], p.funcs[CONV_P]
    if not LP:
        return out
    sites = {r["at"]: r for r in p.sites[CONV_P] if r["kind"] == "call"}
    setjmp = {r["caller"] for r in p.sites[CONV_P] if r["windows"] and "setjmp" in r["windows"]}
    total = collections.Counter()
    fail = collections.Counter()
    worst = collections.Counter()
    no_site = calls = used = used_here = 0
    for k, s, t, n in p.calls:
        if k == 1:
            continue
        calls += n
        r = sites.get(s)
        if r is None:
            no_site += n
            continue
        pushed = h(r, "pushed")
        l = LP.get(t)
        known = l is not None and not h(l, "args") >> 31
        if known:
            used += n * bits(h(l, "args"))
            used_here += n * bits(h(l, "args") & pushed)
        words = pushed & h(l, "args") if known else (1 << low_run(pushed)) - 1
        stores = bits(words)
        if not stores:
            continue
        kind = "indirect" if k == 0 else "direct, callee has facts" if l is not None else "direct, Windows or not lowered"
        total[kind] += n * stores
        if kind != "direct, callee has facts":
            continue
        c = LP.get(r["caller"])
        d = None if r["esp"] == "-" else int(r["esp"])
        span = h(l, "args").bit_length() * 4
        at = [] if c is None or c["escaped_at"] == "-" else [int(x) for x in c["escaped_at"].split(",")]
        bad = []
        if c is None or d is None or c["escaped_wild"] == "1" or any(d <= o < d + span for o in at):
            bad.append(ARG_CONDS[0])
        if not known or h(l, "escaped") & 2 or l["args_indexed"] == "1":
            bad.append(ARG_CONDS[1])
        if int(l["fs_stores"]) or (c is not None and int(c["fs_stores"])) or r["caller"] in setjmp or t in setjmp:
            bad.append(ARG_CONDS[2])
        if h(r, "reread") & words:
            bad.append(ARG_CONDS[3])
        dead = 3 - bits(h(l, "live") & SCRATCH)
        if bits(h(l, "args")) > dead or not known:
            bad.append(ARG_CONDS[4])
        for b in bad:
            fail[b] += n * stores
        if not bad:
            total["all four hold"] += n * stores
        else:
            worst[f"{s:x} -> {t:x}: {'; '.join(x[:1] for x in bad)}"] += n * stores
        # Without (d): the first words up to the number of dead registers.
        if not [b for b in bad if b != ARG_CONDS[4]]:
            first = 0
            for i in range(32):
                if h(l, "args") >> i & 1 and bits(h(l, "args") & ((1 << (i + 1)) - 1)) <= dead:
                    first |= 1 << i
            total["a, b, c hold and the word fits"] += n * bits(words & first)
    every = sum(total[k] for k in ("indirect", "direct, callee has facts", "direct, Windows or not lowered"))
    out["executed argument stores"] = every
    out["per executed call"] = every / calls if calls else None
    out["argument words used by callees with facts, per executed call"] = used / calls if calls else None
    out["of them stored in the call's own block"] = pct(used_here, used)
    out["executed calls from sites the IR doesn't have"] = pct(no_site, calls)
    for k in ("direct, callee has facts", "indirect", "direct, Windows or not lowered", "all four hold", "a, b, c hold and the word fits"):
        out[k] = pct(total[k], every)
    for c in ARG_CONDS:
        out[f"fails {c}"] = pct(fail[c], every)
    out["worst"] = worst
    # Static: the same stores over all call sites, against the guest instructions lowered.
    static = 0
    for r in sites.values():
        l = LP.get(r["target"]) if r["target"] is not None else None
        known = l is not None and not h(l, "args") >> 31
        static += bits(h(r, "pushed") & h(l, "args") if known else (1 << low_run(h(r, "pushed"))) - 1)
    instrs = sum(int(r["instrs"]) for r in FP.values())
    out["static: argument stores"] = static
    out["static: guest instructions lowered"] = instrs
    out["static: share of the instructions"] = pct(static, instrs)
    if details:
        with open(os.path.join(details, f"{p.name}-argstores.txt"), "w") as f:
            f.write("# site -> callee: conditions that fail (first letters)\texecuted stores\n")
            for k, n in worst.most_common(200):
                f.write(f"{k}\t{n}\n")
    return out


# ---- 6. x87 control word and stack depth

X87_WHY = ((1, "own instruction"), (32, "paths disagree"), (8, "pointer callee"), (16, "code not held"), (64, "way out that says nothing"), (4, "Windows callee"), (2, "divide"))


X87_IFS = (("Windows functions keep both", 4), ("divides left out", 2), ("ways out that say nothing left out", 64), ("all three", 70))


def x87_why(mask):
    return "+".join(name for bit, name in X87_WHY if mask & bit) or "-"


def x87(p):
    out = {}
    X = p.x87
    if not X:
        return out
    returns = collections.Counter()
    for k, s, t, n in p.calls:
        if k != 1 and t in X:
            returns[t] += n
    total = sum(returns.values())
    c = collections.Counter()
    why_cw, why_st = collections.Counter(), collections.Counter()
    for t, n in returns.items():
        r = X[t]
        cw, st, net = h(r, "cw"), h(r, "st"), int(r["net"])
        if st == 0x80:  # no return
            c["no return"] += n
            continue
        c["cw kept"] += n * (cw == 0)
        c["depth known"] += n * (st == 0)
        c["both"] += n * (cw == 0 and st == 0)
        if cw == 0 and st == 0:
            c["both, net 0" if net == 0 else "both, net +1" if net == 1 else "both, other net"] += n
        for name, drop in X87_IFS:
            c[f"both, {name}"] += n * (cw & ~drop == 0 and st & ~drop == 0)
        c["rust keeps"] += n * (r["rust_keeps"] == "1")
        for mask, into in ((cw, why_cw), (st, why_st)):
            if mask:
                into[next(name for bit, name in X87_WHY if mask & bit)] += n
    out["executed returns"] = total
    for k in ["cw kept", "depth known", "both", "both, net 0", "both, net +1", "both, other net"] + [f"both, {name}" for name, _ in X87_IFS] + ["rust keeps", "no return"]:
        out[k] = pct(c[k], total)
    out["why cw"], out["why st"] = why_cw, why_st
    out["functions"] = len(X)
    out["functions: cw kept"] = sum(h(r, "cw") == 0 for r in X.values())
    out["functions: rust keeps"] = sum(r["rust_keeps"] == "1" for r in X.values())
    out["functions: rust keeps, facts don't"] = [f"{pc:x} ({x87_why(h(r, 'cw'))})" for pc, r in X.items() if r["rust_keeps"] == "1" and h(r, "cw")]
    lost = collections.Counter()
    for pc, r in X.items():
        if r["rust_keeps"] == "1" and h(r, "cw"):
            lost[x87_why(h(r, "cw"))] += 1
    out["functions: rust keeps, facts don't: why"] = lost
    out["functions: facts keep, rust doesn't"] = sum(r["rust_keeps"] != "1" and h(r, "cw") == 0 for r in X.values())
    out["functions: depth known"] = sum(h(r, "st") == 0 for r in X.values())
    # Rust mode's static x87 plan: the depth it has the function return with (entered empty).
    both = [(pc, int(r["net"]), int(r["rust_ret"])) for pc, r in X.items() if h(r, "st") == 0 and r["rust_ret"] != "-"]
    out["functions: depth known, and a rust plan"] = len(both)
    out["functions: depth differs from rust's plan"] = [f"{pc:x}: {a} rust {b}" for pc, a, b in both if a != b]
    out["functions: rust plan"] = sum(r["rust_ret"] != "-" for r in X.values())
    # Rust mode's static plans for the functions with x87 code, and what the proven depths would add.
    P = p.x87plan
    entered = collections.Counter()
    for k, s, t, n in p.calls:
        if k != 1:
            entered[t] += n
    groups = {
        "plan": [pc for pc, r in P.items() if r["refused"] == "-"],
        "refused": [pc for pc, r in P.items() if r["refused"] != "-"],
        "gains a plan": [pc for pc, r in P.items() if r["refused"] != "-" and r["refused_given"] == "-"],
        "loses its plan": [pc for pc, r in P.items() if r["refused"] == "-" and r["refused_given"] != "-"],
    }
    for g, pcs in groups.items():
        out[f"x87 functions: {g}"] = len(pcs)
        out[f"x87 instructions: {g}"] = sum(int(P[pc]["instrs"]) for pc in pcs)
        out[f"executed calls: {g}"] = sum(entered[pc] for pc in pcs)
        out[f"sample share: {g}"] = round(sum(p.weight.get(w, 0.0) for w in {p.whole(pc) for pc in pcs}), 2) if p.weight else None
    out["x87 functions"] = len(P)
    out["loses"] = [f"{pc:x}: {P[pc]['refused_given']}" for pc in groups["loses its plan"]]
    return out


# ---- 8. Unset locals (a diagnostic)

def unset(p):
    out = {}
    if p.unset is None:
        return out
    by = collections.Counter(r["class"] for r in p.unset)
    for c in ("certain", "maybe", "pointer"):
        out[c] = by[c]
        out[f"functions: {c}"] = len({r["func"] for r in p.unset if r["class"] == c})
    out["lowered functions"] = len(p.funcs["private"])
    out["list"] = [f"{r['func']}:{r['block']} at {r['at']} size {r['size']}" for r in p.unset if r["class"] == "certain"]
    return out


# ---- regflow

def regflow(p, details):
    """Private frame against Rust mode's rule, per lowered function that isn't a chunk."""
    out = collections.Counter()
    F = p.funcs["private"]
    ship, bare = p.regflow["shipped"], p.regflow["no-guess"]
    lines = []
    for pc, r in sorted(F.items()):
        if r["split"] == "1" or pc not in ship:
            out["not compared (chunk, or regflow has no row)"] += 1
            continue
        rc, rchg = ship[pc]
        guessed = bare.get(pc) != ship[pc]
        out["functions compared"] += 1
        tag = " (regflow's guess)" if guessed else ""
        if r["cleanup"] == "noreturn":
            out["facts: doesn't return"] += 1
            continue
        fc = None if r["cleanup"] == "?" else int(r["cleanup"])
        kept = int(r["kept"], 16)
        if fc is not None and rc is not None:
            if fc == rc:
                out["cleanup: both known, same" + tag] += 1
            else:
                out["cleanup: both known, DIFFERENT" + tag] += 1
                lines.append((pc, "cleanup differs", f"facts {fc} regflow {rc}", guessed, r["root"]))
        elif fc is not None:
            out["cleanup: facts only"] += 1
        elif rc is not None:
            out["cleanup: regflow only" + tag] += 1
            out[f"  regflow only{tag}; facts' reason: {r['root']}"] += 1
        else:
            out["cleanup: neither"] += 1
        # Registers: regflow's "changes" against facts' "kept" (esp left out).
        rkept = ~rchg & 0xBF
        more = kept & ~rkept & 0xBF
        fewer = rkept & ~kept & 0xBF
        if more:
            out["registers: facts keep what regflow changes"] += 1
            lines.append((pc, "facts keep more", regs(more), guessed, r["root"]))
        if fewer:
            out["registers: regflow keeps what facts don't" + tag] += 1
            if fc is not None:
                out["  of those with facts' cleanup known" + tag] += 1
                lines.append((pc, "regflow keeps more", regs(fewer), guessed, r["root"]))
        if not more and not fewer:
            out["registers: same" + tag] += 1
    if details:
        with open(os.path.join(details, f"{p.name}.regflow.tsv"), "w") as f:
            f.write("function\twhat\tdetail\tregflow_guessed\tfacts_reason\n")
            for pc, what, detail, guessed, root in lines:
                f.write(f"{pc:x}\t{what}\t{detail}\t{int(guessed)}\t{root}\n")
    return out


def static_counts(p):
    out = collections.Counter()
    for variant in ("strict", "private"):
        for pc, r in p.funcs[variant].items():
            out[f"{variant}: functions"] += 1
            out[f"{variant}: cleanup known"] += r["cleanup"] not in ("?", "noreturn")
            out[f"{variant}: doesn't return"] += r["cleanup"] == "noreturn"
            out[f"{variant}: cleanup known and ebx, esi, edi, ebp kept"] += r["contract"] == "1" and r["cleanup"] != "noreturn"
            out[f"{variant}: blocks reached"] += int(r["reached"])
            out[f"{variant}: reached blocks with esp known"] += int(r["esp_known"])
            if r["cleanup"] == "?":
                out[f"{variant}: no cleanup: {'split function' if r['split'] == '1' else r['root']}"] += 1
    for pc, r in p.funcs["private"].items():
        out["blocks"] += int(r["blocks"])
        out["blocks a call continues in"] += int(r["cont_blocks"])
        out["blocks entered by dispatch only"] += int(r["unreached"])
        out["loads"] += int(r["loads"])
        out["loads at a known frame offset"] += int(r["loads_frame"])
        out["  of those: return addresses"] += int(r["ret_loads_frame"])
        out["stores"] += int(r["stores"])
        out["stores at a known frame offset"] += int(r["stores_frame"])
        out["functions that expose their frame"] += r["escape"] != "-"
        out["functions that kill incoming flags"] += r["kills_flags"] == "1"
        out["functions whose address is in the image"] += r["in_image"] == "1"
    out["partition functions"] = len(p.part)
    out["partition functions not lowered"] = sum(r["status"] != "ir" for r in p.part.values())
    return out


def table(title, names, cols, get, bars=()):
    print(f"\n### {title}\n")
    print("| program | " + " | ".join(cols) + " |")
    print("|---|" + "--:|" * len(cols))
    vals = {c: [] for c in cols}
    for n in names:
        cells = []
        for c in cols:
            v = get(n, c)
            if isinstance(v, float):
                vals[c].append(v)
                cells.append(fmt(v))
            else:
                cells.append("-" if v is None else str(v))
        print(f"| {n} | " + " | ".join(cells) + " |")
    med = [fmt(statistics.median(vals[c])) if vals[c] else "" for c in cols]
    print("| **median** | " + " | ".join(med) + " |")
    for bar in bars:
        at = [str(sum(v >= bar for v in vals[c])) if vals[c] else "" for c in cols]
        print(f"| programs at {bar:.0f}% or more | " + " | ".join(at) + " |")


def top(counter, n=6):
    total = sum(counter.values())
    return "; ".join(f"{k} {100.0 * v / total:.1f}%" for k, v in counter.most_common(n)) if total else "-"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("manifest")
    ap.add_argument("--details")
    ap.add_argument("--only")
    a = ap.parse_args()
    only = set(a.only.split(",")) if a.only else None
    if a.details:
        os.makedirs(a.details, exist_ok=True)
    progs = []
    with open(a.manifest) as f:
        for line in f:
            w = line.split()
            if not w or w[0].startswith("#") or (only and w[0] not in only):
                continue
            w += ["-"] * (4 - len(w))
            progs.append(Prog(*w[:4]))
    names = [p.name for p in progs]
    FLV = {v: {p.name: flags(p, a.details, v) for p in progs} for v, _, _ in FLAG_VARIANTS}
    C = {p.name: cleanup(p, a.details) for p in progs}
    G = {p.name: guard(p) for p in progs}
    D = {p.name: frame_loads(p) for p in progs}
    R = {p.name: regflow(p, a.details) for p in progs}
    S = {p.name: static_counts(p) for p in progs}
    V = {p.name: convention(p, a.details) for p in progs}
    X = {p.name: x87(p) for p in progs}
    A = {p.name: argstores(p, a.details) for p in progs}
    U = {p.name: unset(p) for p in progs}

    def cols_of(d):
        return lambda n, c: d[n].get(c)

    print("## 1. Flags")
    print("\nWhat was counted:\n")
    for v, short, text in FLAG_VARIANTS:
        print(f"- **{short}** (`{v}`): {text}.")
    failed = {f"{n} {v}": FLV[v][n]["checks failed"] for v in FLV for n in names if FLV[v][n]["checks failed"]}
    print(f"\nChecks (backward pass against forward; the front end's dead-flags sites have no reader): {failed or 'all hold'}")
    wrong = {f"{n} {v}": FLV[v][n]["executed calls that contradict the facts"] for v in FLV for n in names if FLV[v][n]["executed calls that contradict the facts"]}
    print(f"\nExecuted calls to a function that needn't leave flags from a site whose continuation wants them: {wrong or 'none'}")
    FL0 = FLV[RULE]
    table(
        "The closed set against the call profile: targets of executed calls and jumps through pointers",
        names,
        [f"pointer {l}: {c}" for l in ("calls", "jumps") for c in ("targets", "targets that are functions of the image", "of them outside the closed set", "executed, outside the closed set", "executed, not a function entry of the image")],
        cols_of(FL0),
    )
    out_of = {f"{n} {l}": FL0[n][f"pointer {l}: outside"] for n in names for l in ("calls", "jumps") if FL0[n][f"pointer {l}: outside"]}
    print(f"\nFunctions reached through a pointer whose address isn't in the image: {out_of or 'none'}")
    differ = {f"{n} {v}": FLV[v][n]["flags facts differ between strict and private"] for v in FLV for n in names if FLV[v][n]["flags facts differ between strict and private"]}
    print(f"\nFunctions whose flags facts differ between strict and private frame: {differ or 'none'}")
    both = {}
    for n in names:
        both[n] = {}
        for v, short, _ in FLAG_VARIANTS:
            both[n][short] = FLV[v][n]["executed returns that need none (all)"]
            both[n][f"{short}, of all calls"] = FLV[v][n]["executed returns that need none (all), of all calls"]
        for v, short, _ in FLAG_VARIANTS:
            both[n][f"per site: {short}"] = FLV[v][n]["executed calls whose continuation drops the flags"]
        both[n]["calls from sites the IR doesn't have"] = FLV[RULE][n]["executed calls from sites the IR doesn't have"]
        both[n]["executed calls"] = FLV[RULE][n]["executed calls (direct and indirect)"]
        both[n]["to lowered functions"] = FLV[RULE][n]["executed calls to lowered functions"]
    table(
        "Executed returns that need no flags: by function (no caller of it needs them), and by call site (this call's continuation doesn't). Percent of executed calls, direct and indirect, to lowered functions",
        names,
        [short for _, short, _ in FLAG_VARIANTS]
        + [f"per site: {short}" for _, short, _ in FLAG_VARIANTS]
        + ["calls from sites the IR doesn't have", "executed calls", "to lowered functions"],
        cols_of(both),
        bars=(90.0,),
    )
    kinds = ("direct", "direct, not lowered", "indirect", "windows")
    for v, short, _ in FLAG_VARIANTS:
        FL = FLV[v]
        print(f"\n## 1 ({short})")
        table(
            f"What a callee reached through a pointer does with the flags it gets ({short})",
            names,
            ["pointer callee: reads", "pointer callee: shows", "pointer callee: returns", "functions a pointer may reach", "of them not lowered", "indirect continuations read"],
            cols_of(FL),
        )
        table(
            f"Functions that must leave flags at their returns ({short})",
            names,
            ["functions", "functions with a ret", "functions that must leave flags (all)", "functions that must leave flags (ir)", "functions that need none (all)", "functions that need none (ir)", "executed returns that need none (all)", "executed returns that need none (ir)", "functions not lowered", "rust-mode call sites (continuation not analysed)", "functions with a block another has too", "functions with a ret that pops another word"],
            cols_of(FL),
        )
        table(
            f"Whose return: functions every `ret` of which is shown to pop its own return address (esp known there), and the executed returns that need no flags in such functions ({short}; percent)",
            names,
            ["functions whose returns are placed", "executed returns in functions whose returns are placed", "executed returns that need none (all)", "executed returns that need none (all), returns placed"],
            cols_of(FL),
        )
        for label in ("all", "ir"):
            print(f"\n### Why flags are needed ({short}, '{label}'; share of the executed returns that need them)\n")
            for n in names:
                print(f"- {n}: {top(FL[n][f'why needed ({label})'])}")
        table(
            f"Call sites in lowered code whose continuation reads the callee's flags (static; {short})",
            names,
            [c for k in kinds for c in (f"sites: {k}", f"sites: {k}: continuation reads flags")]
            + [f"sites: {k}: hands them to its own return" for k in kinds[:1]]
            + [f"sites: {k}: no continuation" for k in kinds[:1]],
            cols_of(FL),
        )
        table(
            f"The same sites by executed calls ({short})",
            names,
            [c for k in kinds for c in (f"executed: {k}", f"executed: {k}: continuation reads flags")],
            cols_of(FL),
        )
        table(
            f"Incoming flags killed (percent of functions, of executed direct calls, of executed indirect calls; {short})",
            names,
            ["kill: functions", "kill: executed direct calls", "kill: executed indirect calls", "executed direct calls", "executed indirect calls", "executed indirect calls to lowered functions"],
            cols_of(FL),
        )
        print(f"\n### Incoming flags not killed: why ({short}; share of executed calls to lowered functions that don't)\n")
        for n in names:
            print(f"- {n}: {top(FL[n]['kill: why not'])}")

    print("\n## 2. Cleanup")
    table(
        "Direct calls whose callee has a known cleanup (percent: of call sites in hot functions; of executed direct calls)",
        names,
        ["strict cleanup static", "private cleanup static", "strict cleanup executed", "private cleanup executed", "functions with a known cleanup (strict)", "functions with a known cleanup (private)"],
        cols_of(C),
        bars=(50.0,),
    )
    print("\n### Why the cleanup is unknown (private frame; share of executed direct calls without one)\n")
    for n in names:
        print(f"- {n}: {top(C[n]['private cleanup reasons'])}")
    print("\n### Why the cleanup is unknown (strict)\n")
    for n in names:
        print(f"- {n}: {top(C[n]['strict cleanup reasons'])}")
    table(
        "Known cleanup and ebx, esi, edi, ebp kept, by facts alone (percent, as above)",
        names,
        ["strict contract static", "private contract static", "strict contract executed", "private contract executed", "private+div contract executed", "private-table contract executed"],
        cols_of(C),
        bars=(50.0,),
    )
    print("\n### Why not (private frame; share of executed direct calls without it)\n")
    for n in names:
        print(f"- {n}: {top(C[n]['private contract reasons'])}")
    table(
        "What the shares are of",
        names,
        ["hot functions", "direct call sites in hot functions", "executed direct calls", "executed sites", "executed sites without an IR call", "executed calls there"],
        cols_of(C),
    )
    print("\n### Executed sites without a matching IR call (share of those calls)\n")
    for n in names:
        print(f"- {n}: {top(C[n]['unmatched'])}")

    print("\n## 3. Registers the body changes")
    table(
        "Of ebx, esi, edi, ebp: how many a function's own body changes (percent of executed calls to lowered functions)",
        names,
        [f"body changes {k}" for k in range(5)]
        + ["registers to compare per call", "of them shown restored (private)", "calls where one isn't shown restored"],
        cols_of(G),
    )
    table("The same per function (percent of lowered functions)", names, [f"functions: body changes {k}" for k in range(5)], cols_of(G))

    print("\n## 4. Frame loads")
    for variant in ("private", "strict"):
        table(
            f"Guest loads at a known frame offset ({variant}; return-address pops left out)",
            names,
            [f"{variant}: {c}" for c in ("loads", "known offset", "known offset, frame doesn't escape", "hot, weighted: known offset", "hot, weighted: known offset, frame doesn't escape", "functions whose frame escapes")],
            cols_of(D),
        )

    if any(V.values()):
        print("\n## 5. Calling convention: registers and stack arguments used")
        print("\nFacts of the rule's variants (`private+ptr`, `strict+ptr`). Weights: executed calls to lowered functions, from the Rust-mode call profile.")
        failed = {n: V[n]["checks failed"][:5] for n in names if V[n].get("checks failed")}
        print(f"\nChecks (private finds no more used than strict; known used is used; kept isn't always written; results the callee's own find no more used than without): {failed or 'all hold'}")
        for kind in ("direct", "indirect"):
            table(
                f"Of eax, ecx, edx: how many are dead at the callee's entry ({kind} calls; percent of executed calls to lowered functions)",
                names,
                [f"{kind}: private: {k} dead" for k in range(4)]
                + [f"{kind}: strict: {k} dead" for k in range(4)]
                + [f"{kind}: not exposed: 3 dead", f"{kind}: thru: 3 dead", f"{kind}: fewer live with a private frame", f"{kind}: a live register, and a value with some of a register's bits stored to the frame", f"{kind}: executed calls to lowered functions"],
                cols_of(V),
            )
            table(
                f"Which are live at the callee's entry ({kind} calls; private frame)",
                names,
                [f"{kind}: {r} live at entry" for r in ("eax", "ecx", "edx")],
                cols_of(V),
            )
            table(
                f"Stack argument words the callee uses, and whether the first ones could be passed in registers ({kind} calls; private frame)",
                names,
                [f"{kind}: argument words {a}" for a in (0, 1, 2, 3, "4 or more", "?")]
                + [f"{kind}: first {k} forwardable" for k in (1, 2, 3)],
                cols_of(V),
            )
            print(f"\n### Why the first argument can't be forwarded ({kind} calls; share of those calls)\n")
            for n in names:
                print(f"- {n}: {top(V[n][f'{kind}: first argument not forwardable: why'])}")
            table(
                f"What the callee looks like ({kind} calls; a label for the report, by its known register uses and its cleanup)",
                names,
                [f"{kind}: {c}" for c in ("cdecl", "stdcall", "thiscall", "fastcall", "custom register arguments", "unknown")],
                cols_of(V),
            )
        table(
            "After the return: what the call's continuation uses of eax, ecx, edx (percent of executed calls to lowered functions from sites with a continuation)",
            names,
            [f"after: continuation uses {c}" for c in ["eax", f"eax, {AFTER_SAME}"] + [f"{r}, {w}" for r in ("edx", "ecx") for w in (AFTER_SET, AFTER_LOADED, AFTER_SAME)] + ["none of the three"]]
            + ["after: executed calls with a continuation"],
            cols_of(V),
        )
        table(
            "By function: what any caller's continuation may use after its returns (percent of executed calls)",
            names,
            [f"by function: callers use {c}" for c in ("none", "eax", "eax+edx", "ecx too")],
            cols_of(V),
        )
        print("\n### Continuations that use ecx, or edx the callee doesn't always compute (site -> callee: executed calls)\n")
        for n in names:
            print(f"- {n}: {top(V[n]['after: exceptions'], 5)}")
        print("\n### Custom register arguments (function (registers): share of executed calls to such functions)\n")
        for n in names:
            print(f"- {n}: {V[n]['custom functions']} of {V[n]['functions']} functions; {top(V[n]['custom'], 5)}")
        table("The labels per function (counts)", names, [f"functions: {c}" for c in ("cdecl", "stdcall", "thiscall", "fastcall", "custom register arguments", "unknown")], cols_of(V))

    if any(X.values()):
        print("\n## 6. x87 control word and stack depth at returns")
        table(
            "Executed returns of lowered functions whose callee (with its callees) is shown to keep the x87 control word, and to return with a known x87 stack depth (percent)",
            names,
            ["cw kept", "depth known", "both", "both, net 0", "both, net +1", "both, other net"] + [f"both, {name}" for name, _ in X87_IFS] + ["rust keeps", "no return", "executed returns"],
            cols_of(X),
        )
        print("\n### Why the control word may change (share of executed returns where it may)\n")
        for n in names:
            print(f"- {n}: {top(X[n]['why cw'])}")
        print("\n### Why the depth isn't known\n")
        for n in names:
            print(f"- {n}: {top(X[n]['why st'])}")
        table("Functions (counts)", names, ["functions", "functions: cw kept", "functions: rust keeps", "functions: facts keep, rust doesn't", "functions: depth known"], cols_of(X))
        lost = {n: X[n]["functions: rust keeps, facts don't"][:8] for n in names if X[n].get("functions: rust keeps, facts don't")}
        print(f"\nFunctions Rust mode has keep the control word and the facts don't: {lost or 'none'}")
        print("\nThe same by the facts' reason (functions):\n")
        for n in names:
            why = X[n].get("functions: rust keeps, facts don't: why")
            if why:
                print(f"- {n}: {dict(why)}")
        differ = {n: X[n]["functions: depth differs from rust's plan"][:8] for n in names if X[n].get("functions: depth differs from rust's plan")}
        print(f"\nFunctions whose known depth differs from Rust mode's x87 plan: {differ or 'none'}")
        table("Depth against Rust mode's plan (counts)", names, ["functions: depth known", "functions: rust plan", "functions: depth known, and a rust plan"], cols_of(X))
        if any(X[n].get("x87 functions") for n in names):
            print("\n### Rust mode's static x87 plan, and what the proven return depths would add")
            print("\nPer function with x87 code: whether the static plan (x87 values as local doubles) takes it as built, and whether it would with each callee's return depth taken from the facts where they prove one (the callee returns with that many more values and touches none of its caller's), so that a call to such a callee may have values on the stack. x87 instructions are static counts; executed calls are entries of the function (call profile); the sample share is the function's share of the IR build's samples. Executed x87 operations weren't counted: the profile has calls, not blocks.")
            cols = ["x87 functions", "x87 functions: refused", "x87 functions: gains a plan", "x87 instructions: refused", "x87 instructions: gains a plan", "executed calls: refused", "executed calls: gains a plan", "sample share: refused", "sample share: gains a plan", "x87 functions: loses its plan"]
            table("Functions the plan refuses, and those it would take with the proven depths", names, cols, cols_of(X))
            lost = {n: X[n]["loses"] for n in names if X[n].get("loses")}
            if lost:
                print(f"\nFunctions that lose their plan with the proven depths: {lost}")

    if any(A.values()):
        print("\n## 7. Stores that pass argument words")
        print("\nPer executed call from a call site the IR has: the whole-word stores its own block makes to the words the callee takes as arguments (a callee with facts: the words it uses; any other: the words stored from the first up without a gap, an estimate). Stores in an earlier block aren't counted. Conditions, for direct calls to functions with facts: (a) no address of the argument area is formed, in the caller (an address that leaves it at an offset in the area, or at an unknown offset) or the callee (an argument's address taken, an access at an unknown offset, more than 31 words); (b) neither stores through fs (an exception handler's registration) nor calls an imported setjmp; (c) the caller's continuation doesn't read the words before it stores to them; (d) the callee uses no more argument words than eax, ecx, edx are dead at its entry.")
        table(
            "Executed argument stores: where they are, and the share at direct calls to functions with facts where all four hold (percent of executed argument stores)",
            names,
            ["direct, callee has facts", "indirect", "direct, Windows or not lowered", "all four hold", "a, b, c hold and the word fits"]
            + [f"fails {c}" for c in ARG_CONDS]
            + ["executed argument stores", "per executed call", "argument words used by callees with facts, per executed call", "of them stored in the call's own block", "executed calls from sites the IR doesn't have"],
            cols_of(A),
        )
        table("Static: argument stores at call sites against the guest instructions lowered", names, ["static: argument stores", "static: guest instructions lowered", "static: share of the instructions"], cols_of(A))

    if any(U.values()):
        print("\n## 8. Unset locals (a diagnostic; static counts, private frame)")
        print("\nLoads of bytes of a function's own frame (below its entry esp) that it may use before it stored them. certain: no path from the entry stores to them and no address at or below them is passed out; maybe: some path stores to them (or may, at an offset that isn't known) and one doesn't; pointer: no path of the function stores to them, but an address at or below them goes to a callee or into memory, so what gets it may have set them. A load whose value goes nowhere isn't counted.")
        table("Loads, and the functions that have one (counts)", names, ["certain", "maybe", "pointer", "functions: certain", "functions: maybe", "functions: pointer", "lowered functions"], cols_of(U))
        print("\n### The certain ones (function:block at offset-from-entry-esp)\n")
        for n in names:
            if U[n].get("list"):
                print(f"- {n}: {', '.join(U[n]['list'][:12])}{' ...' if len(U[n]['list']) > 12 else ''}")

    print("\n## Against regflow (private frame; lowered functions)\n")
    total = collections.Counter()
    for n in names:
        total.update(R[n])
    for k in sorted(total):
        print(f"- {k}: {total[k]}")
    print("\nPer program, the classes to read:")
    for n in names:
        bad = {k.strip(): v for k, v in R[n].items() if "DIFFERENT" in k or "facts keep" in k or k.startswith("  of those with")}
        print(f"- {n}: {bad or 'none'}")

    print("\n## Static counts\n")
    total = collections.Counter()
    for n in names:
        total.update(S[n])
    for k, v in total.items():
        if ": no cleanup: " not in k:
            print(f"- {k}: {v}")
    for variant in ("strict", "private"):
        why = collections.Counter(
            {k.split(": no cleanup: ")[1]: v for k, v in total.items() if k.startswith(f"{variant}: no cleanup: ")}
        )
        print(f"- {variant}: cleanup unknown, by reason: {top(why, 12)}")


if __name__ == "__main__":
    main()
