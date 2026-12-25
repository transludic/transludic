#!/usr/bin/env python3
"""Tests for web/wasm_requests.py LEB128 encodings (P33).

For values below 0x80000000 whose top encoded 7-bit chunk has bit 0x40 set
(such as 0x100000), the short signed LEB128 needs an extra 0x00 byte so it
does not sign-extend negatively, unlike the short unsigned LEB128.
"""
import importlib.util
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("wasm_requests.py")
SPEC = importlib.util.spec_from_file_location("wasm_requests", SCRIPT)
wasm_requests = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(wasm_requests)


def uleb(n):
    out = []
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | 0x80 if n else b)
        if not n:
            return bytes(out)


def sleb(n):
    if n >= (1 << 31):
        n -= 1 << 32
    out = []
    while True:
        b = n & 0x7F
        n >>= 7
        if (n == 0 and not (b & 0x40)) or (n == -1 and (b & 0x40)):
            out.append(b)
            return bytes(out)
        out.append(b | 0x80)


def wasm_with_const_loop(addr):
    """Minimal wasm module with a plain load of `addr` via i32.const inside a silent loop."""
    def section(sec_id, body):
        return bytes([sec_id]) + uleb(len(body)) + body

    def vec(items):
        return uleb(len(items)) + b"".join(items)

    def name(s):
        b = s.encode("utf-8")
        return uleb(len(b)) + b

    # loop (i32.const addr; i32.load align=2 offset=0; br_if 0) end
    body = (
        bytes([0x03, 0x40, 0x41])
        + sleb(addr)
        + bytes([0x28, 0x02, 0x00, 0x0D, 0x00, 0x0B, 0x0B])
    )
    fn = bytes([0x00]) + body  # 0 local decls
    fn = uleb(len(fn)) + fn

    return b"".join([
        b"\0asm\1\0\0\0",
        section(1, vec([bytes([0x60, 0x00, 0x00])])),
        section(2, vec([name("env") + name("memory") + bytes([0x02, 0x00, 0x01])])),
        section(3, vec([bytes([0x00])])),
        section(6, vec([bytes([0x7F, 0x00, 0x41]) + sleb(addr) + bytes([0x0B])])),
        section(7, vec([
            name("f") + bytes([0x00, 0x00]),
            name("tcir_safepoint_requests") + bytes([0x03, 0x00]),
        ])),
        section(10, vec([fn])),
    ])


class TestEncodings(unittest.TestCase):
    def test_0x100000_signed_leb_included(self):
        # 0x100000 = 1 << 20:
        # unsigned LEB128 is 3 bytes: 80 80 40
        # signed LEB128 is 4 bytes: 80 80 c0 00 (bit 0x40 requires a 0x00 sign byte)
        encs = wasm_requests.encodings(0x100000)
        self.assertIn(bytes([0x80, 0x80, 0x40]), encs)
        self.assertIn(bytes([0x80, 0x80, 0xC0, 0x00]), encs)
        self.assertIn(bytes([0x80, 0x80, 0xC0, 0x80, 0x00]), encs)

    def test_boundary_values_include_unsigned_and_signed(self):
        # Values below 2^31 whose top 7-bit group has bit 0x40 set:
        for val in (0x40, 0x2000, 0x100000, 0x08000000, 0x7FFFFFFF, 0x80000000, 0x92EFF20C):
            encs = wasm_requests.encodings(val)
            self.assertIn(uleb(val), encs, f"missing uleb for {val:#x}")
            self.assertIn(sleb(val), encs, f"missing sleb for {val:#x}")

    def test_module_check_finds_0x100000_in_silent_loop(self):
        with tempfile.TemporaryDirectory() as td:
            path = pathlib.Path(td) / "t.wasm"
            path.write_bytes(wasm_with_const_loop(0x100000))
            _, (loads, looped, silent), bad = wasm_requests.check(str(path))
            self.assertEqual((loads, looped, silent), (1, 1, 1))
            self.assertEqual(len(bad), 1)


if __name__ == "__main__":
    unittest.main()
