#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What tc left of a program asked for in IR mode (TC_IR=all), checked before anything compiles.

tc writes a function it can't lower, or a whole module it won't, as Rust text and goes on, so a program asked
for in IR mode can be Rust text without a word. Here that is an error, but for functions the recipe hooks
(TC_HOOK), which tc can't lower yet. Then every IR file goes through LLVM's verifier, so all the bad ones are
named at once; cargo stops at the first, minutes into the build.

LLVM is the one that will compile the files: $TCIR_LLVM_BIN (the crates' build.rs takes it too), else the
llvm-tools of the nightly toolchain, which build-wasm.sh builds with.

Usage: convert/verify_ir.py <crate dir>...    Exit 0 only if every function is IR code and every file is good.
"""

import concurrent.futures
import os
import subprocess
import sys

KINDS = (".ll", ".ll-x86_64", ".ll-aarch64", ".ll-wasm32")


def words(path):
    with open(path) as f:
        return [line.split() for line in f if line.strip() and not line.startswith("#")]


def not_lowered(crate):
    """What is wrong with a crate's lists: its functions that are Rust text, or no lists at all."""
    try:
        functions = {int(w[1], 16) for w in words(os.path.join(crate, "funcs.map")) if w[0] == "F"}
        lowered = {int(w[0], 16) for w in words(os.path.join(crate, "ir", "lowered.txt"))}
        refused = {int(w[0], 16): " ".join(w[1:]) for w in words(os.path.join(crate, "ir", "unlowered.txt"))}
    except OSError as e:
        return [f"all of it is Rust text: no {e.filename}"]
    why = {a: refused.get(a, "tc names it nowhere") for a in (functions | set(refused)) - lowered}
    return [f"{a:#x} is Rust text: {w}" for a, w in sorted(why.items()) if w.split()[:1] != ["hooked"]]


def llvm_opt():
    if os.environ.get("TCIR_LLVM_BIN"):
        return os.path.join(os.environ["TCIR_LLVM_BIN"], "opt")
    def rustc(*args):
        return subprocess.run(["rustc", "+nightly", *args], capture_output=True, text=True, check=True).stdout
    host = next(line.split()[1] for line in rustc("-vV").splitlines() if line.startswith("host:"))
    return os.path.join(rustc("--print", "sysroot").strip(), "lib", "rustlib", host, "bin", "opt")


def main():
    crates = sys.argv[1:]
    if not crates:
        sys.exit(__doc__)
    bad = [f"{os.path.basename(os.path.normpath(c))}: {w}" for c in crates for w in not_lowered(c)]
    files = [os.path.join(c, "ir", n) for c in crates if os.path.isdir(os.path.join(c, "ir"))
             for n in sorted(os.listdir(os.path.join(c, "ir"))) if n.endswith(KINDS)]
    opt = llvm_opt()
    if not os.access(opt, os.X_OK):
        sys.exit(f"IR check: FAILED: no {opt} (rustup component add llvm-tools --toolchain nightly)")

    def verify(path):
        p = subprocess.run([opt, "-passes=verify", "-disable-output", path], stdin=subprocess.DEVNULL,
                           stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors="replace")
        return None if p.returncode == 0 else f"{path}: {(p.stderr.strip().splitlines() or ['no message'])[0][:300]}"

    with concurrent.futures.ThreadPoolExecutor(min(16, os.cpu_count() or 4)) as pool:
        bad += [w for w in pool.map(verify, files) if w]
    for w in bad[:40]:
        print(f"  {w}")
    if bad or not files:
        print(f"IR check: FAILED: {len(bad)} functions or files, of {len(files)} files")
        return 1
    print(f"IR check: ok: {len(files)} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
