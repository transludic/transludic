"""Check a finished module's translated functions against the frame its crates measured
(build-wasm.sh runs it; issue 3001).

A browser's first tier gives every parameter and declared local of a wasm function a stack slot,
live or not, so a worker's stack holds only so many nested translated calls (Safari: about 24,500
slots). In tc's IR mode each generated crate measures the largest frame of the objects it links
(tc/src/codegen/tcir_build.rs wasm_frame) and carries it in the custom section "tcir.frame", four
bytes per crate; at start the page bounds nested calls by the largest (winapi program.rs
web_depth_limit). That number is measured before the link, wasm-bindgen and wasm-opt, and covers
neither the crate's functions left in Rust mode nor its Rust wrappers. So this reads the module
that will run: the largest frame among its translated functions (IR functions by their names,
t_/tg_/tr_/tm_/tcc_/x87_slow_ and an address; Rust ones by `::generated::`) must be within an eighth of
what the bound is computed from, the larger of the crates' number and FRAME_MIN. The bound keeps
a third of the stack in reserve, which covers that eighth (wasm-opt merging a helper into its
only caller).

A module without IR functions and without a measured frame (Rust mode) passes unread.

Usage: python3 web/wasm_frames.py <module.wasm>
Prints the largest translated frame; exit status 1 when the check fails.
"""

import re
import sys

# The frame a program is taken to have at least (winapi program.rs WEB_FRAME_MIN; a test there
# reads this line).
FRAME_MIN = 128

IR_NAME = re.compile(r"^(t|tg|tr|tm|tcc|x87_slow)_[0-9a-f]+(_|$)")


def leb(d, p):
    r = s = 0
    while True:
        b = d[p]
        p += 1
        r |= (b & 0x7F) << s
        s += 7
        if b < 0x80:
            return r, p


def sections(d):
    p = 8
    while p < len(d):
        sid = d[p]
        size, q = leb(d, p + 1)
        yield sid, q, q + size
        p = q + size


def skip_limits(d, p):
    flags = d[p]
    _, p = leb(d, p + 1)
    if flags & 1:
        _, p = leb(d, p)
    return p


def read(d):
    """(frames by function index, names by function index, the crates' frames or None)."""
    if d[:8] != b"\0asm\x01\0\0\0":
        raise ValueError("not a wasm module")
    params, funcs, imported, frames, names, noted = [], [], 0, {}, {}, None
    for sid, p, end in sections(d):
        if sid == 1:
            n, p = leb(d, p)
            for _ in range(n):
                if d[p] != 0x60:
                    raise ValueError("a type that isn't a function's")
                count, p = leb(d, p + 1)
                if any(t < 0x6F for t in d[p : p + count]):
                    raise ValueError("a parameter type of more than one byte")
                params.append(count)
                results, p = leb(d, p + count)
                p += results
        elif sid == 2:
            n, p = leb(d, p)
            for _ in range(n):
                for _ in range(2):
                    size, p = leb(d, p)
                    p += size
                kind = d[p]
                p += 1
                if kind == 0:
                    _, p = leb(d, p)
                    imported += 1
                elif kind == 1:
                    p = skip_limits(d, p + 1)
                elif kind == 2:
                    p = skip_limits(d, p)
                elif kind == 3:
                    p += 2
                elif kind == 4:
                    _, p = leb(d, p + 1)
                else:
                    raise ValueError(f"import kind {kind}")
        elif sid == 3:
            n, p = leb(d, p)
            for _ in range(n):
                t, p = leb(d, p)
                funcs.append(t)
        elif sid == 10:
            n, p = leb(d, p)
            if n != len(funcs):
                raise ValueError("code and function sections differ")
            for i, t in enumerate(funcs):
                size, p = leb(d, p)
                body = p + size
                frame = params[t]
                groups, p = leb(d, p)
                for _ in range(groups):
                    count, p = leb(d, p)
                    frame += count
                    p += 1
                frames[imported + i] = frame
                p = body
        elif sid == 0:
            size, p = leb(d, p)
            name = bytes(d[p : p + size])
            p += size
            if name == b"tcir.frame":
                noted = [int.from_bytes(d[q : q + 4], "little") for q in range(p, end - 3, 4)]
            elif name == b"name":
                while p < end:
                    sub = d[p]
                    size, p = leb(d, p + 1)
                    if sub == 1:
                        q = p
                        n, q = leb(d, q)
                        for _ in range(n):
                            index, q = leb(d, q)
                            length, q = leb(d, q)
                            names[index] = bytes(d[q : q + length]).decode("utf-8", "replace")
                            q += length
                    p += size
    return frames, names, noted


def check(path):
    """(exit status, message)."""
    d = open(path, "rb").read()
    try:
        frames, names, noted = read(d)
    except (ValueError, IndexError) as e:
        if b"tcir.frame" in d:
            return 1, f"can't be read ({e}), and its crates measured frames"
        return 0, None
    ir = [i for i, n in names.items() if IR_NAME.match(n) and i in frames]
    measured = max(noted, default=0) if noted else 0
    if not ir and not measured:
        return 0, None
    if not measured:
        return 1, (
            f"{len(ir)} IR functions (e.g. {names[ir[0]]}) but no crate measured a frame "
            '(no "tcir.frame" section, or only zeros): the page would bound nested calls blind'
        )
    translated = ir + [i for i, n in names.items() if "::generated::" in n and i in frames]
    if not translated:
        return 1, f"crates measured a frame of {measured}, but no translated function has a name"
    largest = max(translated, key=lambda i: frames[i])
    basis = max(measured, FRAME_MIN)
    text = (
        f"largest translated frame {frames[largest]} ({names[largest]}); "
        f"crates measured {measured}, bound computed from {basis}"
    )
    if frames[largest] * 8 > basis * 9:
        return 1, text + ": more than an eighth over, nested calls could overflow a worker's stack"
    return 0, text


def main():
    path = sys.argv[1]
    status, text = check(path)
    if text:
        print(f"{path}: {text}", file=sys.stderr if status else sys.stdout)
    sys.exit(status)


if __name__ == "__main__":
    main()
