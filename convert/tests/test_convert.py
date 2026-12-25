# SPDX-License-Identifier: Apache-2.0
"""convert/convert.py's data stages and the recipes, without any game file:

    python3 -m unittest discover -s convert/tests
"""
import contextlib
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.dirname(HERE))
import convert  # noqa: E402


def zip_bytes(members, stub=b""):
    buf = io.BytesIO()
    buf.write(stub)
    with zipfile.ZipFile(buf, "a" if stub else "w") as z:
        for name, data in members.items():
            z.writestr(name, data)
    return buf.getvalue()


class Recipes(unittest.TestCase):
    def test_every_recipe_loads(self):
        rdir = os.path.join(REPO, "recipes")
        ids = [d for d in sorted(os.listdir(rdir)) if os.path.isfile(os.path.join(rdir, d, "recipe.toml"))]
        self.assertTrue(ids)
        for d in ids:
            with self.subTest(recipe=d):
                r = convert.load_recipe(os.path.join(rdir, d))
                self.assertEqual(r["id"], d)
                self.assertIn(r.get("status"), ("tested", "untested"))
                self.assertRegex(r["source"]["sha256"], r"^[0-9a-f]{64}$")
                for name, h in r["tree"]["files"].items():
                    self.assertRegex(h, r"^[0-9a-f]{64}$", name)
                for name, rel in r["tree"].get("add", {}).items():
                    self.assertTrue(os.path.isfile(os.path.join(rdir, d, rel)), rel)
                if r["translate"].get("entries"):
                    self.assertTrue(os.path.isfile(os.path.join(rdir, d, r["translate"]["entries"])))
                convert.prog_name(r)
                self.assertIsInstance(r["source"].get("size", 0), int)
                for u in r["source"].get("urls", []):
                    self.assertIn(u.get("kind"), ("official", "mirror", "archive"), u)
                    self.assertTrue(u["url"].startswith("https://"), u)


class Stages(unittest.TestCase):
    def recipe(self, root, files, fmt="zip"):
        rdir = os.path.join(root, "recipe")
        os.makedirs(rdir)
        with open(os.path.join(rdir, "extra.cfg"), "w") as f:
            f.write("setting=1\n")
        installer = os.path.join(root, "setup.zip")
        # The game's files in a self-extracting zip (an exe stub before it) inside the archive.
        inner = zip_bytes({"GAME/" + n: d for n, d in files.items()}, stub=b"MZ" + b"\0" * 62)
        with open(installer, "wb") as f:
            f.write(zip_bytes({"README.TXT": b"hi", "DATA.SHR": inner}))
        text = (f'id = "t"\nplatform = "dos"\nstatus = "untested"\n[source]\nfile = "setup.zip"\nformat = "{fmt}"\n'
                f'sha256 = "{convert.sha256(installer)}"\n[tree]\nroot = "GAME"\n[tree.files]\n'
                + "".join(f'"{n}" = "{hashlib.sha256(d).hexdigest()}"\n' for n, d in files.items())
                + '[tree.add]\n"GAME.CFG" = "extra.cfg"\n[translate]\nexe = "G.EXE"\nprog = "t_prog"\n[page]\ntree = "t"\n')
        with open(os.path.join(rdir, "recipe.toml"), "w") as f:
            f.write(text)
        return convert.load_recipe(rdir), installer

    def test_extract_and_stage_by_hash(self):
        # (Two files with the same contents: both must be staged.)
        files = {"G.EXE": b"MZcode", "LEVELS.DAT": b"\x01\x02levels", "COPY.DAT": b"\x01\x02levels"}
        with tempfile.TemporaryDirectory() as root:
            r, installer = self.recipe(root, files)
            work = os.path.join(root, "work")
            os.makedirs(work)
            convert.stage_extract(r, work, installer)
            convert.stage_tree(r, work)
            for n, d in files.items():
                with open(os.path.join(work, "c", "GAME", n), "rb") as f:
                    self.assertEqual(f.read(), d)
            with open(os.path.join(work, "c", "GAME", "GAME.CFG")) as f:
                self.assertEqual(f.read(), "setting=1\n")

    def test_fetch_checks_the_download(self):
        import urllib.request
        with tempfile.TemporaryDirectory() as root:
            r, installer = self.recipe(root, {"G.EXE": b"MZ"})
            body = open(installer, "rb").read()
            r["source"]["urls"] = [{"url": "https://example.com/setup.zip", "kind": "archive"}]
            with self.assertRaises(SystemExit):  # only a publisher or mirror source is fetched
                convert.fetch(r, os.path.join(root, "w"))
            r["source"]["urls"] = [{"url": "https://example.com/setup.zip", "kind": "mirror"}]
            real = urllib.request.urlopen
            try:
                urllib.request.urlopen = lambda req, timeout: io.BytesIO(body)
                got = convert.fetch(r, os.path.join(root, "w"))
                self.assertEqual(open(got, "rb").read(), body)
                urllib.request.urlopen = lambda req, timeout: io.BytesIO(body + b"x")
                os.remove(got)
                with self.assertRaises(SystemExit):
                    convert.fetch(r, os.path.join(root, "w"))
            finally:
                urllib.request.urlopen = real

    def test_wrong_installer_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            r, installer = self.recipe(root, {"G.EXE": b"MZ"})
            with open(installer, "ab") as f:
                f.write(b"changed")
            with self.assertRaises(SystemExit):
                convert.stage_extract(r, os.path.join(root, "w"), installer)

    def test_missing_file_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            r, installer = self.recipe(root, {"G.EXE": b"MZ"})
            r["tree"]["files"]["OTHER.DAT"] = "0" * 64
            work = os.path.join(root, "work")
            os.makedirs(work)
            convert.stage_extract(r, work, installer)
            with self.assertRaises(SystemExit):
                convert.stage_tree(r, work)

    def test_unsafe_member_names(self):
        self.assertIsNone(convert.safe_join("/x", "../etc/passwd"))
        self.assertIsNone(convert.safe_join("/x", "/etc/passwd"))
        self.assertIsNone(convert.safe_join("/x", "a\\..\\..\\b"))
        self.assertEqual(convert.safe_join("/x", "A\\B.DAT"), os.path.join("/x", "A", "B.DAT"))
        with tempfile.TemporaryDirectory() as root:
            with self.assertRaises(SystemExit):
                convert.unzip(zip_bytes({"../evil": b"x"}), root)

    def test_translate_never_replaces_a_directory_it_did_not_make(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "out", "mine", "src"))
            with self.assertRaises(SystemExit):
                convert.fresh_out(root, "mine")
            self.assertTrue(os.path.isdir(os.path.join(root, "out", "mine", "src")))
            out = convert.fresh_out(root, "game")
            with open(os.path.join(out, "stale.rs"), "w") as f:
                f.write("x")
            convert.fresh_out(root, "game")
            self.assertEqual(sorted(os.listdir(out)), [".gitignore", convert.MARKER])

    def test_members_filter_restores_manifest(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "present"))
            with open(os.path.join(root, "present", "Cargo.toml"), "w") as f:
                f.write("[package]\n")
            manifest = '[workspace]\nmembers = [\n  "present",\n  "missing/one",\n]\n\n[workspace.dependencies]\n'
            with open(os.path.join(root, "Cargo.toml"), "w") as f:
                f.write(manifest)
            with open(os.path.join(root, "Cargo.lock"), "w") as f:
                f.write("lock\n")
            with convert.Members(root):
                members = tomllib.loads(open(os.path.join(root, "Cargo.toml")).read())["workspace"]["members"]
                self.assertEqual(members, ["present"])
                with open(os.path.join(root, "Cargo.lock"), "w") as f:
                    f.write("changed by cargo\n")
            self.assertEqual(open(os.path.join(root, "Cargo.toml")).read(), manifest)
            self.assertEqual(open(os.path.join(root, "Cargo.lock")).read(), "lock\n")

