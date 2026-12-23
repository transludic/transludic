#!/usr/bin/env python3
"""Count instructions in corresponding optimized LLVM blocks.

Supply three FILE:FUNCTION_FRAGMENT:BLOCK selectors, in order for Rust,
tc before, and tc after. Accept .ll or .bc with llvm-dis on PATH. Use
a unique function fragment. The block is an LLVM label without '%' or ':'.
"""
import argparse
import csv
from pathlib import Path
import re
import subprocess
import sys


def select(selector):
    name, symbol, label = selector.rsplit(":", 2)
    path = Path(name)
    if path.suffix == ".bc":
        ir = subprocess.check_output(["llvm-dis", path, "-o", "-"], text=True)
    else:
        ir = path.read_text()
    matches = []
    for fn in re.finditer(r"^define [^\n]*?@([^ (]+)\(.*?^\}", ir, re.M | re.S):
        if symbol not in fn[1]:
            continue
        blocks = re.split(r"^([\w.$-]+):[^\n]*\n", fn[0], flags=re.M)
        matches.extend(body for key, body in zip(blocks[1::2], blocks[2::2]) if key == label)
    if len(matches) != 1:
        raise ValueError(f"{selector} matched {len(matches)} blocks")
    return matches[0]


def counts(text):
    def count(pattern):
        return len(re.findall(pattern, text))

    result = {}
    for op in ("fmul", "fadd", "fdiv", "mul", "sitofp|uitofp"):
        name = "int_to_fp" if "|" in op else op
        # Count operations, not lanes. All FP vectors here are two doubles.
        stem = rf" = (?:{op}) (?:nneg )?"
        result[name] = count(stem + r"(?:double|i32) ")
        result[name + "_x2"] = count(stem + r"<2 x (?:double|i32)> ")
    result["quiet"] = count(r"@llvm\.canonicalize\.f64\(")
    result["loads"] = count(r" = load ")
    result["stores"] = count(r"\n  store ")
    result["branches"] = count(r"\n  br i1 ")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("program")
    parser.add_argument("blocks", nargs=3, metavar="FILE:FUNCTION_FRAGMENT:BLOCK")
    args = parser.parse_args()
    writer = None
    for version, spec in zip(("main", "before", "after"), args.blocks):
        row = dict(program=args.program, version=version)
        row["function"], row["block"] = spec.rsplit(":", 2)[1:]
        row.update(counts(select(spec)))
        if writer is None:
            writer = csv.DictWriter(sys.stdout, list(row), delimiter="\t", lineterminator="\n")
            writer.writeheader()
        writer.writerow(row)


if __name__ == "__main__":
    main()
