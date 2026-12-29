#!/usr/bin/env python3
"""run.py <work dir> [--dll <Microsoft DLL>]: run d3dcompiler.c on <work dir>/jobs.txt.

Writes a copy of the probe with its environment lines into the work directory and hands that to
deusex-web's tools/wine_probe.py, which builds it as a 64-bit program and runs it under Wine 12.
Without --dll no DLL is loaded: only E jobs (file copies) work. The DLL must be the one file whose
Microsoft signature was verified (SHA256 below); any other is refused before
anything runs. Run it through tools/smokeq.sh.
WINE_PROBE has to name wine_probe.py; without it nothing runs."""
import hashlib
import os
import subprocess
import sys


# D3DCompiler_43.dll 9.29.952.3111, x64, from Microsoft's JUN2010_D3DCompiler_43_x64.cab (2526056 bytes).
SHA256 = "44c3a7e330b54a35a9efa015831392593aa02e7da1460be429d17c3644850e8a"


def main():
    args, dll = sys.argv[1:], None
    if "--dll" in args:
        i = args.index("--dll")
        dll = os.path.realpath(args[i + 1])
        del args[i:i + 2]
    if len(args) != 1:
        raise SystemExit(__doc__)
    tool = os.environ.get("WINE_PROBE")
    if not tool:
        raise SystemExit("skipped: WINE_PROBE isn't set; it names deusex-web's tools/wine_probe.py")
    work = os.path.realpath(args[0])
    here = os.path.dirname(os.path.realpath(__file__))
    head = [f"// probe-env: DXBC_DIR={win(work)}"]
    if dll:
        digest = hashlib.sha256(open(dll, "rb").read()).hexdigest()
        if digest != SHA256:
            raise SystemExit(f"refused: {dll} has sha256 {digest}, not the verified {SHA256}")
        head.append(f"// probe-env: DXBC_DLL={win(dll)}")
        # Without d3dcompiler_43=n Wine loads its own DLL of that name in place of the file (the probe
        # notices and stops). The rest is wine_probe.py's own setting, which this line replaces; its
        # --native takes no 64-bit program.
        head.append("// probe-env: WINEDLLOVERRIDES=winemenubuilder.exe=d;mscoree=d;mshtml=d;winedbg.exe=d;d3dcompiler_43=n")
    src = os.path.join(work, "d3dcompiler_run.c")
    with open(src, "w") as f:
        f.write("\n".join(head) + "\n" + open(os.path.join(here, "d3dcompiler.c")).read())
    rc = subprocess.run([sys.executable, tool, src], env=dict(os.environ, PROBE_64="1")).returncode
    out = os.path.join(work, "d3dcompiler_run.w64.wine.txt")
    if dll and os.path.exists(out):  # "wine" in the name stands for the DLL that answers
        os.replace(out, os.path.join(work, "d3dcompiler_run.ms.txt"))
        out = os.path.join(work, "d3dcompiler_run.ms.txt")
    if os.path.exists(out):
        if dll:
            with open(out, "a") as f:
                f.write(f"# sha256 {digest} {os.path.basename(dll)}\n")
        print(open(out).read(), end="")
    if dll:
        for name in (l.split("\t")[1] for l in open(os.path.join(work, "jobs.txt")) if l.startswith("C")):
            path = os.path.join(work, name + ".refl")
            if os.path.exists(path):
                creator = open(path, encoding="latin-1").readline()
                if not creator.startswith("creator Microsoft (R) HLSL Shader Compiler"):
                    raise SystemExit(f"refused: {name} comes from another compiler: {creator}")
    return rc


def win(path):
    """The path as Wine's Z: drive has it."""
    return "Z:" + path.replace("/", "\\")


if __name__ == "__main__":
    sys.exit(main())
