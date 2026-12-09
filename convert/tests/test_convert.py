# SPDX-License-Identifier: Apache-2.0
"""convert/convert.py's data stages and the recipes, without any game file:

    python3 -m unittest discover -s convert/tests
"""
import hashlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
import zipfile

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


class Gate(unittest.TestCase):
    """The gate's stamp: written only on a pass, tied to its inputs; wasm refuses a translation
    made under other inputs."""

    def test_wasm_refuses_without_a_matching_stamp(self):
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

    def test_stamp_follows_the_inputs(self):
        with tempfile.TemporaryDirectory() as root:
            rdir = os.path.join(root, "recipe")
            os.makedirs(rdir)
            with open(os.path.join(rdir, "g.layout"), "w") as f:
                f.write("C:\\G.EXE\n")
            r = plain_recipe(**{"platform": "win32", "_dir": rdir, "translate.layout": "g.layout", "tree.root": ""})
            work = os.path.join(root, "work")
            os.makedirs(os.path.join(work, "gate"))
            real = convert.winapi_functions
            try:
                convert.winapi_functions = lambda: "kernel32::A\n"
                a = convert.gate_inputs(r, work)
                self.assertFalse(convert.gate_passed(r, work))
                with open(os.path.join(work, "gate", "passed"), "w") as f:
                    f.write(a + "\n")
                self.assertTrue(convert.gate_passed(r, work))
                convert.winapi_functions = lambda: "kernel32::A\nkernel32::B\n"  # winapi changed
                self.assertFalse(convert.gate_passed(r, work))
                convert.winapi_functions = lambda: "kernel32::A\n"
                with open(os.path.join(work, "gate", "imports.accepted"), "w") as f:
                    f.write("gpa:X  # why\n")  # the keys changed
                self.assertFalse(convert.gate_passed(r, work))
            finally:
                convert.winapi_functions = real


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
