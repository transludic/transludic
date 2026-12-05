"""Drop the zero-fill of .bss from a worker module's memory initialization (build-wasm.sh runs it).

With shared, imported memory, wasm-ld's __wasm_init_memory clears .bss with one memory.fill at
startup, since it can't assume the memory is fresh. Theseus' .bss is mostly the guest memory
(runtime memory.rs WASM_GUEST, e.g. 768 MB for Blood Money), so that fill wrote every page of it:
the whole guest became resident at startup, though a game touches far less of it. The page
always creates a new WebAssembly.Memory for a program (web/host.ts), which is zero by the spec,
so the fill does nothing but touch pages. This replaces it, in place, with three drops of its
operands: i32.const <bss start>, i32.const 0, i32.const <bss size>, memory.fill 0
(0xfc 0x0b 0x00) becomes the same consts and drop drop drop (0x1a 0x1a 0x1a).

The fill is found as that sequence with a size of at least 1 MB right after the memory.init of
the static data (__wasm_init_memory initializes .rodata, .data and .tdata, then clears .bss).
Exactly one must match, or the module is left alone with a warning.

Usage: python3 web/wasm_bss.py <module.wasm>
"""

import sys


def leb_u(d, p):
    r = s = 0
    while True:
        b = d[p]
        p += 1
        r |= (b & 0x7F) << s
        s += 7
        if b < 0x80:
            return r, p


def leb_s(d, p):
    r = s = 0
    while True:
        b = d[p]
        p += 1
        r |= (b & 0x7F) << s
        s += 7
        if b < 0x80:
            if b & 0x40:
                r -= 1 << s
            return r, p


def sections(d):
    p = 8
    while p < len(d):
        sid = d[p]
        size, q = leb_u(d, p + 1)
        yield sid, q, q + size
        p = q + size


def main():
    path = sys.argv[1]
    d = bytearray(open(path, "rb").read())
    code = next(((a, b) for sid, a, b in sections(d) if sid == 10), None)
    if code is None:
        print(f"{path}: no code section; left alone", file=sys.stderr)
        return
    found = []
    p = d.find(b"\xfc\x0b\x00", code[0], code[1])
    while p >= 0:
        # Walk back over i32.const <size>, i32.const 0, i32.const <start> (signed LEBs of at
        # most 5 bytes each): try every split that decodes to exactly this sequence.
        for size_len in range(1, 6):
            q = p - size_len - 1
            if d[q] != 0x41:
                continue
            size, e = leb_s(d, q + 1)
            if e != p or q < 3 or d[q - 2 : q] != b"\x41\x00":
                continue
            for start_len in range(1, 6):
                r = q - 2 - start_len - 1
                if d[r] != 0x41:
                    continue
                start, e = leb_s(d, r + 1)
                if e != q - 2:
                    continue
                # memory.init (0xfc 0x08 <segment> 0x00) shortly before: the static data's.
                if size >= 1 << 20 and d.find(b"\xfc\x08", r - 32, r) >= 0:
                    found.append((p, start & 0xFFFFFFFF, size & 0xFFFFFFFF))
        p = d.find(b"\xfc\x0b\x00", p + 1, code[1])
    if len(found) != 1:
        print(f"{path}: {len(found)} .bss fills found (want 1); left alone", file=sys.stderr)
        return
    p, start, size = found[0]
    d[p : p + 3] = b"\x1a\x1a\x1a"
    open(path, "wb").write(d)
    print(f"{path}: .bss fill at startup dropped ({size / 2**20:.1f} MB at {start:#x})")


main()
