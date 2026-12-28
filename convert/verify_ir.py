#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What tc made of a program, checked before anything compiles.

tc refuses a function it can't lower to LLVM IR and goes on: that function runs in the interpreter, many times
slower, and tc says so only in the crate's ir/unlowered.txt. Here that is an error. Then every IR file goes
through LLVM's verifier, so all the bad ones are named at once; cargo stops at the first, minutes into the build.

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
    """What is wrong with a crate's lists: its functions that have no IR code, or no lists at all, or a
    function said to be lowered without its file."""
    ir, funcs = os.path.join(crate, "ir"), os.path.join(crate, "funcs.map")
    try:
        # (tc writes no funcs.map for real-mode DOS code, and no ir/ for a module without code, e.g. a DLL of resources.)
        functions = {int(w[1], 16) for w in words(funcs) if w[0] == "F"} if os.path.exists(funcs) or not os.path.exists(ir) else set()
        if not os.path.exists(ir) and not functions:
            return []
        lowered = {int(w[0], 16) for w in words(os.path.join(ir, "lowered.txt"))}
        refused = {int(w[0], 16): " ".join(w[1:]) for w in words(os.path.join(ir, "unlowered.txt"))}
    except OSError as e:
        return [f"none of it is IR code: no {e.filename}"]
    return ([f"{a:#x} is not IR code: {refused.get(a, 'tc names it nowhere')}" for a in sorted((functions | set(refused)) - lowered)]
            + [f"{a:#x} is lowered, and there is no ir/t_{a:x}.ll" for a in sorted(lowered)
               if not os.path.isfile(os.path.join(ir, f"t_{a:x}.ll"))])


def llvm_opt():
    if os.environ.get("TCIR_LLVM_BIN"):
        return os.path.join(os.environ["TCIR_LLVM_BIN"], "opt")
    def rustc(*args):
        try:
            p = subprocess.run(["rustc", "+nightly", *args], capture_output=True, text=True)
        except OSError as e:
            sys.exit(f"IR check: FAILED: rustc: {e.strerror}")
        if p.returncode:
            sys.exit(f"IR check: FAILED: rustc +nightly: {(p.stderr.strip().splitlines() or ['no message'])[0]}")
        return p.stdout
    host = next(line.split()[1] for line in rustc("-vV").splitlines() if line.startswith("host:"))
    return os.path.join(rustc("--print", "sysroot").strip(), "lib", "rustlib", host, "bin", "opt")


def main():
    crates = sys.argv[1:]
    if not crates:
        sys.exit(__doc__)
    bad = [f"{os.path.basename(os.path.normpath(c))}: {w}" for c in crates for w in not_lowered(c)]
    for w in bad[:40]:
        print(f"  {w}", flush=True)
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
        broken = [w for w in pool.map(verify, files) if w]
    for w in broken[:40]:
        print(f"  {w}")
    if bad or broken or not files:
        print(f"IR check: FAILED: {len(bad) + len(broken)} functions or files, of {len(files)} files")
        return 1
    print(f"IR check: ok: {len(files)} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
