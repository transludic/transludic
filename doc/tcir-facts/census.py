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
        "function that wasn't lowered, another image's)",
    ),
    ("strict", "pointer callees unknown", "a callee reached through a pointer may read every flag it gets"),
    (
        "private+ptr-fault",
        "the rule, no fault view",
        "as the rule (private frame), and the flags a divide error's handler is shown don't count",
    ),
    (
        "strict+ptr+tail",
        "the rule, pointer tail jumps as calls",
        "as the rule, and a jump through a pointer with esp at the entry esp (a virtual thunk's `jmp [eax+0x30]`) "
        "goes to a callee as a call through a pointer does; in the rule it reads every flag",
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
