"""Rank user-cycle gaps in the recorded tc runs. Python 3, standard library."""

import argparse
import csv
import math
from collections import defaultdict
from pathlib import Path
from statistics import median, stdev

ROOT = Path(__file__).resolve().parent
HERE = ROOT
MAIN = "68974e5c7"
METRICS = ("cycles", "instructions")
REFS = ("rust", "vc71", "clang")
ENGINES = {"d3simd", "q3", "qbench", "qbench_asm"}
SHORTCUTS = {
    "Misc-C++__mandel-text": "Repeated identical passes",
    "Misc__whetstone": "Early stop at a fixed point",
    "Shootout__fib2": "Fibonacci rewrite",
    "Shootout-C++__fibo": "Fibonacci rewrite",
    "BenchmarkGame__recursive": "Fibonacci rewrite",
}


def read(name):
    with (HERE / name).open() as stream:
        yield from csv.DictReader(stream, delimiter="\t")


def write(name, rows):
    with (HERE / name).open("w") as stream:
        writer = csv.DictWriter(stream, list(rows[0]), delimiter="\t", lineterminator="\n")
        writer.writeheader()
        for row in rows:
            writer.writerow({k: f"{v:.10g}" if isinstance(v, float) else v
                             for k, v in row.items()})


def samples(historical=False):
    """Each timed program has one selected batch per mode, including round zero."""
    runs = defaultdict(list)
    invalid = set()
    for row in read("samples.tsv"):
        if not historical and row["id"] == "q3" and row.get("hash_every") != "1000":
            raise ValueError("Quake III needs -hash-every 1000 in every mode. "
                             "Use --historical to reproduce old scores.")
        key = row["batch"], row["id"], row["mode"]
        if row["mode"] == "rust":
            assert row["revision"] == MAIN
        if row["valid"] != "1":
            invalid.add(key)
        if int(row["round"]) > 0:
            runs[key].append(row)
    starts = {}
    for (batch, name, mode), group in runs.items():
        if name == "startup":
            assert (batch, name, mode) not in invalid
            starts[batch, mode] = [median(int(r[m]) for r in group) for m in METRICS]
    med = {}
    dispersion = []
    for (batch, name, mode), group in runs.items():
        if name == "startup" or (batch, name, mode) in invalid:
            continue
        assert (name, mode) not in med
        assert len(group) >= 3
        assert len({r["round"] for r in group}) == len(group)
        assert len({r["revision"] for r in group}) == 1
        assert len({r["cpu"] for r in group}) == 1
        raw = [median(int(r[m]) for r in group) for m in METRICS]
        start = starts[batch, mode]
        med[name, mode] = group[0], raw, [x - y for x, y in zip(raw, start)]
        if not historical:
            net = raw[0] - start[0]
            sd = stdev(int(r["cycles"]) for r in group)
            dispersion.append(dict(id=name, mode=mode, warm=len(group), net_cycles=net,
                                   sd_cycles=sd, sd_over_net=sd / net if net > 0 else None,
                                   short=int(net < 1_000_000), noisy=int(sd > 0.02 * net)))
    if dispersion:
        write("dispersion.tsv", dispersion)
    return med


def movements(med, workloads, ref, net):
    for row in workloads:
        name = row["id"]
        if name == "Strings__gawk" and ref != "vc71":  # Rust issue 2950
            continue
        # The self-calibrating flops driver changed work and output. The
        # object-instantiation loops are missing from the Clang controls.
        if name.endswith("__objinst") or name == "Misc__flops":
            continue
        if (name, "ir") not in med or (name, ref) not in med:
            continue
        ir, control = med[name, "ir"], med[name, ref]
        a, ai = ir[2 if net else 1]
        b, bi = control[2 if net else 1]
        if min(a, b) <= 0:
            continue
        weight = int(row["weight"])
        r = a / b
        i = ai / bi if min(ai, bi) > 0 else None
        yield dict(
            reference=ref, id=name, family=row["family"], revision=ir[0]["revision"],
            ref_revision=control[0]["revision"], ref_cpu=control[0]["cpu"],
            weight=weight, cpu=ir[0]["cpu"], ir_cycles=a, ref_cycles=b, ratio=r,
            instruction_ratio=i, cpi_ratio=r / i if i else None,
            am_gap=weight * max(0.0, r - 1), log_gap=weight * max(0.0, math.log(r)),
            clang_output_vs_pe=row["clang_output_vs_pe"],
        )


def table(ref, view, rows, *, historical=False):
    # Keep raw ratios in the per-program reports. Wins against Clang
    # contribute parity to either mean, including the separate i386 group.
    floor = 1.0 if not historical and ref in ("clang", "clang32") else 0.0
    weight = sum(x["weight"] for x in rows)
    a = sum(x["am_gap"] for x in rows)
    g = sum(x["log_gap"] for x in rows)
    groups = defaultdict(list)
    for x in rows:
        if x["ratio"] > 1:
            groups[x["family"]].append(x)
    summary = dict(
        reference=ref, view=view, programs=len(rows), weight=weight,
        slower=sum(map(len, groups.values())), over_10pct=sum(x["ratio"] > 1.1 for x in rows),
        AM=sum(x["weight"] * max(floor, x["ratio"]) for x in rows) / weight,
        GM=math.exp(sum(x["weight"] * math.log(max(floor, x["ratio"])) for x in rows) / weight),
        AM_penalty=a / weight, GM_factor=math.exp(g / weight),
    )
    families = []
    for name, members in groups.items():
        x = sum(t["am_gap"] for t in members)
        y = sum(t["log_gap"] for t in members)
        families.append(dict(
            reference=ref, view=view, family=name, slower=len(members),
            AM_share_pct=100 * x / a, log_share_pct=100 * y / g,
            AM_penalty=x / weight, GM_factor=math.exp(y / weight),
            largest=max(members, key=lambda t: t["am_gap"])["id"],
        ))
    for x in rows:
        x.update(AM_share_pct=100 * x["am_gap"] / a if a else 0,
                 log_share_pct=100 * x["log_gap"] / g if g else 0)
    return summary, sorted(families, key=lambda t: -t["AM_share_pct"])


