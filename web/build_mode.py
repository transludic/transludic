"""How a program's translated code was made, beside its module (build-wasm.sh runs it; issue 3013).

tc lowers functions to LLVM IR, and one that it refuses runs in the interpreter without a word in the build's
output. A crate can also still be the Rust text of a tc from before IR mode (the examples kept under out/).
This reads what tc left in the program's crates and writes <out>/<prog>.mode.json:

  mode         "ir": every function was lowered; "rust": all is Rust text; "mixed": anything else
  modules      per crate the numbers of functions lowered (ir), refused (interpreted) and left as Rust text
               (rust; null where there is no list of them)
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
    funcs = os.path.join(d, "funcs.map")  # (none for real-mode DOS code)
    functions = {int(w[1], 16) for w in words(funcs) if w[0] == "F"} if os.path.isfile(funcs) else None
    if os.path.isfile(os.path.join(d, "ir", "lowered.txt")):
        lowered, refused = ({int(w[0], 16) for w in words(os.path.join(d, "ir", f"{n}.txt"))} for n in ("lowered", "unlowered"))
        # A function in neither list counts as refused: tc never said it lowered it.
        return {"ir": len(lowered), "interpreted": len(((functions or set()) | refused) - lowered), "rust": 0}
    if functions is not None:  # Rust text, or a module without code (a DLL of resources)
        return {"ir": 0, "interpreted": 0, "rust": len(functions)}
    if os.path.exists(os.path.join(d, "src", "generated.rs")) or os.path.isdir(os.path.join(d, "src", "generated")):
        return {"ir": 0, "interpreted": 0, "rust": None}
    return None


def mode(modules):
    if not any(m["interpreted"] or m["rust"] != 0 for m in modules.values()):
        return "ir"
    return "mixed" if any(m["ir"] or m["interpreted"] for m in modules.values()) else "rust"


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
    ir, slow, rust = ([m[k] for m in modules.values()] for k in ("ir", "interpreted", "rust"))
    print(f"{prog}: translated in {info['mode']} mode: {sum(ir)} functions through LLVM IR, {sum(slow)} interpreted, "
          f"{sum(r or 0 for r in rust)} as Rust text{', and a crate without a list' if None in rust else ''}")


if __name__ == "__main__":
    main()
