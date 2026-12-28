# SPDX-License-Identifier: Apache-2.0
"""audit-panics.py sees what tc leaves untranslated, in Rust mode and in IR mode (TC_IR=all).

The texts are what tc writes for one small program (cpuid, int3, ud2, int 2Dh, pshufb, addps,
lgdt), cut to the lines the audit reads.

    python3 -m unittest discover -s convert/tests
"""
import os
import shutil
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
# The exit of a check of code the program rewrites (EXIT_GUARD), then a return.
GUARD_LL = ("  %b0_rk7z = zext i32 4198512 to i64\n  %b0_rk7 = or i64 %b0_rk7z, 47244640256\n  ret i64 %b0_rk7\n"
            "  %b0_rk9z = zext i32 4198520 to i64\n  %b0_rk9 = or i64 %b0_rk9z, 4294967296\n  ret i64 %b0_rk9\n")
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
        sites = [x for x in rust if x.startswith("     ")]
        self.assertEqual(sites, [x for x in out.splitlines() if " at " in x and x.startswith("     ")])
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

    def test_code_rustfmt_split_over_lines(self):
        # tc formats what it writes unless told --no-rustfmt.
        call = 'translation_gap(\n            ctx,\n            0x40101b,\n            "0040101b int 3: unsupported terminator",\n        )'
        cont = ('ctx.translation_gap_cont(\n        0x401062,\n        "00401062 lgdt fword ptr ds:[1000h]: Lgdt not implemented",'
                '\n    )')
        self.write("src/generated.rs", f"    return {{\n        {call}\n    }};\n    return {cont};\n")
        rc, out, err = self.audit()
        self.assertEqual((rc, err), (1, ""))
        self.assertIn("2 sites, 2 kinds", out)
        self.assertRegex(out, r"\n     Int3 +1  at 0*40101b\n")
        self.assertRegex(out, r"\n     Lgdt +1  at 0*401062\n")

    def test_a_name_tc_translates_only_in_dos_programs(self):
        # The audit beside a tc of the test's own: Lgdt and Outsw for flat DOS programs, Pshufb for
        # real mode, Addps for all.
        shutil.copy(SCRIPT, os.path.join(self.dir, "audit-panics.py"))
        os.mkdir(os.path.join(self.dir, "convert"))
        shutil.copy(os.path.join(os.path.dirname(HERE), "winapi_roots.py"), os.path.join(self.dir, "convert"))
        self.write("tc/src/codegen/tcir.rs",
                   "fn tc_supported_dos(m: Mnemonic) -> bool {\n    tc_supported(m)\n        || matches!(\n"
                   "            m,\n            Lgdt | Lidt\n        )\n}\n\nfn next() {\n    Addps\n}\n"
                   "fn tc_supported_real(m: Mnemonic) -> bool {\n    m == Pshufb\n}\nfn port_string() {\n    Outsw\n}\n")
        outsw = GAP.format(0x505247, "00505247 outsw: Outsw not implemented")
        for start, stale in (("regs.esp = 0x1000; ", ["Addps"]), ("regs.cs = 0x170; ", ["Addps", "Lgdt", "Outsw"]),
                             ("regs.cs = 0x177; ", ["Addps", "Lgdt", "Outsw"])):
            self.write("src/generated.rs", start + REFUSED + outsw)
            r = subprocess.run([sys.executable, "-I", os.path.join(self.dir, "audit-panics.py"),
                                os.path.join(self.dir, "src")], capture_output=True, text=True)
            self.assertEqual((r.returncode, r.stderr), (1, ""))
            self.assertEqual(sorted(line.split()[0] for line in r.stdout.splitlines() if "STALE" in line), stale)

    def test_a_gap_it_cannot_read_is_an_error(self):
        self.write("src/generated.rs", UD2 + 'translation_gap(ctx, SOMEWHERE, "00401023 ud2: x");\n')
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertRegex(err, r"generated\.rs:2: 2 translation gaps, but only 1 .*not this one: translation_gap\(ctx, SOMEWHERE")

    def test_a_trap_it_cannot_read_is_an_error(self):
        self.ir()
        self.write("ir/t_401010.ll", TRAPS_LL + "  %b4_tr6 = call i64 @tcir_trap(ptr %st, i32 %b4_v2)\n")
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertRegex(err, r"t_401010\.ll:4: 3 traps, but only 2 .*not this one: %b4_tr6 = ")

    def test_a_far_return(self):
        # tc's text for it has no address in front. Its sources have the word "To", and "Retf" too.
        self.write("src/generated.rs", GAP.format(0x505247, "retf to another code segment"))
        self.assertRegex(self.audit()[1], r"\n     Retf +1  at 0*505247\n")

    def test_an_instruction_whose_name_reads_as_hex(self):
        self.write("src/generated.rs", GAP.format(0x505247, "00505247 lock add [eax],ebx: some form") + GAP.format(0x505250, "add eax,ebx"))
        self.assertRegex(self.audit()[1], r"\n     Add +2  at 0*505247 0*505250")

    def test_ir_mode_counts_rewritten_code(self):
        self.ir()
        self.write("ir/t_401000.ll", CPUID_LL.format(1587) + GUARD_LL)
        self.write("ir/t_401010.ll", TRAPS_LL + GUARD_LL)
        self.assertIn("rewritten code the interpreter runs (self-modified): 1 sites", self.audit()[1])

    def test_ignored_addresses(self):
        self.ir()
        self.write("ignore", "40101b  # data\n401023\n401033\n401062\n")
        rc, out, _ = self.audit("--ignore", os.path.join(self.dir, "ignore"))
        self.assertEqual(rc, 0, out)

    def test_a_check_of_rewritten_code_it_cannot_read_is_an_error(self):
        self.ir()
        self.write("ir/t_401000.ll", GUARD_LL + "  %b1_rk7 = or disjoint i64 %b1_x, 47244640256\n")
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertRegex(err, r"t_401000\.ll:7: 2 checks of rewritten code, but only 1 ")

    def test_functions_without_their_ir_are_an_error(self):
        """Issue 3376: with the .ll files gone the audit found 0 traps and passed."""
        self.ir()
        os.remove(os.path.join(self.dir, "ir/t_401010.ll"))
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertIn("1 functions of lowered.txt have no .ll file: 401010, 0 .ll files are not in it", err)
        self.ir()
        self.write("ir/t_401030.ll", GUARD_LL)
        self.assertIn("1 .ll files are not in it: 401030", self.audit()[2])

    STEPS = ("# function address bytes what loop reach instruction (...)\n"
             "401010 {} 0f00e2 stops - pointer verr dx\n401010 40101b d9f7 step - direct fincstp\n")

    def test_an_instruction_that_stops_the_program_and_one_the_interpreter_runs(self):
        self.ir()
        self.write("ir/steps.txt", self.STEPS.format("401040"))
        self.write("ir/t_401010.ll", TRAPS_LL + "  %b4_tr6 = call i64 @tcir_trap(ptr %st, i32 4198464)\n")
        rc, out, err = self.audit()
        self.assertEqual((rc, err), (1, ""))
        self.assertRegex(out, r"\n     Verr +1  at 0*401040\n")  # (V: not one of AVX's)
        self.assertNotIn("Int3", out)
        self.assertIn("run by the interpreter, which goes on after them: 1 sites", out)

    def test_an_instruction_of_an_extension_is_named(self):
        self.ir()
        self.write("ir/steps.txt", "401010 40101b 660f3800c1 no-cpu - direct pshufb xmm0,xmm1\n")
        code = bytearray(CODE)
        code[0x1b:0x20] = bytes.fromhex("660f3800c1")
        self.write("data/00401000.raw", code)
        self.assertIn("gated: Pshufb(2)", self.audit()[1])

    def test_a_step_without_its_trap_or_an_unknown_line_is_an_error(self):
        self.ir()
        self.write("ir/steps.txt", self.STEPS.format("401040"))
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertIn("steps.txt: no trap in the IR for 1 of its instructions: 401040", err)
        self.write("ir/steps.txt", self.STEPS.format("401023").replace("stops", "halts"))
        rc, _, err = self.audit()
        self.assertEqual(rc, 2)
        self.assertIn("a line this script doesn't read: 401010 401023 0f00e2 halts", err)

    def test_a_form_with_a_vector_instructions_name_is_not_gated(self):
        self.ir()
        self.write("ir/steps.txt", "401010 40101b 670fb207 stops - direct lss eax,[bx]\n401010 401023 3ea5 stops - direct movsd\n")
        self.write("data/00401000.raw", bytes(0x100))
        rc, out, _ = self.audit()
        self.assertEqual(rc, 1)
        self.assertRegex(out, r"\n     Lss +1  at 0*40101b\n")  # (No note that a new translation helps: tc lowers other forms.)
        self.assertRegex(out, r"\n     Movsd\(string\) +1  at 0*401023\n")
        self.write("ir/steps.txt", "401010 40101b 660f58c1 no-sse - direct addpd xmm0,xmm1\n"
                   "401010 401023 660ffac1 no-sse - direct psubd xmm0,xmm1\n")
        # Neither gated by the program's cpuid, which may be its C runtime's, nor hidden: MMX's name with SSE2's registers
        # (Psubd), and a name the table has (Addpd).
        rc, out, _ = self.audit()
        self.assertEqual(rc, 1)
        self.assertRegex(out, r"\n   SSE in a build without --sse, reached unless [^\n]*: 2 sites: Addpd\(1\) Psubd\(1\)\n")
        self.assertNotRegex(out, r"gated:[^\n]*(Addpd|Psubd)")
        self.write("ir/t_401000.ll", "")
        self.assertRegex(self.audit()[1], r"\n     Psubd +1  at 0*401023")  # (it never calls cpuid)

    def long(self, body, gaps="401000 401009 Hlt\n"):
        """A 64-bit crate of one function."""
        self.write("src/generated.rs", "")
        self.write("ir/lowered.txt", "# entry blocks instrs (tc IR mode, 64-bit)\n401000 5 7\n")
        self.write("ir/unlowered.txt", "")
        self.write("ir/gap_exits.txt", "# function at mnemonic (lowered; leaves with a translation gap)\n" + gaps)
        self.write("ir/t_401000.ll", "declare i32 @tcir_long_trap(ptr, i32, i32)\n" + body)
        return self.audit()

    def test_64_bit_code(self):
        end, trap = "  ret i64 38658904073\n", "  %t8_r = call i32 @tcir_long_trap(ptr %st, i32 {}, i32 4198432)\n"
        rc, out, err = self.long(end + trap.format(0x80000003))
        self.assertEqual((rc, err), (1, ""))
        self.assertRegex(out, r"\n     Hlt +1  at 0*401009\n     Int3 +1  at 0*401020\n")
        self.assertIn("1 functions lowered to IR, 1 with a trap", out)
        self.assertRegex(self.long(trap.format(0xC000001D), "")[1], r"\n     Ud2 +1  at 0*401020\n")
        self.assertIn("cpu reported: SSE2", self.long("  %r = call i64 @tcir_long_cpuid(ptr %st)\n", "")[1])
        # A constant of the program's with the value of the 32-bit code's exits, and the function's return.
        rc, out, err = self.long("  %v0_0 = or i64 0, 47244640256\n  ret i64 %e2_r\n", "")
        self.assertEqual((rc, err), (0, ""))
        for body, gaps, what in ((end, "", "ends at 401009, which"), (end, "401000 Hlt\n", "gap_exits.txt: a line this script doesn't read"),
                                 ("  call i32 @tcir_long_trap(ptr %st, i32 %c, i32 9)\n", "", "1 traps, but only 0")):
            rc, _, err = self.long(body, gaps)
            self.assertEqual(rc, 2, what)
            self.assertIn(what, err)
        os.remove(os.path.join(self.dir, "ir/gap_exits.txt"))
        self.assertEqual(self.audit()[0], 2)

    def test_a_constant_of_the_programs_is_no_check_of_rewritten_code(self):
        self.ir()
        self.write("ir/t_401000.ll", CPUID_LL.format(1587) + "  %v0_0 = or i64 0, 47244640256\n")
        self.assertEqual(self.audit()[0], 1)

    def test_port_strings_of_words_and_dwords(self):
        self.ir()
        code = bytearray(CODE)
        code[0x1b:0x1d], code[0x23:0x25] = b"\x66\x6f", b"\xf3\x6d"
        self.write("data/00401000.raw", code)
        out = self.audit()[1]
        self.assertRegex(out, r"\n     Outsw +1  at 0*40101b")
        self.assertRegex(out, r"\n     Insd +1  at 0*401023")

    def test_a_file_that_is_not_there_is_an_error_of_its_own(self):
        self.ir()
        self.write("builtins.rs", "")
        for args, what in ((["--ignore", "none"], "none: No such file"), (["--builtins", "none"], "none: No such file"),
                           (["--builtins", os.path.join(self.dir, "builtins.rs"), "--winapi", os.path.join(self.dir, "ir")], "no Rust source")):
            rc, _, err = self.audit(*args)
            self.assertEqual(rc, 2, args)
            self.assertIn(what, err)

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