def string_results(med, workloads):
    # The supplied x86-64 Clang build enters the ordinary Clang comparison.
    # The i386 build has its own control and must not double the weight.
    group = [x for x in workloads if x["id"].startswith("Strings__")]
    scores, details = [], []
    for ref in (*REFS, "clang32"):
        rows = list(movements(med, group, ref, True))
        if rows:
            score, _ = table(ref, "strings", rows)
            scores.append(score)
            details.extend(rows)
    if scores:
        write("string-scores.tsv", scores)
        write("strings.tsv", details)


def category(row):
    if row["id"] in ENGINES:
        return "Engines"
    if row["family"] in {"Array and matrix loops", "Floating point and math"}:
        return "Numerical loops"
    if row["family"] in {"Containers, strings and allocation", "Branch-heavy strings"}:
        return "Strings and data structures"
    return "Integer control flow and calls"


def breakdown(ref, rows):
    # Use the same replay and shortcut policy on both sides of a suite
    # expansion. Each category uses its own denominator.
    groups = defaultdict(list)
    for row in rows:
        if not row["id"].startswith("Strings__"):
            groups["Before adding strings"].append(row)
        groups[category(row)].append(row)
        groups["Family / " + row["family"]].append(row)
    for name, members in sorted(groups.items()):
        yield table(ref, name, [r.copy() for r in members])[0]


def main(historical=False):
    workloads = list(read(ROOT / "workloads.tsv"))
    # Earlier reports used the weights in workloads.tsv. Keep each new
    # snapshot reproducible even when the engine priority changes again.
    weight_file = HERE / "engine-weight.txt"
    if weight_file.is_file() or not historical:
        engine_weight = int(weight_file.read_text()) if weight_file.is_file() else 20
        if engine_weight <= 0:
            raise ValueError("engine weight must be positive")
        for workload in workloads:
            if workload["id"] in ENGINES:
                workload["weight"] = engine_weight
    summaries, families, details, counters, categories = [], [], [], [], []
    med = samples(historical)
    if not historical:
        skipped = [w for w in workloads if w["id"] in SHORTCUTS]
        workloads = [w for w in workloads if w["id"] not in SHORTCUTS]
        separate = [
            dict(view=view, reason=SHORTCUTS[x["id"]], **x)
            for view in ("net", "whole") for ref in REFS
            for x in movements(med, skipped, ref, view == "net")
        ]
        if separate:
            write("shortcuts.tsv", separate)
        string_results(med, workloads)
    for ref in REFS:
        for view in ("ranked", "all_positive", "whole", "matched", "matched_positive"):
            rows = list(movements(med, workloads, ref, view != "whole"))
            if view in ("ranked", "matched"):
                rows = [x for x in rows if min(x["ir_cycles"], x["ref_cycles"]) >= 1_000_000]
            if view.startswith("matched"):
                rows = [x for x in rows if x["id"] != "qbench_asm"]
                if ref == "clang":
                    rows = [x for x in rows if x["clang_output_vs_pe"] == "yes"
                            and x["id"] != "BenchmarkGame__partialsums"]
            summary, grouped = table(ref, view, rows, historical=historical)
            if not historical and view == "matched":
                categories.extend(breakdown(ref, rows))
            summaries.append(summary)
            families.extend(grouped)
            if view == "ranked":
                buckets = defaultdict(list)
                for row in rows:
                    if row["ratio"] <= 1:
                        continue
                    if row["instruction_ratio"] is None:
                        kind = "Nonpositive net instructions"
                    elif row["instruction_ratio"] <= 1:
                        kind = "Higher CPI only"
                    elif row["cpi_ratio"] <= 1:
                        kind = "More instructions only"
                    else:
                        kind = "Both higher"
                    buckets[kind].append(row)
                for kind, items in buckets.items():
                    counters.append(dict(
                        reference=ref, counters=kind, slower=len(items),
                        AM_share_pct=sum(x["AM_share_pct"] for x in items),
                        log_share_pct=sum(x["log_share_pct"] for x in items),
                    ))
            if view in ("ranked", "whole", "all_positive"):
                details.extend(dict(view=view, **x) for x in sorted(
                    rows, key=lambda t: (-t["am_gap"], -t["ratio"])))
    write("scores.tsv", summaries)
    write("counters.tsv", counters)
    write("families.tsv", families)
    write("programs.tsv", details)
    if categories:
        write("categories.tsv", categories)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("snapshot", nargs="?", default=".",
                        help="directory of samples relative to rank.py")
    parser.add_argument("--historical", action="store_true",
                        help="reproduce older snapshots with the original replay and shortcuts")
    args = parser.parse_args()
    HERE = ROOT / args.snapshot
    main(args.historical)