def plain_recipe(**over):
    """A minimal valid recipe dict (as load_recipe returns it), with fields replaced."""
    r = {"id": "t", "platform": "dos", "_dir": "/nonexistent",
         "source": {"file": "s.zip", "sha256": "0" * 64},
         "tree": {"root": "GAME", "files": {"G.EXE": "0" * 64}},
         "translate": {"exe": "G.EXE", "prog": "t_prog"}, "page": {"tree": "t"}}
    for path, value in over.items():
        d = r
        keys = path.split(".")
        for k in keys[:-1]:
            d = d[k]
        d[keys[-1]] = value
    return r


class RecipeSafety(unittest.TestCase):
    """A recipe is data: none of its values may escape the work directory, reach the environment of
    the tools it runs, or pass tc arbitrary flags."""

    def refused(self, **over):
        with self.assertRaises(SystemExit, msg=str(over)):
            convert.validate(plain_recipe(**over), "recipe.toml")

    def test_valid_recipe_passes(self):
        convert.validate(plain_recipe(), "recipe.toml")
        convert.validate(plain_recipe(**{"tree.root": ""}), "recipe.toml")
        convert.validate(plain_recipe(**{"translate.env": {"TC_HOOK": "0x17193f0,0x404610"}}), "recipe.toml")

    def test_traversal_is_refused(self):
        for root in ("../x", "/etc", "GAME/../../x", "C:\\GAME", "C:GAME", "a//b", ".", "GAME\\..\\.."):
            self.refused(**{"tree.root": root})
        for name in ("../G.EXE", "/G.EXE", "a/../../G.EXE", "C:\\G.EXE", "has space.exe"):
            self.refused(**{"tree.files": {name: "0" * 64}})
            self.refused(**{"tree.add": {name: "x.cfg"}})
            self.refused(**{"tree.add": {"X.CFG": name}})
        for tree in ("../duke", "/duke", "duke/x", "", "Duke"):
            self.refused(**{"page.tree": tree})
        for key in ("exe", "entries", "layout", "accepted"):
            self.refused(**{f"translate.{key}": "../../x"})

    def test_env_and_flags_are_allow_listed(self):
        for env in ({"LD_PRELOAD": "/x.so"}, {"BASH_ENV": "/x"}, {"PATH": "/tmp"}, {"TC_HOOK": "$(id)"}, {"TC_FOLD_LOW": "yes"}):
            self.refused(**{"translate.env": env})
        for flag in ("--out", "--out=/tmp/x", "--layout", "-o", "--emit-builtins"):
            self.refused(**{"translate.flags": [flag]})

    def test_tree_root_resolves_inside_the_work_directory(self):
        work = "/w"
        self.assertEqual(convert.tree_root(plain_recipe(), work), "/w/c/GAME")
        self.assertEqual(convert.tree_root(plain_recipe(**{"tree.root": "A\\B"}), work), "/w/c/A/B")
        with self.assertRaises(SystemExit):
            convert.tree_root(plain_recipe(**{"tree.root": "../../etc"}), work)


