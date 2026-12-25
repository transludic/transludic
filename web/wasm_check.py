#!/usr/bin/env python3
"""What wasm-ld links with only a warning, in a linked program module (deusex-web issue 2957).

A tc IR-mode build (TC_IR) links objects llc made from LLVM text beside the ones rustc made. Two
things can then go wrong that neither tool stops on, and that an x86-64 build never shows:

- A function called with one signature and defined with another (a `declare` in the LLVM text
  that differs from the runtime's Rust function, or the other way round). x86-64 runs such a call.
  wasm-ld warns, which cargo doesn't show for a link that succeeds, and puts a stub in the call's
  place that traps when it runs; the stub is named `signature_mismatch:<function>`. Any function
  of such a name fails the check. A module without function names can't be checked, and fails.
- llc is given its features on its command line (tc tcir_build.rs), rustc its own (build-wasm.sh).
  The linked module's target_features section lists the union: every one of them must be a feature
  the page's browsers have (ALLOWED), so a feature only the IR objects use (relaxed SIMD,
  exception handling) is found at the build and not as a module Safari refuses.

Usage: python3 web/wasm_check.py <linked.wasm> [--features-of <other.wasm>]

build-wasm.sh runs it on the module cargo links (before wasm-bindgen), for IR-mode builds only.
--features-of: the features must also equal the other module's (the same program built in Rust
mode). Prints one line. Exit status 0: nothing found; 1: a finding; 2: not a module it can read.
"""
import sys

# What a Rust-mode build of a program has today (rustc's defaults for wasm32-unknown-unknown plus
# build-wasm.sh's atomics and simd128), plus tail-call (enabled by tc's Config::wasm_bodies for
# register-call IR bodies), all of them in every browser the page supports. Baseline set read from
# the linked modules of benchfn, benchfnt, pathsf and threadsf built by build-wasm.sh with rustc
# 1.102.0-nightly (2be539647 2026-11-29, LLVM 23.1.6), 2026-12-23; the IR builds' llc was the same
# toolchain's. A new toolchain default shows up here as a failed IR build: add it once the
# browsers have it.
#
# tail-call (return_call / return_call_indirect):
#   Chrome 112 (April 2023, Chrome Platform Status wasm-tail-call-optimization / chromestatus.com),
#   Firefox 121 (December 2023, MDN Firefox 121 for developers / developer.mozilla.org),
#   Safari 18.2 (December 2024, Apple Safari 18.2 Release Notes / developer.apple.com, webkit.org).
ALLOWED = frozenset((
    "atomics", "bulk-memory", "bulk-memory-opt", "call-indirect-overlong", "multivalue",
    "mutable-globals", "nontrapping-fptoint", "reference-types", "sign-ext", "simd128",
    "tail-call",
))
MISMATCH = b"signature_mismatch:"


def leb(b, at):
    value = shift = 0
    while True:
        byte = b[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if not byte & 0x80:
            return value, at


def name(b, at):
    n, at = leb(b, at)
    if at + n > len(b):
        raise ValueError("a name runs past the end")
    return b[at:at + n], at + n


def read(path):
    """(the mismatch stubs' names, the features or None, how many functions have names)."""
    with open(path, "rb") as f:
        b = f.read()
    if b[:8] != b"\0asm\1\0\0\0":
        raise ValueError("not a wasm module")
    at, mismatches, features, functions = 8, [], None, 0
    while at < len(b):
        section = b[at]
        size, at = leb(b, at + 1)
        end = at + size
        if end > len(b):
            raise ValueError("a section runs past the end")
        if section == 0:
            kind, p = name(b, at)
            if kind == b"name":
                while p < end:
                    sub = b[p]
                    n, p = leb(b, p + 1)
                    if sub == 1:
                        functions, q = leb(b, p)
                        # The names one by one only where a stub's is among them: a game's module
                        # has a million.
                        if b.find(MISMATCH, q, p + n) >= 0:
                            for _ in range(functions):
                                _, q = leb(b, q)
                                f, q = name(b, q)
                                if f.startswith(MISMATCH):
                                    mismatches.append(f.decode("utf-8", "replace"))
                    p += n
            elif kind == b"target_features":
                count, p = leb(b, p)
                features = set()
                for _ in range(count):
                    prefix = chr(b[p])
                    f, p = name(b, p + 1)
                    f = f.decode("utf-8", "replace")
                    # '+': used. Anything else ('-': disallowed, '=': required) is named whole.
                    features.add(f if prefix == "+" else prefix + f)
        at = end
    return mismatches, features, functions


def main(args):
    other = None
    if "--features-of" in args:
        k = args.index("--features-of")
        if k + 1 >= len(args):
            print(__doc__, file=sys.stderr)
            return 2
        other = args[k + 1]
        args = args[:k] + args[k + 2:]
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    path = args[0]
    try:
        mismatches, features, functions = read(path)
    except (OSError, ValueError, IndexError) as e:
        print(f"wasm_check: {path}: {e}", file=sys.stderr)
        return 2
    want = None
    if other is not None:
        try:
            want = read(other)[1]
        except (OSError, ValueError, IndexError) as e:
            print(f"wasm_check: {other}: {e}", file=sys.stderr)
            return 2
    bad = []
    if functions == 0:
        bad.append("no function names: a stripped module can't be checked for mismatched signatures")
    if mismatches:
        shown = ", ".join(m[len(MISMATCH):] for m in sorted(mismatches)[:8])
        bad.append(f"{len(mismatches)} functions are called with a signature they aren't defined with "
                   f"(each call traps): {shown}{', ...' if len(mismatches) > 8 else ''}")
    if features is None:
        bad.append("no target_features section")
    else:
        extra = sorted(features - ALLOWED)
        if extra:
            bad.append("features outside the allowed list (to allow one, add it to ALLOWED in "
                       "web/wasm_check.py, once every browser the page supports has it): "
                       + " ".join(extra))
        if other is not None and want is None:
            bad.append(f"{other} has no target_features section")
        elif want is not None and features != want:
            bad.append(f"features differ from {other}'s: more {sorted(features - want)}, fewer {sorted(want - features)}")
    listed = " ".join(sorted(features)) if features else "none"
    print(f"wasm_check: {path}: {functions} named functions, {len(mismatches)} mismatched signatures, "
          f"features {listed}: {'FAILED: ' + '; '.join(bad) if bad else 'ok'}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
