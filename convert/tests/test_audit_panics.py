# SPDX-License-Identifier: Apache-2.0
"""audit-panics.py sees what tc leaves untranslated, in Rust mode and in IR mode (TC_IR=all).

The texts are what tc writes for one small program (cpuid, int3, ud2, int 2Dh, pshufb, addps,
lgdt), cut to the lines the audit reads.

    python3 -m unittest discover -s convert/tests
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(os.path.dirname(os.path.dirname(HERE)), "audit-panics.py")

GAP = 'return {{ ctx.cpu.flags = flags.to_flags(); translation_gap(ctx, {:#x}, "{}") }};\n'
UD2 = GAP.format(0x401023, "00401023 ud2: unsupported terminator in function mode")
INT3 = GAP.format(0x40101b, "0040101b int 3: unsupported terminator in function mode")
# In the dispatcher's form; the instruction's own text has a colon.
REFUSED = (GAP.format(0x40103c, "0040103c pshufb xmm0,xmm1: Pshufb not implemented")
           + GAP.format(0x401033, "00401033 int 2Dh: unsupported terminator in function mode")
           + 'return ctx.translation_gap_cont(0x401062, "00401062 lgdt fword ptr ds:[1000h]: Lgdt not implemented");\n'
           + GAP.format(0x401051, "00401051 addps xmm0,xmm1: Addps not implemented"))
SMC = 'return ctx.translation_gap_cont(0x401070, "smc: 401070..401075 other bytes");\n'

CPUID_LL = ("  %b0_v16 = select i1 %b0_v16c, i32 {}, i32 0\n"
            "  %b0_v23 = select i1 %b0_v23c, i32 1970169159, i32 %b0_v21\n")
TRAPS_LL = ("declare i64 @tcir_trap(ptr, i32)\n"
            "  %b1_tr6 = call i64 @tcir_trap(ptr %st, i32 4198427)\n"
            "  %b3_tr6 = call i64 @tcir_trap(ptr %st, i32 4198435)\n")
UNLOWERED = ("# entry why at mnemonic (stayed Rust mode)\n"
             "401028 mmx/sse 40103c Pshufb all=Pshufb,mmx/sse:Pshufb\n"
             "401046 mmx/sse 401051 Addps all=Lgdt,mmx/sse:Addps\n")
CODE = bytearray(0x100)
CODE[0x1b] = 0xcc
CODE[0x23:0x25] = b"\x0f\x0b"


class Audit(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = tmp.name

    def write(self, path, text):
        path = os.path.join(self.dir, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "wb") as f:
            f.write(text if isinstance(text, (bytes, bytearray)) else text.encode())

    def audit(self, *args, where="src"):
        r = subprocess.run([sys.executable, "-I", SCRIPT, os.path.join(self.dir, where), *args],
                           capture_output=True, text=True)
        return r.returncode, r.stdout, r.stderr

    def ir(self, leaf1=1587):
        self.write("src/generated.rs", REFUSED)
        self.write("ir/lowered.txt", "# entry blocks instrs (tc IR mode)\n401000 1 9\n401010 5 12\n")
        self.write("ir/unlowered.txt", UNLOWERED)
        self.write("ir/t_401000.ll", CPUID_LL.format(leaf1))
        self.write("ir/t_401010.ll", TRAPS_LL)
        # The same function in its other forms: the same sites.
        self.write("ir/t_401010.ll-x86_64", TRAPS_LL)
        self.write("data/00401000.raw", CODE)

    def test_rust_mode(self):
        self.write("src/generated.rs", "ctx.cpuid();\n" + UD2 + INT3 + INT3 + REFUSED + SMC)
        rc, out, err = self.audit()
        self.assertEqual((rc, err), (1, ""))
        self.assertIn("6 sites, 6 kinds; cpu reported: FPU, TSC, MMX (cpuid)", out)
        self.assertRegex(out, r"gated: (Pshufb\(1\) Addps\(1\)|Addps\(1\) Pshufb\(1\))\n")
        for m, a in (("Int3", "40101b"), ("Ud2", "401023"), ("Int", "401033"), ("Lgdt", "401062")):
            self.assertRegex(out, rf"\n     {m} +1  at 0*{a}\n")
        self.assertIn("rewritten code", out)

    def test_ir_mode_finds_the_same_sites(self):
        self.write("src/generated.rs", "ctx.cpuid();\n" + UD2 + INT3 + REFUSED)
        rust = self.audit()[1].splitlines()
        self.ir()
        rc, out, err = self.audit()
        self.assertEqual((rc, err), (1, ""))
        self.assertIn("6 sites, 6 kinds; cpu reported: FPU, TSC, MMX (cpuid)", out)
        sites = [line for line in rust if line.startswith("     ")]
        self.assertEqual(sites, [line for line in out.splitlines() if " at " in line and line.startswith("     ")])
        self.assertIn("2 functions lowered to IR, 1 with a trap", out)
        self.assertIn("2 functions left as Rust text", out)
        self.assertIn("401046 mmx/sse 401051 Addps", out)

    def test_ir_mode_cpuid_with_sse2(self):
        self.ir(3881)
        out = self.audit()[1]
        self.assertIn("cpu reported: SSE2", out)
        self.assertRegex(out, r"\n     Addps +1  at 0*401051")

    def test_a_trap_whose_bytes_are_not_there_still_counts(self):
        self.ir()
        os.remove(os.path.join(self.dir, "data/00401000.raw"))
        rc, out, _ = self.audit()
        self.assertEqual(rc, 1)
        self.assertRegex(out, r"\n     Trap +2  at 0*40101b 0*401023")

    def test_the_folder_of_parts_finds_the_ir_too(self):
        self.ir()
        os.rename(os.path.join(self.dir, "src"), os.path.join(self.dir, "x"))
        self.write("src/lib.rs", "mod generated;\n")
        os.rename(os.path.join(self.dir, "x"), os.path.join(self.dir, "src/generated"))
        self.assertIn("6 sites", self.audit(where="src/generated")[1])

    def test_a_module_split_in_parts_is_read_whole_from_either_folder(self):
        self.write("src/lib.rs", "mod generated;\n")
        self.write("src/generated.rs", "mod part_0;\n" + UD2)
        self.write("src/generated/part_0.rs", "ctx.cpuid();\n" + REFUSED)
        for where in ("src", "src/generated"):
            self.assertIn("5 sites, 5 kinds; cpu reported: FPU", self.audit(where=where)[1])

    def test_a_folder_with_no_translation_is_an_error(self):
        self.write("src/lib.rs", "mod generated;\n")
        self.assertEqual(self.audit()[0], 2)

    def test_ignored_addresses(self):
        self.ir()
        self.write("ignore", "40101b  # data\n401023\n401033\n401062\n")
        rc, out, _ = self.audit("--ignore", os.path.join(self.dir, "ignore"))
        self.assertEqual(rc, 0, out)

    def test_ir_folder_without_its_lists_is_an_error(self):
        self.ir()
        os.remove(os.path.join(self.dir, "ir/unlowered.txt"))
        rc, _, err = self.audit()
        self.assertEqual(rc, 2, err)

    def test_nothing_to_read_is_an_error_of_its_own(self):
        os.makedirs(os.path.join(self.dir, "src"))
        self.assertEqual(self.audit()[0], 2)


if __name__ == "__main__":
    unittest.main()
