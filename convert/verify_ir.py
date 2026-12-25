#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""What tc left of a program asked for in IR mode (TC_IR=all), checked before anything compiles.

tc writes a function it can't lower, or a whole module it won't, as Rust text and goes on, so a program asked
for in IR mode can be Rust text without a word. Here that is an error, but for the functions it was told to
leave: those with a hook (TC_HOOK), which it can't lower yet, cold ones (TC_KEEP_FUNCS) and those of the list
TC_IR_SKIP; they are counted. Then every IR file goes through LLVM's verifier, so all the bad ones are
named at once; cargo stops at the first, minutes into the build.

LLVM is the one that will compile the files: $TCIR_LLVM_BIN (the crates' build.rs takes it too), else the
llvm-tools of the nightly toolchain, which build-wasm.sh builds with.

Usage: convert/verify_ir.py <crate dir>...    Exit 0 only if every function is IR code and every file is good.
"""

import concurrent.futures
import os
import re
import subprocess
import sys

HOOK = re.compile(r"\bentry_hook\(ctx, 0x([0-9a-f]+)\)")
KINDS = (".ll", ".ll-x86_64", ".ll-aarch64", ".ll-wasm32")


def words(path):
    with open(path) as f:
        return [line.split() for line in f if line.strip() and not line.startswith("#")]


def hooks(crate):
    """The functions of a crate with an entry hook (TC_HOOK), from the Rust text tc's gen_hook wrote."""
    found = set()
    for dirpath, _, names in os.walk(os.path.join(crate, "src")):
        for n in names:
            if n.endswith(".rs"):
                with open(os.path.join(dirpath, n), errors="replace") as f:
                    found |= {int(a, 16) for line in f if "entry_hook(" in line for a in HOOK.findall(line)}
    return found


def told_to_leave(crate):
    """{function: why} for those tc was told not to lower."""
    left = {}
    cold = os.path.join(crate, "cold.funcs")
    for path, why in ((os.environ.get("TC_IR_SKIP"), "in TC_IR_SKIP"), (cold if os.path.exists(cold) else None, "cold")):
        if path:
            with open(path) as f:
                left |= {int(w[0], 16): why for line in f if (w := line.split("#")[0].split())}
    return left | dict.fromkeys(hooks(crate), "hooked")


def not_lowered(crate, left):
    """What is wrong with a crate's lists: its functions that are Rust text and weren't meant to be (why the
    others are goes to `left`), or no lists at all, or a function said to be lowered without its file."""
    ir = os.path.join(crate, "ir")
    try:
        functions = {int(w[1], 16) for w in words(os.path.join(crate, "funcs.map")) if w[0] == "F"}
        told = told_to_leave(crate)
        # tc leaves no lists for a module with nothing to lower, e.g. a DLL of resources.
        if not os.path.exists(ir) and not functions - set(told):
            left += [told[a] for a in functions]
            return []
        lowered = {int(w[0], 16) for w in words(os.path.join(ir, "lowered.txt"))}
        refused = {int(w[0], 16): " ".join(w[1:]) for w in words(os.path.join(ir, "unlowered.txt"))}
    except OSError as e:
        return [f"all of it is Rust text: no {e.filename}"]
    rust = sorted((functions | set(refused)) - lowered)
    left += [told[a] for a in rust if a in told]
    return ([f"{a:#x} is Rust text: {refused.get(a, 'tc names it nowhere')}" for a in rust if a not in told]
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
    left = []
    bad = [f"{os.path.basename(os.path.normpath(c))}: {w}" for c in crates for w in not_lowered(c, left)]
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
    print(f"IR check: ok: {len(files)} files"
          + "".join(f"; {left.count(why)} functions stay Rust text: {why}" for why in sorted(set(left))))
    return 0


if __name__ == "__main__":
    sys.exit(main())
