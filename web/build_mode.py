"""How a program's translated code was made, beside its module (build-wasm.sh runs it; issue 3013).

tc writes a function as Rust text or lowers it to LLVM IR (TC_IR), one by one, and says nothing in the
build's output where it falls back to Rust text. This reads what tc left in the program's crates and writes
<out>/<prog>.mode.json:

  mode         "ir": every function was lowered, but for hooked ones (TC_HOOK), which tc can't lower yet;
               "rust": none was; "mixed": some were
  modules      per crate the numbers of functions lowered (ir), left as Rust text (rust; null where tc made
               no functions, as for real-mode DOS code) and, of those, hooked (hooked)
  wasm_sha256  the finished module's: who reads this file can tell whether it belongs to the module beside it

deusex-web's publish/build.py puts it in build.json. A program without translated crates gets no file.

Usage: python3 web/build_mode.py <prog> <finished .wasm> <out dir> <crate dir>...
"""

import hashlib
import json
import os
import sys


def words(path):
    """The words of each line of one of tc's lists."""
    with open(path) as f:
        return [line.split() for line in f if line.strip() and not line.startswith("#")]


def crate(d):
    """A crate's numbers, or None if tc didn't write it."""
    funcs = os.path.join(d, "funcs.map")
    if os.path.isfile(os.path.join(d, "ir", "lowered.txt")):
        refused = words(os.path.join(d, "ir", "unlowered.txt"))
        lowered = {int(w[0], 16) for w in words(os.path.join(d, "ir", "lowered.txt"))}
        listed = lowered | {int(w[0], 16) for w in refused}
        # A function in neither list counts as Rust text: tc never said it lowered it.
        lost = sum(1 for w in words(funcs) if w[0] == "F" and int(w[1], 16) not in listed)
        return {"ir": len(lowered), "rust": len(refused) + lost, "hooked": sum(w[1:2] == ["hooked"] for w in refused)}
    if os.path.isfile(funcs):
        return {"ir": 0, "rust": sum(w[0] == "F" for w in words(funcs)), "hooked": 0}
    if os.path.exists(os.path.join(d, "src", "generated.rs")) or os.path.isdir(os.path.join(d, "src", "generated")):
        return {"ir": 0, "rust": None, "hooked": 0}
    return None


def mode(modules):
    if not any(m["ir"] for m in modules.values()):
        return "rust"
    return "ir" if all(m["rust"] == m["hooked"] for m in modules.values()) else "mixed"


def main():
    prog, wasm, out = sys.argv[1:4]
    modules = {}
    for d in sys.argv[4:]:
        m = crate(d)
        if m:
            modules[os.path.basename(d.rstrip("/"))] = m
    path = os.path.join(out, f"{prog}.mode.json")
    if not modules:
        if os.path.exists(path):
            os.remove(path)
        return
    with open(wasm, "rb") as f:
        digest = hashlib.sha256(f.read()).hexdigest()
    info = {"mode": mode(modules), "modules": modules, "wasm_sha256": digest}
    with open(path, "w") as f:
        json.dump(info, f, indent=1)
    ir, rust = sum(m["ir"] for m in modules.values()), [m["rust"] for m in modules.values()]
    print(f"{prog}: translated in {info['mode']} mode: {ir} functions through LLVM IR, "
          f"{sum(r or 0 for r in rust)} as Rust text{', and a crate without functions' if None in rust else ''}")


if __name__ == "__main__":
    main()
