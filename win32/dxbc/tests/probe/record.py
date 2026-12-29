#!/usr/bin/env python3
"""record.py prepare <what> <work dir> [<folder>], then run.py on the work directory, then
record.py keep <what> <work dir>: Microsoft's answers for this crate's tests.

  hlsl    compiles tests/hlsl; keep puts containers, text and reflection into tests/data/shaders
  hand    prints the tokens of tests/data/hand.txt; keep writes the file again with the text
  corpus  prints and reflects the containers in <folder>; the work directory is what
          tests/corpus.rs wants as THESEUS_DXBC_CORPUS_TEXT

The first line of each HLSL file has its target, entry point and D3DCOMPILE_* flags."""
import math
import os
import shutil
import struct
import sys

TESTS = os.path.dirname(os.path.dirname(os.path.realpath(__file__)))
HAND = os.path.join(TESTS, "data/hand.txt")
MASK = 0xffffffff


def transform(state, block):
    """RFC 1321's."""
    x, (a, b, c, d) = struct.unpack("<16I", block), state
    shifts = [7, 12, 17, 22] * 4 + [5, 9, 14, 20] * 4 + [4, 11, 16, 23] * 4 + [6, 10, 15, 21] * 4
    for i in range(64):
        f, g = [((b & c) | (~b & d), i), ((d & b) | (~d & c), 5 * i + 1),
                (b ^ c ^ d, 3 * i + 5), (c ^ (b | (~d & MASK)), 7 * i)][i // 16]
        f = (f + a + int(abs(math.sin(i + 1)) * 2**32) + x[g % 16]) & MASK
        a, d, c, b = d, c, b, (b + (f << shifts[i] | f >> 32 - shifts[i])) & MASK
    return [(p + q) & MASK for p, q in zip(state, (a, b, c, d))]


def checksum(data):
    """As src/checksum.rs explains; the DLL prints nothing without it."""
    state, whole = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], len(data) // 64 * 64
    first, rest = struct.pack("<I", len(data) * 8 & MASK), data[whole:] + b"\x80"
    end = struct.pack("<I", (len(data) * 2 | 1) & MASK)
    if len(rest) <= 56:
        tail = (first + rest).ljust(60, b"\0") + end
    else:
        tail = rest.ljust(64, b"\0") + first.ljust(60, b"\0") + end
    for i in range(0, whole, 64):
        state = transform(state, data[i:i + 64])
    for i in range(0, len(tail), 64):
        state = transform(state, tail[i:i + 64])
    return struct.pack("<4I", *state)


def container(stage, major, minor, tokens):
    number = ["ps", "vs", "gs", "hs", "ds", "cs"].index(stage)
    words = [number << 16 | major << 4 | minor, len(tokens) + 2] + tokens
    none = struct.pack("<II", 0, 8)
    chunks = [(b"ISGN", none), (b"OSGN", none),
              (b"SHEX" if major == 5 else b"SHDR", struct.pack(f"<{len(words)}I", *words))]
    table, body = [], b""
    for tag, data in chunks:
        table.append(32 + 4 * len(chunks) + len(body))
        body += tag + struct.pack("<I", len(data)) + data
    size = 32 + 4 * len(chunks) + len(body)
    rest = struct.pack("<6I", 1, size, len(chunks), *table) + body
    return b"DXBC" + checksum(rest) + rest


def sections():
    """hand.txt's lines, each program with the numbers of the ones it is made of."""
    lines, out, now = open(HAND).read().splitlines(), [], None
    for n, line in enumerate(lines):
        if line.startswith("["):
            stage, major, minor, *whole = line.strip("[]").split()
            now = (stage, int(major), int(minor))
            if whole:
                out.append((now, []))
        elif not line.startswith("#"):
            if whole:
                out[-1][1].append(n)
            else:
                out.append((now, [n]))
    return lines, out


def tokens(line):
    return [int(word, 16) for word in line.split("|")[0].split()]


def printed(path):
    """The program's lines, an immediate constant buffer's rows as one."""
    out = []
    for line in open(path, encoding="latin-1").read().splitlines():
        if line.startswith(" " * 30 + "{"):
            out[-1] += "\\n" + line
        elif line and not line.startswith("//"):
            out.append(line)
    return out[1:]


def prepare(what, work, folder=None):
    os.makedirs(work, exist_ok=True)
    jobs = []
    if what == "hlsl":
        for name in sorted(os.listdir(os.path.join(TESTS, "hlsl"))):
            source = os.path.join(TESTS, "hlsl", name)
            shutil.copy(source, work)
            _, target, entry, flags = open(source).readline().split()
            jobs.append(["C", name[:-5], target, entry, flags, name])
    elif what == "hand":
        lines, programs = sections()
        for n, (model, numbers) in enumerate(programs):
            data = container(*model, sum((tokens(lines[i]) for i in numbers), []))
            open(os.path.join(work, f"h{n}.dxbc"), "wb").write(data)
            jobs.append(["D", f"h{n}", f"h{n}.dxbc"])
    else:
        names = sorted(f for f in os.listdir(folder) if f.endswith(".dxbc"))
        index = [(f"c{n:05}", name) for n, name in enumerate(names)]
        with open(os.path.join(work, "index.txt"), "w") as f:
            f.writelines(f"{short}\t{name}\n" for short, name in index)
        for short, name in index:
            path = os.path.relpath(os.path.join(folder, name), work).replace("/", "\\")
            jobs.append(["D", short, path])
    with open(os.path.join(work, "jobs.txt"), "w") as f:
        f.writelines("\t".join(job) + "\n" for job in jobs)


def keep(what, work):
    if what == "hlsl":
        to = os.path.join(TESTS, "data/shaders")
        for name in os.listdir(work):
            if name.endswith((".dxbc", ".asm", ".refl")):
                shutil.copy(os.path.join(work, name), to)
    elif what == "hand":
        lines, programs = sections()
        for n, (_, numbers) in enumerate(programs):
            text = printed(os.path.join(work, f"h{n}.asm"))
            if len(text) != len(numbers):
                raise SystemExit(f"h{n}: {len(text)} lines for {len(numbers)} opcodes")
            for i, line in zip(numbers, text):
                lines[i] = lines[i].split("|")[0] + "|" + (line if len(numbers) > 1 else line.lstrip(" "))
        open(HAND, "w").write("\n".join(lines) + "\n")


if __name__ == "__main__":
    if len(sys.argv) < 4 or sys.argv[1] not in ("prepare", "keep"):
        raise SystemExit(__doc__)
    globals()[sys.argv[1]](*sys.argv[2:])