class Win32Translate(unittest.TestCase):
    """The Windows path: layout_for writes module paths relative to the layout, and
    translate_program.sh finds them (it once prefixed the layout's directory to absolute paths)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        rdir = os.path.join(self.root, "recipe")
        os.makedirs(rdir)
        with open(os.path.join(rdir, "game.layout"), "w") as f:
            f.write("# a test layout\nexe_base 0x400000\nC:\\GAME\\G.EXE\nC:\\GAME\\SYS\\M.DLL\ndynamic ddraw\n")
        self.r = plain_recipe(**{"platform": "win32", "_dir": rdir, "translate.layout": "game.layout"})
        self.work = os.path.join(self.root, "work dir")  # (a space, as in a user's home)
        for p in ("c/GAME/G.EXE", "c/GAME/SYS/M.DLL"):
            os.makedirs(os.path.dirname(os.path.join(self.work, p)), exist_ok=True)
            with open(os.path.join(self.work, p), "wb") as f:
                f.write(b"MZ")

    def tearDown(self):
        self.tmp.cleanup()

    def test_layout_paths_are_relative(self):
        layout = convert.layout_for(self.r, self.work)
        lines = [l for l in open(layout) if l.strip() and not l.startswith(("#", "exe_base", "dynamic"))]
        self.assertEqual([l.split()[:2] for l in lines], [["c/GAME/G.EXE", "C:\\GAME\\G.EXE"], ["c/GAME/SYS/M.DLL", "C:\\GAME\\SYS\\M.DLL"]])
        with open(os.path.join(self.r["_dir"], "game.layout"), "w") as f:
            f.write("C:\\GAME\\..\\..\\etc\\passwd\n")
        with self.assertRaises(SystemExit):
            convert.layout_for(self.r, self.work)

    def test_translate_program_finds_the_modules(self):
        """translate_program.sh with a stand-in tc that fails unless --exe names an existing file."""
        repo = os.path.join(self.root, "repo")
        os.makedirs(os.path.join(repo, "win32", "winapi", "src"))
        with open(os.path.join(repo, "Cargo.toml"), "w") as f:
            f.write('[workspace]\nmembers = []\n\n[workspace.dependencies]\nruntime = { path = "runtime" }\n\n[profile.release]\ndebug = 1\n')
        with open(os.path.join(repo, "Cargo.lock"), "w") as f:
            f.write("# lock\n")
        tc = os.path.join(self.root, "fake-tc")
        with open(tc, "w") as f:
            f.write("#!/usr/bin/env python3\n"
                    "import os, sys\n"
                    "a = sys.argv[1:]\n"
                    "v = lambda k: a[a.index(k) + 1] if k in a else None\n"
                    "if v('--emit-builtins'):\n"
                    "    open(v('--emit-builtins'), 'w').write('// builtins\\n'); sys.exit(0)\n"
                    "exe = v('--exe')\n"
                    "if not os.path.isfile(exe): sys.exit('fake tc: no such exe: ' + exe)\n"
                    "out = v('--out'); os.makedirs(os.path.join(out, 'src'), exist_ok=True)\n"
                    "open(os.path.join(out, 'src', 'generated.rs'), 'w').write('pub static MODULE: u8 = 0;\\n')\n"
                    "print('functions: 1 functions')\n")
        os.chmod(tc, 0o755)
        layout = convert.layout_for(self.r, self.work)
        env = dict(os.environ, UTSUSHI=repo, OWN_WORKSPACE="1", TC=tc, TC_LOGS=self.work, HAVE=os.path.join(self.work, "have.txt"))
        env.pop("THESEUS", None)
        r = subprocess.run(["bash", os.path.join(convert.CONVERT, "translate_program.sh"), layout, "t", "t"],
                           env=env, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        for crate in ("g", "m", "prog"):
            self.assertTrue(os.path.isfile(os.path.join(repo, "out", "t", crate, "Cargo.toml")), crate)
        # In IR mode a tc that writes Rust text all the same (as this one does) fails it.
        shutil.rmtree(os.path.join(repo, "out", "t"))
        r = subprocess.run(["bash", os.path.join(convert.CONVERT, "translate_program.sh"), layout, "t", "t"],
                           env=env | {"TC_IR": "all"}, capture_output=True, text=True, timeout=120)
        self.assertNotEqual(r.returncode, 0, r.stdout)
        self.assertIn("m: all of it is Rust text", r.stdout)
        # A layout with absolute module paths (as written by hand) works too. (A layout is
        # space-separated, so this one's directory has no space.)
        plain = os.path.join(self.root, "plain")
        os.makedirs(plain)
        shutil.copyfile(os.path.join(self.work, "c", "GAME", "G.EXE"), os.path.join(plain, "G.EXE"))
        absolute = os.path.join(plain, "abs.layout")
        with open(absolute, "w") as f:
            f.write(f"{os.path.join(plain, 'G.EXE')} C:\\GAME\\G.EXE\n")
        shutil.rmtree(os.path.join(repo, "out", "t"))
        r = subprocess.run(["bash", os.path.join(convert.CONVERT, "translate_program.sh"), absolute, "t", "t"],
                           env=env, capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


class IrMode(unittest.TestCase):
    """translate.env TC_IR = "all": convert/verify_ir.py passes only a program whose every function is IR
    code, convert.py lets no other tc setting in, and web/build_mode.py writes down what was built."""

    GOOD = "define i32 @t_401000() {\n  ret i32 1\n}\n"

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name

    def tearDown(self):
        self.tmp.cleanup()

    def crate(self, name="m", functions=("401000",), lowered=("401000",), refused=(), ll=GOOD, hooked=(), cold=()):
        d = os.path.join(self.root, name)
        os.makedirs(os.path.join(d, "src"))
        with open(os.path.join(d, "funcs.map"), "w") as f:
            f.write("# theseus funcs map 1\nS 0\n" + "".join(f"F 0x{a} 0x{a} -1 0 0 1\n" for a in functions))
        with open(os.path.join(d, "src", "generated.rs"), "w") as f:
            f.writelines(f"if entry == 0x{a} {{ if let Some(r) = entry_hook(ctx, 0x{a}) {{ return r; }} }}\n" for a in hooked)
        if cold:
            with open(os.path.join(d, "cold.funcs"), "w") as f:
                f.writelines(f"{a}\n" for a in cold)
        if lowered is not None:
            os.makedirs(os.path.join(d, "ir"))
            for n, lines in (("lowered.txt", [f"{a} 1 1" for a in lowered]), ("unlowered.txt", refused)):
                with open(os.path.join(d, "ir", n), "w") as f:
                    f.write("# entry (tc IR mode)\n" + "".join(x + "\n" for x in lines))
            for a in lowered:
                with open(os.path.join(d, "ir", f"t_{a}.ll"), "w") as f:
                    f.write(ll.replace("401000", a))
        return d

    def verify(self, *crates, **env):
        r = subprocess.run([sys.executable, "-I", os.path.join(convert.CONVERT, "verify_ir.py"), *crates],
                           env=os.environ | env, capture_output=True, text=True, timeout=120)
        return r.returncode, r.stdout + r.stderr

    def test_every_function_lowered_passes(self):
        rc, out = self.verify(self.crate("a"), self.crate("b"))
        self.assertEqual(rc, 0, out)
        self.assertIn("ok: 2 files", out)

    def test_what_tc_was_told_to_leave_passes_and_is_counted(self):
        """Hooked, cold and skipped functions, and modules tc writes no ir/ for (nothing to lower)."""
        good, two, one = self.crate("good"), ("401000", "402000"), ("401000",)
        skip = os.path.join(self.root, "skip")
        with open(skip, "w") as f:
            f.write("0x402000  # why\n")
        for name, crate, env, said in (
            ("hook", self.crate("hook", two, one, ["402000 hooked"], hooked=["402000"]), {}, "1 functions stay Rust text: hooked"),
            ("cold", self.crate("cold", two, one, cold=["402000"]), {}, "1 functions stay Rust text: cold"),
            ("skip", self.crate("skipped", two, one), {"TC_IR_SKIP": skip}, "1 functions stay Rust text: in TC_IR_SKIP"),
            ("resources", self.crate("res", (), None), {}, "ok: 1 files\n"),
            ("all hooked", self.crate("hooks", two, None, hooked=two), {}, "2 functions stay Rust text: hooked"),
        ):
            with self.subTest(name):
                rc, out = self.verify(good, crate, **env)
                self.assertEqual(rc, 0, out)
                self.assertIn(said, out)
        self.assertEqual(self.verify(good, self.crate("some", two, None, hooked=one))[0], 1)
        self.assertEqual(self.verify(good, os.path.join(self.root, "skipped"))[0], 1, "without TC_IR_SKIP")
        self.assertEqual(self.verify(self.crate("only", (), None))[0], 1, "a program without any IR")

    def test_rust_text_fails(self):
        good = self.crate("good")
        for name, crate, said in (
            ("all", self.crate("all", lowered=None), "all: all of it is Rust text"),
            ("one", self.crate("one", ("401000", "402000"), ("401000",), ["402000 far call"]), "one: 0x402000 is Rust text: far call"),
            ("lost", self.crate("lost", ("401000", "402000")), "lost: 0x402000 is Rust text: tc names it nowhere"),
            ("no file", self.no_file(), "nofile: 0x402000 is lowered, and there is no ir/t_402000.ll"),
        ):
            with self.subTest(name):
                rc, out = self.verify(good, crate)
                self.assertEqual(rc, 1, out)
                self.assertIn(said, out)

    def no_file(self):
        d = self.crate("nofile", ("401000", "402000"), ("401000", "402000"))
        os.remove(os.path.join(d, "ir", "t_402000.ll"))
        return d

    def test_missing_tools_are_one_message(self):
        """And the functions found to be Rust text are named all the same."""
        one = self.crate("one", ("401000", "402000"), ("401000",))
        for env in ({"TCIR_LLVM_BIN": "/nonexistent"}, {"PATH": "/nonexistent", "TCIR_LLVM_BIN": ""}):
            rc, out = self.verify(one, **env)
            self.assertEqual(rc, 1, out)
            self.assertIn("IR check: FAILED: ", out)
            self.assertIn("one: 0x402000 is Rust text", out)
            self.assertNotIn("Traceback", out)

    def test_tc_says_before_translating_what_it_cannot_lower(self):
        """convert.py asks it (tc --can-ir) about every module, with the recipe's flags and settings, and
        keeps no list of its own; the stand-in here refuses one setting."""
        tc, said = os.path.join(self.root, "tc"), os.path.join(self.root, "said")
        with open(tc, "w") as f:
            f.write(f"#!/bin/sh\necho \"$TC_IR $*\" >> '{said}'\n"
                    'if [ "$TC_FOLD_LOW" = 1 ]; then echo "DEBUG runtime/src/mapping.rs:93 mapping" >&2\n'
                    'echo "ERROR tc/src/main.rs:449 error: no IR mode for TC_FOLD_LOW" >&2; exit 1; fi\n')
        os.chmod(tc, 0o755)
        work = os.path.join(self.root, "work")
        os.makedirs(os.path.join(work, "c", "GAME"))
        with open(os.path.join(self.root, "g.layout"), "w") as f:
            f.write("# a program\ncrt msvcrt.dll\nC:\\GAME\\G.EXE\nm C:\\GAME\\M.DLL smc  # x\n")
        def ask(platform, **env):
            with open(said, "w"):
                pass
            r = plain_recipe(**{"platform": platform, "_dir": self.root, "translate.layout": "g.layout",
                                "translate.flags": ["--sse"], "translate.env": env})
            convert.validate(r, "recipe.toml")
            convert.ask_tc_for_ir(r, work, tc)
            with open(said) as f:
                return [line.split() for line in f]
        self.assertEqual(ask("win32"), [])
        asked = ask("win32", TC_IR="all")
        self.assertEqual([os.path.relpath(w[2], work) for w in asked], ["c/GAME/G.EXE", "c/GAME/M.DLL"])
        self.assertTrue(all(w[0] == "all" and {"--can-ir", "--sse", "--functions"} <= set(w) for w in asked), asked)
        asked = ask("dos", TC_IR="all")
        self.assertEqual([os.path.relpath(w[2], work) for w in asked], ["c/GAME/G.EXE"])
        self.assertNotIn("--functions", asked[0], "a real-mode program's recipe has no --functions")
        with self.assertRaises(SystemExit) as e:
            ask("win32", TC_IR="all", TC_FOLD_LOW="1")
        self.assertIn("G.EXE with this recipe's settings: no IR mode for TC_FOLD_LOW", str(e.exception))

    def test_a_bad_file_fails(self):
        rc, out = self.verify(self.crate("good"), self.crate("bad", ll="define i32 @t_401000() {\n  ret i64 1\n}\n"))
        self.assertEqual(rc, 1, out)
        self.assertIn("bad/ir/t_401000.ll", out)

    def test_tc_settings_come_from_the_recipe_only(self):
        env = {"TC_FOLD_LOW": "1", "TC_IR": "0x401000", "TCIR_LLVM_BIN": "/llvm", "TC": "/tc"}
        with mock.patch.dict(os.environ, env), contextlib.redirect_stdout(io.StringIO()) as said:
            plain = convert.recipe_tc_env(plain_recipe())
            ir = convert.recipe_tc_env(plain_recipe(**{"translate.env": {"TC_IR": "all"}}))
        self.assertEqual([k for k in plain if k.startswith("TC_")], [])
        self.assertEqual({k: v for k, v in ir.items() if k.startswith("TC_")}, {"TC_IR": "all"})
        self.assertEqual((ir["TCIR_LLVM_BIN"], ir["TC"], "PATH" in ir), ("/llvm", "/tc", True))
        self.assertIn("TC_FOLD_LOW TC_IR", said.getvalue())
        convert.validate(plain_recipe(**{"translate.env": {"TC_IR": "all"}}), "recipe.toml")
        with self.assertRaises(SystemExit):
            convert.validate(plain_recipe(**{"translate.env": {"TC_IR": "0x401000"}}), "recipe.toml")

    def mode(self, *crates):
        wasm = os.path.join(self.root, "p_bg.wasm")
        with open(wasm, "wb") as f:
            f.write(b"module")
        r = subprocess.run([sys.executable, "-I", os.path.join(REPO, "web", "build_mode.py"), "p", wasm, self.root, *crates],
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        path = os.path.join(self.root, "p.mode.json")
        if not os.path.exists(path):
            return None
        with open(path) as f:
            return json.load(f)

    def test_mode_record(self):
        ir, rust = self.crate("ir"), self.crate("rust", lowered=None)
        got = self.mode(ir)
        self.assertEqual((got["mode"], got["modules"]), ("ir", {"ir": {"ir": 1, "rust": 0, "hooked": 0}}))
        self.assertEqual(got["wasm_sha256"], hashlib.sha256(b"module").hexdigest())
        self.assertEqual(self.mode(rust)["mode"], "rust")
        self.assertEqual(self.mode(ir, rust)["mode"], "mixed")
        self.assertEqual(self.mode(self.crate("lost", ("401000", "402000")))["mode"], "mixed")
        self.assertEqual(self.mode(self.crate("hook", ("401000", "402000"), refused=["402000 hooked"]))["mode"], "ir")
        self.assertEqual(self.mode(ir, self.crate("hooks", lowered=None, hooked=["401000"]), self.crate("res", (), None))["mode"], "ir")
        plain = os.path.join(self.root, "plain", "src")
        os.makedirs(plain)
        self.assertIsNone(self.mode(os.path.dirname(plain)), "no translated crate: no record, and an old one goes")
        with open(os.path.join(plain, "generated.rs"), "w"):
            pass
        self.assertEqual(self.mode(os.path.dirname(plain))["modules"], {"plain": {"ir": 0, "rust": None, "hooked": 0}})


class Gate(unittest.TestCase):
    """The gate's stamp: written only on a pass, tied to its inputs; wasm refuses a translation
    made under other inputs."""

    def test_wasm_refuses_without_a_matching_stamp(self):  # (a DOS recipe: no gate, but the stamp still binds)
        with tempfile.TemporaryDirectory() as root:
            repo, work = os.path.join(root, "repo"), os.path.join(root, "work")
            os.makedirs(os.path.join(repo, "out", "t"))
            os.makedirs(work)
            r = plain_recipe()
            real = convert.REPO
            try:
                convert.REPO = repo
                with self.assertRaises(SystemExit):
                    convert.stage_wasm(r, work)  # no stamp at all
                with open(os.path.join(repo, "out", "t", convert.GATE_STAMP), "w") as f:
                    f.write("something else\n")
                with self.assertRaises(SystemExit):
                    convert.stage_wasm(r, work)  # made under other inputs
            finally:
                convert.REPO = real

    def gate_fixture(self, root):
        rdir = os.path.join(root, "recipe")
        os.makedirs(rdir)
        with open(os.path.join(rdir, "g.layout"), "w") as f:
            f.write("C:\\G.EXE\n")
        r = plain_recipe(**{"platform": "win32", "_dir": rdir, "translate.layout": "g.layout", "tree.root": ""})
        work = os.path.join(root, "work")
        os.makedirs(os.path.join(work, "gate"))
        os.makedirs(os.path.join(work, "c"))
        with open(os.path.join(work, "c", "G.EXE"), "wb") as f:
            f.write(b"MZ one")
        tc = os.path.join(root, "tc")
        with open(tc, "wb") as f:
            f.write(b"tc v1")
        return r, rdir, work, tc

    def test_stamp_follows_the_real_inputs(self):
        """Each source the verdict depends on, changed after a pass, makes the stamp stale: the
        recipe's keys (not the work copies stage_gate refreshes), its .entries and .layer files,
        translate.env, the staged modules, the tc binary and winapi."""
        with tempfile.TemporaryDirectory() as root:
            r, rdir, work, tc = self.gate_fixture(root)
            real = (convert.winapi_functions, convert.tc_binary)
            try:
                convert.winapi_functions = lambda: "kernel32::A\n"
                convert.tc_binary = lambda: tc

                def passed_now():
                    with open(os.path.join(work, "gate", "passed"), "w") as f:
                        f.write(convert.gate_inputs(r, work) + "\n")
                    self.assertTrue(convert.gate_passed(r, work))

                def changes(fn, what):
                    passed_now()
                    fn()
                    self.assertFalse(convert.gate_passed(r, work), what)

                def put(path, data):
                    with open(path, "wb") as f:
                        f.write(data)

                self.assertFalse(convert.gate_passed(r, work))
                changes(lambda: put(os.path.join(rdir, "imports.accepted"), b"gpa:X  # why\n"), "the recipe's accepted keys")
                changes(lambda: put(os.path.join(rdir, "imports.observed"), b"gpa:Y\n"), "the recipe's observed keys")
                changes(lambda: put(os.path.join(rdir, "g.entries"), b"401000\n"), "an entries file")
                os.makedirs(os.path.join(rdir, "keys"))
                r["translate"]["accepted"] = "keys/accepted.txt"
                changes(lambda: put(os.path.join(rdir, "keys", "accepted.txt"), b"gpa:Z  # why\n"), "accepted keys in a subdirectory")
                changes(lambda: put(os.path.join(rdir, "x.layer"), b"module k winapi::k\n"), "a layer file")
                changes(lambda: r["translate"].__setitem__("env", {"TC_HOOK": "0x401000"}), "translate.env")
                changes(lambda: put(os.path.join(work, "c", "G.EXE"), b"MZ two"), "a staged module")
                changes(lambda: put(tc, b"tc v2"), "the tc binary")
                changes(lambda: setattr(convert, "winapi_functions", lambda: "kernel32::A\nkernel32::B\n"), "winapi")
                # The work copies alone don't count: changing one leaves the stamp as it was.
                passed_now()
                put(os.path.join(work, "gate", "imports.accepted"), b"stale copy\n")
                self.assertTrue(convert.gate_passed(r, work))
            finally:
                convert.winapi_functions, convert.tc_binary = real

    def test_stage_gate_drops_work_copies_the_recipe_no_longer_has(self):
        with tempfile.TemporaryDirectory() as root:
            r, rdir, work, tc = self.gate_fixture(root)
            with open(os.path.join(rdir, "imports.accepted"), "w") as f:
                f.write("gpa:X  # why\n")
            for n in ("imports.observed", "imports.pending"):
                with open(os.path.join(work, "gate", n), "w") as f:
                    f.write("stale\n")
            calls = []
            real = (convert.winapi_functions, convert.tc_binary, convert.run)
            try:
                convert.winapi_functions = lambda: "kernel32::A\n"
                convert.tc_binary = lambda: tc
                convert.run = lambda cmd, env=None, **kw: calls.append(env)
                os.environ["IMPORT_GATE"] = "accept"
                convert.stage_gate(r, work)
            finally:
                convert.winapi_functions, convert.tc_binary, convert.run = real
                os.environ.pop("IMPORT_GATE", None)
            self.assertFalse(os.path.exists(os.path.join(work, "gate", "imports.observed")))
            self.assertFalse(os.path.exists(os.path.join(work, "gate", "imports.pending")))
            self.assertEqual(open(os.path.join(work, "gate", "imports.accepted")).read(), "gpa:X  # why\n")
            self.assertNotIn("IMPORT_GATE", calls[0])
            self.assertEqual(calls[0]["GATE_FRESH"], "1")


class Package(unittest.TestCase):
    def test_pending_keys_refuse_packaging_unless_allowed(self):
        with tempfile.TemporaryDirectory() as root:
            work = os.path.join(root, "work")
            for d in ("page", "exe/t_prog", "gate", "c/GAME"):
                os.makedirs(os.path.join(work, d))
            with open(os.path.join(work, "page", "index.html"), "w") as f:
                f.write("<html></html>")
            for n in ("t_prog_bg.wasm", "t_prog.js"):
                with open(os.path.join(work, "exe", "t_prog", n), "wb") as f:
                    f.write(b"x")
            with open(os.path.join(work, "gate", "imports.pending"), "w") as f:
                f.write("# header\nkernel32!Foo\n")
            r = plain_recipe()
            with self.assertRaises(SystemExit):
                convert.stage_package(r, work)
            convert.stage_package(r, work, allow_pending=True)
            self.assertTrue(os.path.isfile(os.path.join(work, "site", "data", "t-index.json")))


class Credits(unittest.TestCase):
    def test_credits_name_transludic_not_the_old_org(self):
        # The project was Utsushi until 2026-12-09; its old GitHub org (utsushiapp) is free to claim.
        with tempfile.TemporaryDirectory() as site:
            r = plain_recipe()
            os.makedirs(os.path.join(site, convert.page_tree(r)))
            convert.credits(r, site)
            with open(os.path.join(site, "credits.html")) as f:
                page = f.read()
            self.assertIn('<a href="https://github.com/transludic/transludic">Transludic</a>', page)
            self.assertNotRegex(page, "(?i)utsushi")


class RecipeFiles(unittest.TestCase):
    """Layout keyword lines and the recipe's own files: no links, nothing outside the recipe."""

    def recipe(self, root, layout):
        rdir = os.path.join(root, "recipe")
        os.makedirs(rdir, exist_ok=True)
        with open(os.path.join(rdir, "g.layout"), "w") as f:
            f.write(layout)
        with open(os.path.join(rdir, "recipe.toml"), "w") as f:
            f.write('id = "t"\nplatform = "win32"\n[source]\nfile = "s.zip"\nsha256 = "' + "0" * 64 + '"\n'
                    '[tree]\nroot = ""\n[tree.files]\n"G.EXE" = "' + "0" * 64 + '"\n'
                    '[translate]\nlayout = "g.layout"\nprog = "t_prog"\n[page]\ntree = "t"\n')
        return rdir

    def test_layout_keyword_lines(self):
        with tempfile.TemporaryDirectory() as root:
            work = os.path.join(root, "work")
            os.makedirs(work)
            ok = "exe_base 0x400000\ndynamic ddraw\ncrt msvcr71.dll\nlayer g.layer\nC:\\G.EXE\n"
            rdir = self.recipe(root, ok)
            with open(os.path.join(rdir, "g.layer"), "w") as f:
                f.write("module k winapi::k\n")
            convert.layout_for(convert.load_recipe(rdir), work)
            for bad in ("layer /etc/passwd\n", "layer ../x.layer\n", "layer missing.layer\n", "crt ../../x.dll\n",
                        "dynamic /tmp/x\n", "exe_base nowhere\n", "layer a.layer b.layer\n", "C:\\G.EXE extra words\n"):
                with self.subTest(line=bad):
                    with open(os.path.join(rdir, "g.layout"), "w") as f:
                        f.write(bad + "C:\\G.EXE\n")
                    with self.assertRaises(SystemExit):
                        convert.layout_for(convert.load_recipe(rdir), work)

    def test_links_in_recipes_are_refused(self):
        with tempfile.TemporaryDirectory() as root:
            rdir = self.recipe(root, "C:\\G.EXE\n")
            os.remove(os.path.join(rdir, "g.layout"))
            os.symlink("/etc/hostname", os.path.join(rdir, "g.layout"))
            with self.assertRaises(SystemExit):
                convert.load_recipe(rdir)
        with tempfile.TemporaryDirectory() as root:
            rdir = self.recipe(root, "C:\\G.EXE\n")
            os.symlink(rdir, os.path.join(root, "linked"))
            with self.assertRaises(SystemExit):
                convert.load_recipe(os.path.join(root, "linked"))

    def test_recipe_under_a_linked_parent(self):
        """Links above the recipe's directory are the machine's (FreeBSD's /home, macOS's /tmp)."""
        with tempfile.TemporaryDirectory() as root:
            real = os.path.join(root, "real")
            os.makedirs(real)
            rdir = self.recipe(real, "exe_base 0x400000\nlayer g.layer\nC:\\G.EXE\n")
            with open(os.path.join(rdir, "g.layer"), "w") as f:
                f.write("module k winapi::k\n")
            os.symlink(real, os.path.join(root, "home"))
            r = convert.load_recipe(os.path.join(root, "home", "recipe"))
            work = os.path.join(root, "home", "work")
            os.makedirs(work)
            convert.layout_for(r, work)
            self.assertTrue(convert.recipe_file(r, "g.layer", "layer"))

    def test_under_a_linked_tmpdir(self):
        """The file-handling tests again, with TMPDIR itself behind a symbolic link."""
        if os.environ.get("CONVERT_TEST_LINKED_TMP"):
            self.skipTest("already the linked run")
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "real"))
            os.symlink(os.path.join(root, "real"), os.path.join(root, "tmp"))
            env = dict(os.environ, TMPDIR=os.path.join(root, "tmp"), CONVERT_TEST_LINKED_TMP="1")
            r = subprocess.run([sys.executable, "-m", "unittest", "test_convert.Stages", "test_convert.RecipeFiles",
                                "test_convert.Win32Translate", "test_convert.Gate"],
                               cwd=HERE, env=env, capture_output=True, text=True, timeout=300)
            self.assertEqual(r.returncode, 0, r.stderr[-3000:])

    def test_work_directory_must_be_new_or_ours(self):
        with tempfile.TemporaryDirectory() as root:
            mine = os.path.join(root, "mine")
            os.makedirs(mine)
            with open(os.path.join(mine, "notes.txt"), "w") as f:
                f.write("the user's own file\n")
            with self.assertRaises(SystemExit):
                convert.mark_work(mine)
            self.assertFalse(os.path.exists(os.path.join(mine, ".gitignore")))
            fresh = os.path.join(root, "fresh")
            convert.mark_work(fresh)
            convert.mark_work(fresh)  # its own work directory again: fine
            self.assertTrue(os.path.isfile(os.path.join(fresh, convert.WORK_MARKER)))


