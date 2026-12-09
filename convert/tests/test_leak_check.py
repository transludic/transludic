# SPDX-License-Identifier: Apache-2.0
"""convert/leak_check.py: one planted leak of each kind must fail it, and a clean tree must pass.

    python3 -m unittest discover -s convert/tests
"""
import hashlib
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
CHECK = os.path.join(os.path.dirname(HERE), "leak_check.py")
sys.path.insert(0, os.path.dirname(HERE))
import leak_check  # noqa: E402

# A made-up identifier for the deny list: the real list is hashes only, and so is this one.
FAKE_ID = "someone.private" + "@" + "mail.test"
FAKE_HASH = hashlib.sha256(FAKE_ID.encode()).hexdigest()
# A made-up word for the wording list, planted the same way: the real list is hashes only.
FAKE_WORD = "zorblatt"
FAKE_WORD_HASH = hashlib.sha256(FAKE_WORD.encode()).hexdigest()

GAME_BYTES = b"not really a game file, but a recipe lists its hash\n"
RECIPE = f'''id = "x"
[tree.files]
"GAME.DAT" = "{hashlib.sha256(GAME_BYTES).hexdigest()}"
'''

# (relative path, content, the kind of finding it must produce)
PLANTS = [
    ("docs/a.md", "see /home/" + "alice/src/thing", "path"),
    ("docs/b.md", "built in /tmp/" + "tool-1000/stuff", "path"),
    ("convert/c.py", "contact: " + FAKE_ID, "identity"),
    ("keys/my_token.txt", "x", "secret"),
    ("docs/d.md", "-----BEGIN " + "OPENSSH PRIVATE KEY-----", "secret"),
    ("assets/GAME.DAT", GAME_BYTES, "game"),
    ("assets/maps.grp", b"KenSilverman", "game"),
    ("bin/tool.exe", b"MZ\x90\x00" + b"\x00" * 64, "game"),
    ("convert/e.py", "# server at 127.0.0.1:" + "5443 for this", "host"),
    ("convert/f.py", "# made by the " + FAKE_WORD.upper() + " tool", "wording"),
    ("recipes/g/run.sh", "tools/" + FAKE_WORD + ".sh first", "wording"),
    ("docs/CONVERTING.md", "see issue " + "412 for why", "wording"),
    ("recipes/g/notes.md", "from session" + "_0123456789abcdef", "wording"),
    ("convert/h.py", "write to someone" + "@" + "realmail.org", "email"),
    # A translated program's wasm, deep in some directory (a work directory left in a subfolder).
    ("tools/x/utsushi-work/game/site/wasm/g_prog_bg.wasm", b"\0asm\1\0\0\0" + b"\0" * 32, "game"),
    # A game data file with a Build-engine extension.
    ("assets/TILES000.ART", b"\1\0\0\0", "game"),
    # A build path inside a binary file.
    ("bin/data.raw", b"\0\1\2" + ("/home/" + "alice/build/x.o").encode() + b"\0", "path"),
    ("bin/data2.raw", b"\0\1\2" + FAKE_ID.encode() + b"\0", "identity"),
]


def write(root, rel, content):
    p = os.path.join(root, rel)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "wb") as f:
        f.write(content if isinstance(content, bytes) else content.encode())


class LeakCheck(unittest.TestCase):
    def run_check(self, root, files):
        return subprocess.run([sys.executable, "-I", CHECK, "--root", root, "--deny-hash", FAKE_HASH,
                               "--private-hash", FAKE_WORD_HASH, "--files", *files],
                              capture_output=True, text=True)

    def test_each_kind_fails(self):
        for rel, content, kind in PLANTS:
            with self.subTest(rel=rel, kind=kind), tempfile.TemporaryDirectory() as root:
                write(root, "recipes/x/recipe.toml", RECIPE)
                write(root, rel, content)
                r = self.run_check(root, ["recipes/x/recipe.toml", rel])
                self.assertEqual(r.returncode, 1, r.stdout)
                self.assertIn(f": {kind}:", r.stdout)

    def test_marked_directories_fail_at_any_depth(self):
        """Anything under a directory convert.py marked (a work directory, out/<id>/), however deep,
        including files with harmless names and contents."""
        with tempfile.TemporaryDirectory() as root:
            write(root, "recipes/x/recipe.toml", RECIPE)
            write(root, "a/b/work/.utsushi-work", "marker\n")
            write(root, "a/b/work/c/GAME/readme.txt", "hello\n")
            write(root, "out/game/.utsushi-convert", "marker\n")
            write(root, "out/game/exe/src/lib.rs", "mod generated;\n")
            files = ["recipes/x/recipe.toml", "a/b/work/c/GAME/readme.txt", "out/game/exe/src/lib.rs"]
            r = self.run_check(root, files)
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn("a/b/work/c/GAME/readme.txt: game: inside a convert.py work or translation directory (a/b/work)", r.stdout)
            self.assertIn("out/game/exe/src/lib.rs: game: inside a convert.py work or translation directory (out/game)", r.stdout)

    def test_clean_tree_passes(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "recipes/x/recipe.toml", RECIPE)
            write(root, "docs/CONVERTING.md", "Serve it at http://localhost:8080/ in the browser of your choice.\n"
                                              "Paths like /home/me/games are placeholders. Mail noreply@example.com.\n")
            write(root, "convert/ok.py", "# plain words only\n")
            write(root, "engine/old.rs", "// an older comment: the " + FAKE_WORD + " tool, see issue " + "12\n")
            write(root, "out/prog/data/00400000.raw", b"MZ\x90\x00")
            r = self.run_check(root, ["recipes/x/recipe.toml", "docs/CONVERTING.md", "convert/ok.py", "engine/old.rs",
                                      "out/prog/data/00400000.raw"])
            self.assertEqual(r.returncode, 0, r.stdout)

    def test_this_repository_passes(self):
        """The repository itself (tracked and untracked files that git doesn't ignore)."""
        r = subprocess.run([sys.executable, "-I", CHECK], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout[-3000:])


if __name__ == "__main__":
    unittest.main()
