# SPDX-License-Identifier: Apache-2.0
"""convert/winapi_have.py (tc's --builtins) reads every winapi crate's sources: the core's
win32/winapi/src and the split-out crates' win32/winapi_*/src (d3dx9_27 lives in
win32/winapi_d3dx9). A list from the core alone drops their builtins, so the import gate refuses
the games that import them and tc emits panicking stubs for them.

    python3 -m unittest discover -s convert/tests
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
CONVERT = os.path.dirname(HERE)
REPO = os.path.dirname(CONVERT)
sys.path.insert(0, CONVERT)
import convert  # noqa: E402


def have(*args):
    r = subprocess.run([sys.executable, "-I", os.path.join(CONVERT, "winapi_have.py"), *args],
                       capture_output=True, text=True, check=True)
    return set(r.stdout.split())


class WinapiHave(unittest.TestCase):
    def test_checkout_list_has_every_crates_builtins(self):
        keys = set(convert.winapi_functions().split())
        self.assertIn("kernel32::GetVersion", keys)
        d3dx9 = {k for k in keys if k.startswith("d3dx9_27::")}
        self.assertGreater(len(d3dx9), 300, "d3dx9_27's builtins (win32/winapi_d3dx9) are missing")
        self.assertIn("d3dx9_27::D3DXCreateEffect", keys)

    def test_core_src_argument_reads_the_sibling_crates(self):
        # translate_program.sh and import_gate.sh pass the core's src directory.
        with tempfile.TemporaryDirectory() as t:
            for crate, mod in (("winapi", "kernel32"), ("winapi_leaf", "leafdll"), ("winapi_facade", "lib")):
                os.makedirs(os.path.join(t, "win32", crate, "src"))
                with open(os.path.join(t, "win32", crate, "src", mod + ".rs"), "w") as f:
                    f.write(f"#[win32_derive::dllexport]\npub fn F{crate}(ctx: &mut Context) {{}}\n")
                open(os.path.join(t, "win32", crate, "Cargo.toml"), "w").close()
            # A winapi_* directory that isn't a crate (no Cargo.toml: a leftover) isn't a root.
            os.makedirs(os.path.join(t, "win32", "winapi_old", "src"))
            with open(os.path.join(t, "win32", "winapi_old", "src", "olddll.rs"), "w") as f:
                f.write("#[win32_derive::dllexport]\npub fn Fold(ctx: &mut Context) {}\n")
            self.assertEqual(have(os.path.join(t, "win32", "winapi", "src")),
                             {"kernel32::Fwinapi", "leafdll::Fwinapi_leaf", "lib::Fwinapi_facade"})
            # Any other directory is its own only root.
            self.assertEqual(have(os.path.join(t, "win32", "winapi_leaf", "src")), {"leafdll::Fwinapi_leaf"})


if __name__ == "__main__":
    unittest.main()