class Serve(unittest.TestCase):
    def test_headers_and_ranges(self):
        import functools, http.server, threading, urllib.request
        sys.path.insert(0, os.path.dirname(HERE))
        import serve
        with tempfile.TemporaryDirectory() as site:
            with open(os.path.join(site, "play.html"), "w") as f:
                f.write("<!doctype html>")
            with open(os.path.join(site, "data.bin"), "wb") as f:
                f.write(bytes(range(100)))
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(serve.Handler, directory=site))
            t = threading.Thread(target=server.serve_forever, daemon=True)
            t.start()
            try:
                base = f"http://127.0.0.1:{server.server_address[1]}/"
                with urllib.request.urlopen(base + "play.html") as resp:
                    self.assertEqual(resp.headers["Cross-Origin-Opener-Policy"], "same-origin")
                    self.assertEqual(resp.headers["Cross-Origin-Embedder-Policy"], "require-corp")
                req = urllib.request.Request(base + "data.bin?v=abc", headers={"Range": "bytes=10-19"})
                with urllib.request.urlopen(req) as resp:
                    self.assertEqual(resp.status, 206)
                    self.assertEqual(resp.headers["Content-Range"], "bytes 10-19/100")
                    self.assertEqual(resp.read(), bytes(range(10, 20)))
                req = urllib.request.Request(base + "data.bin", headers={"Range": "bytes=-5"})
                with urllib.request.urlopen(req) as resp:
                    self.assertEqual(resp.read(), bytes(range(95, 100)))
                req = urllib.request.Request(base + "data.bin", headers={"Range": "bytes=200-"})
                with self.assertRaises(urllib.error.HTTPError) as e:
                    urllib.request.urlopen(req)
                self.assertEqual(e.exception.code, 416)
            finally:
                server.shutdown()
                server.server_close()

if __name__ == "__main__":
    unittest.main()
