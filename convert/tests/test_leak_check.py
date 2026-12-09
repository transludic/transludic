# SPDX-License-Identifier: Apache-2.0
"""convert/leak_check.py: one planted leak of each kind must fail it, and a clean tree must pass.

    python3 -m unittest discover -s convert/tests
"""
import base64
import gzip
import hashlib
import io
import os
import subprocess
import tarfile
import zipfile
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

WASM = b"\0asm\1\0\0\0" + bytes(range(64))


def zip_of(members, stub=b""):
    buf = io.BytesIO()
    buf.write(stub)
    with zipfile.ZipFile(buf, "a" if stub else "w") as z:
        for name, data in members.items():
            z.writestr(name, data)
    return buf.getvalue()


def tgz_of(members):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        for name, data in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def rust_array(data):
    return "pub static DATA: [u8; %d] = [%s];\n" % (len(data), ", ".join(f"0x{b:02x}" for b in data))


# (relative path, content, the kind of finding it must produce)
PLANTS = [
    # Work directories and a recipe's translation, force-added with no markers (a clone has none).
    ("utsushi-work/g/c/GAME/LEVEL1.MAP", b"\1\2\3", "game"),
    ("tools/x/Utsushi-Work/site/index.html", "<html></html>", "game"),
    ("out/x/exe/src/generated.rs", "pub fn f() {}\n", "game"),
    # Archives and compressed files holding a game's file or a translation.
    ("tools/DN3DSW13.SHR", zip_of({"GAME.DAT": GAME_BYTES}, stub=b"MZ" + b"\0" * 62), "game"),
    ("docs/bundle.zip", zip_of({"inner/x.zip": zip_of({"a/GAME.DAT": GAME_BYTES})}), "game"),
    ("docs/bundle.tgz", tgz_of({"GAME.DAT": GAME_BYTES}), "game"),
    ("web/prog.wasm.gz", gzip.compress(WASM), "game"),
    ("web/blob.gz", gzip.compress(WASM), "game"),
    # Game data extensions.
    ("assets/PAK0.PAK", b"PACK", "game"),
    ("assets/music.ogg", b"OggS", "game"),
    ("assets/levels.dat", b"\1", "game"),
    ("assets/prog.wasm", b"not even wasm", "game"),
    # Embedded in source: a Rust byte array of a wasm module, base64 of a game's file in a .ts, a
    # \\x-escaped zip holding a game's file.
    ("src/blob.rs", rust_array(WASM), "game"),
    ("web/blob.ts", "export const B = \"" + base64.b64encode(WASM).decode() + "\";\n", "game"),
    ("web/blob2.ts", "export const B = \"" + base64.b64encode(GAME_BYTES).decode() + "\";\n", "game"),
    ("src/esc.rs", "const Z: &[u8] = b\"" + "".join(f"\\x{b:02x}" for b in zip_of({"GAME.DAT": GAME_BYTES})) + "\";\n", "game"),
    # Base64 wrapped at 76 columns, as quoted and concatenated lines; a 0x-prefixed hex run.
    ("web/wrapped.ts", "export const B =\n" + "".join(f'  "{base64.b64encode(WASM * 4).decode()[i:i + 76]}" +\n'
                                                       for i in range(0, len(base64.b64encode(WASM * 4)), 76)) + '  "";\n', "game"),
    ("src/hex.rs", "const H: &str = \"0x" + (WASM * 3).hex() + "\";\n", "game"),
    # A recipe's translation from outside the repository: an out/ directory that isn't the project's own.
    ("out/some-other-game/prog/src/lib.rs", "fn main() {}\n", "game"),
    # A game's file at an allow-listed path: the allow-list never covers a recipe-listed hash.
    ("out/winapi/data/00400000.raw", GAME_BYTES, "game"),
    # An executable image under a path the old allow-list took by its shape alone.
    ("out/prog/data/00400000.raw", b"MZ\x90\x00" + b"\0" * 64, "game"),
    ("win32/tests/thing/thing.exe", b"MZ\x90\x00" + b"\0" * 64, "game"),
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
            write(root, "out/winapi/data/00400000.raw", b"tc's image of a test program")
            write(root, "engine/table.rs", rust_array(bytes(range(200))))
            r = self.run_check(root, ["recipes/x/recipe.toml", "docs/CONVERTING.md", "convert/ok.py", "engine/old.rs",
                                      "out/winapi/data/00400000.raw", "engine/table.rs"])
            self.assertEqual(r.returncode, 0, r.stdout)

    def test_recipe_hashes_in_any_form(self):
        """Uppercase hashes, inline tables, the installer's own hash, and recipes outside recipes/."""
        other = b"another file of the game\n"
        installer = b"the installer itself\n"
        recipe = (f'id = "y"\n[source]\nsha256 = "{hashlib.sha256(installer).hexdigest().upper()}"\n'
                  f'[tree]\nfiles = {{ "A.DAT" = "{hashlib.sha256(other).hexdigest().upper()}" }}\n')
        for where in ("recipes/y/recipe.toml", "elsewhere/y/recipe.toml"):
            for planted in (other, installer):
                with self.subTest(where=where, planted=planted), tempfile.TemporaryDirectory() as root:
                    write(root, where, recipe)
                    write(root, "assets/x.bin2", planted)
                    r = self.run_check(root, [where, "assets/x.bin2"])
                    self.assertEqual(r.returncode, 1, r.stdout)
                    self.assertIn("assets/x.bin2: game: a game's file", r.stdout)

    def test_out_recipe_id_by_directory_name(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "recipes/some-game/recipe.toml", "# no id line\n")
            write(root, "out/some-game/prog/src/lib.rs", "fn main() {}\n")
            r = self.run_check(root, ["recipes/some-game/recipe.toml", "out/some-game/prog/src/lib.rs"])
            self.assertEqual(r.returncode, 1, r.stdout)

    def test_symlinks_fail(self):
        with tempfile.TemporaryDirectory() as root:
            write(root, "recipes/x/recipe.toml", RECIPE)
            os.makedirs(os.path.join(root, "docs"))
            os.symlink("/etc/hostname", os.path.join(root, "docs", "link"))
            r = self.run_check(root, ["recipes/x/recipe.toml", "docs/link"])
            self.assertEqual(r.returncode, 1, r.stdout)
            self.assertIn("docs/link: game: a symbolic link", r.stdout)

    def test_allow_list_pins_path_and_hash(self):
        """The project's own executables pass only at their listed path with their listed hash."""
        exe = b"MZ\x90\x00" + b"\0" * 64
        allow = {"out/prog/data/00400000.raw": hashlib.sha256(exe).hexdigest()}
        with tempfile.TemporaryDirectory() as root:
            write(root, "out/prog/data/00400000.raw", exe)
            write(root, "out/other/data/00400000.raw", exe)
            found, _ = leak_check.check(root, ["out/prog/data/00400000.raw", "out/other/data/00400000.raw"], [], set(), allow=allow)
            self.assertEqual([f[0] for f in found], ["out/other/data/00400000.raw"])
            write(root, "out/prog/data/00400000.raw", exe + b"changed")
            found, _ = leak_check.check(root, ["out/prog/data/00400000.raw"], [], set(), allow=allow)
            self.assertEqual(len(found), 1)

    def test_this_repository_passes(self):
        """The repository itself (tracked and untracked files that git doesn't ignore)."""
        r = subprocess.run([sys.executable, "-I", CHECK], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout[-3000:])


if __name__ == "__main__":
    unittest.main()
