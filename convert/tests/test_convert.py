# SPDX-License-Identifier: Apache-2.0
"""convert/convert.py's data stages and the recipes, without any game file:

    python3 -m unittest discover -s convert/tests
"""
import hashlib
import io
import os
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

if __name__ == "__main__":
    unittest.main()
