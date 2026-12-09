#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Check that nothing private is in the repository: run before every commit and in CI.

    python3 convert/leak_check.py [--root DIR] [--strict PATH]... [--report] [--files F...]

Files checked: everything git tracks plus untracked files that aren't ignored (so a file is caught
before it is committed), or the --files given. Fails (exit 1), anywhere in the tree, on:
  path      an absolute path into someone's home directory or a temporary build directory
            (/home/<name>/, /Users/<name>/, /tmp/<tool>-<uid>/...); documentation placeholders
            such as /home/me/ or /home/user/ are allowed
  identity  a personal identifier from the deny list below, kept as sha256 hashes so the list
            itself names no one: e-mail addresses, user and host names, the private work
            directory's name (each word of a file is hashed and compared)
  secret    a credentials file (*_token.txt, .env, rclone.conf, wrangler.toml, *.pem, id_rsa...)
            or a secret's shape in a file (private keys, GitHub, AWS and Slack tokens)
  game      a file whose sha256 is one a recipe lists (a game's file), a file with a game data
            extension, an executable image (MZ/PE/LE) outside the upstream test programs'
            images (out/*/data/*.raw) and the project's own test programs (win32/tests/*/*.exe),
            any WebAssembly module (a translated program), and any file in or under a directory
            convert.py marked as a work directory or a translation (out/<id>/), at any depth
  host      a private network address or a dev server address with a port (127.0.0.1:<port>,
            localhost:<port>, 192.168.x.x, 10.x.x.x) in the strict paths, where docs should say
            localhost:8080 or similar; localhost:8080 and :8000 are allowed
Fails only in the strict paths (default: convert/, recipes/, docs/CONVERTING.md, the conversion
tooling and its docs) on:
  wording   development-process wording that doesn't belong in public docs or code: words from a
            second hashed list (the private development tree and its tools, the tools used to
            write code and their attribution lines, the internal names for workers and work
            streams), session links, and private issue numbers
The path and identity checks read binary files too (a build path can sit in an executable); the
others read text only. Nothing is exempt, this file and its test included: they spell no listed
word, and the test plants made-up ones through the options below.
  email     any e-mail address other than placeholders (example.com/.org, noreply addresses)
--report also counts the wording outside the strict paths (not a failure: the engine's older
comments), for a cleanup baseline.
--deny-hash H and --private-hash H add a sha256 to the identity and wording lists.
"""
import argparse
import base64
import binascii
import bz2
import fnmatch
import gzip
import hashlib
import io
import lzma
import os
import re
import subprocess
import sys
import tarfile
import tomllib
import zipfile

# sha256 of lowercase identifiers that must appear nowhere: e-mail addresses, the local user name
# and host name of the machine the project is developed on.
DENY_SHA256 = {
    "0869aab8aa2097d6d90fcbe5872bb10f9fa7f3c8fc6a79bab9c82ef198286727",
    "5142e6d625429f7481458272663c727bb46336d4be7c6e1b141aeb28c8a94dd6",
    "d896ceac36d49b256c3f584345f97382b8d70bb45d7638441dbba705cdce71b7",
    "ddd45526a504447066e1b8f5dba4316c7354030d65c4607bf2e55c962526c5c0",
    "dbd8145973afb1ae075260ea4982e29e0eb7f823204ec6b5672fa59413c7984c",
}
# sha256 of words for the wording rule: the names of the private development tree and its internal
# tools (the build queue, merge queue, publishing), the code-writing tools and their attribution
# lines, and the internal names for workers and work streams. Fine in the engine's older comments,
# not in the public tooling.
PRIVATE_SHA256 = {
    "c857d09db23e6822e3600bc06ad8d58f92ed62bc8efd81c753f77048662cb97d",
    "c70eca6b0f88f44d81a41311647e50fda1ac454ec04ffd442b0eb4743a993131",
    "7813670ff886c2f9397c151cf25b097663b3b1edda5c403ebf162982972b2c8e",
    "55383d1dc3467942036e90f3bf012f06e27e4ad28469fafa186a6966f29b1748",
    "d4f0bc5a29de06b510f9aa428f1eedba926012b591fef7a518e776a7c9bd1824",
    "8c70b25cbbbe8e7935bbc70516181551934ae5e917b40d25c4a72bbbd865f2e4",
    "d93244e7b08131ef10eda16a0717627450cf0e51d1ca713c41d301a51b9a6e54",
    "ff1789b2348ddbc2fce24d324818044ca7d12602a1f47b27d6834472f0c5f96b",
    "1e97d4633afe9fc06cf7237f41c18c8ba2ab84838d9d6bf35139bd89f7b6e414",
    "c24d7a1ac358c6d72585fbf923f550939f2b024767bfe7671bf983603f6316a4",
    "6f743218af12e208d9068ff238cc3be66fdb6fec600ee899230bef45285e1985",
    "ca5cf6140e359a8e32d5c75fb2cd12bfee7b056717963ac0a7f7e413fa13fe91",
    "11ded0dc9756ae8a7faa1548a76c6bed0be1bffc96f82af5e298b676eda49f95",
    "738d803c2a98f8b4b0e51ebc616021d8f92af087244999d174ffad6d1928c2ad",
    "3deaab71d051e5609135de5917f5cf2170e0b48154754ef6abe7056fe129ed81",
    "0a7128775496b8adb43271acc4f77a402013b68aa59b2cdfb1edc09101baa04d",
    "2b39db34069abdae2fc12a5e6c6074666f7bbcab3e7cdf07da89f904cf1d12a4",
    "7d6aecf69dc3ec4ad90fd22a089e3190e7970e89907f8277862e43c17d90ca7f",
    "a66be4a22d1d0f559e3611e8fd6665ba8bf01e4851a20d2c80d0d074738d3046",
    "2bf7fc72ca80b35a1b05ca5f33c86b585a3322a6af4544c971efa40481cfb52e",
    "f416022dde417d12b5e6b1600c5c7c10ed2de989f1e0b55c358c496452037807",
    "9830149e613e9ad6bbd07d666c1e01353220945beaf7c15e7ffce47e1fd304c8",
    "6ae8563226704d90dad265463de21a1c05fb9b1ff0a97e93568763385c631543",
}
STRICT_DEFAULT = ["convert/", "recipes/", "docs/CONVERTING.md"]

PATH_RE = re.compile(r"(/home/(?!(me|user|you|USER|name|runner|<[^>]*>)/)[A-Za-z0-9._-]+/|/Users/(?!(me|user|you|USER|name|runner)/)[A-Za-z0-9._-]+/"
                     r"|/tmp/[a-z]+-\d{3,}/)")
SECRET_NAMES = ["*_token.txt", "*token*.txt", ".env", ".env.*", "rclone.conf", "wrangler.toml", "*.pem", "id_rsa*",
                "id_ed25519*", ".netrc", "credentials.json", ".dev.vars"]
SECRET_RE = re.compile(r"-----BEGIN (RSA |EC |OPENSSH |DSA |)PRIVATE KEY-----|\bghp_[A-Za-z0-9]{36}\b|\bgithub_pat_[A-Za-z0-9_]{40,}"
                       r"|\bAKIA[0-9A-Z]{16}\b|\bxox[abprs]-[A-Za-z0-9-]{10,}")
GAME_EXT = re.compile(r"\.(grp|mpq|pk3|pk4|pak|wad|gob|rez|u|utx|unr|uax|umx|dmo|rts|bik|smk|iso|bin|cue|mdf|nrg|cab|hdr|art|con|voc|kvx"
                      r"|ogg|dat|shr|wasm)(\.(gz|bz2|xz))?$", re.I)
# Markers convert/convert.py leaves: a work directory (the game's files, its build, the site) and a
# translated program's crates under out/<id>/. Every file below either is the game's or made from it.
MARKERS = (".utsushi-work", ".utsushi-convert")
# A path with this component is a convert.py work directory (its default name), wherever it is and
# whatever git ignores: its markers are themselves ignored, so a clone never has them.
WORK_DIR_NAME = "utsushi-work"
# The project's own files that the game and executable rules would otherwise refuse: the upstream
# test programs' images and the project's own test executables, each pinned by path and sha256.
ALLOW_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "leak_allow.sha256")
# Limits for looking inside archives and embedded blobs (a decompression bomb must not stall CI).
NEST_DEPTH = 4
NEST_BYTES = 1 << 30
# Embedded data in text: runs of byte literals (0x12, 255, b"\x12"), base64 and hex, decoded and
# checked like a file. Shorter runs are left alone (tables of constants, hashes).
BYTE_RUN_RE = re.compile(r"(?:(?:0[xX][0-9a-fA-F]{1,2}|\d{1,3})(?:u8)?\s*,\s*){63,}(?:0[xX][0-9a-fA-F]{1,2}|\d{1,3})")
ESC_RUN_RE = re.compile(r"(?:\\x[0-9a-fA-F]{2}){64,}")
B64_RUN_RE = re.compile(r"[A-Za-z0-9+/]{44,}={0,2}")
HEX_RUN_RE = re.compile(r"(?:\b|(?<=0[xX]))[0-9a-fA-F]{256,}\b")
# Base64 wrapped over lines (76 columns, quoted and concatenated): consecutive lines whose only
# long token is base64 are joined before decoding.
B64_LINE_RE = re.compile(r"[A-Za-z0-9+/]{40,}={0,2}")
HOST_RE = re.compile(r"\b(127\.0\.0\.1|localhost|0\.0\.0\.0):(?!(8080|8000)\b)\d{2,5}\b|\b192\.168\.\d{1,3}\.\d{1,3}\b|\b10\.\d{1,3}\.\d{1,3}\.\d{1,3}\b")
WORDING = [
    ("session link", re.compile(r"\bsession_[0-9A-Za-z]{12,}|/code/sess[i]on", re.I)),
    ("issue number", re.compile(r"\bissues? #?\d{2,5}\b|\bissues/\d{3,4}\b", re.I)),
]
EMAIL_RE = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
EMAIL_OK = re.compile(r"@(example\.(com|org|net)|users\.noreply\.github\.com)$|^noreply@", re.I)
WORD_RE = re.compile(rb"[A-Za-z0-9._%+@-]+")


def files_of(root):
    def git(*args):
        r = subprocess.run(["git", "-C", root, *args], capture_output=True, text=True, check=True)
        return [f for f in r.stdout.split("\0") if f]
    return sorted(set(git("ls-files", "-z") + git("ls-files", "-z", "--others", "--exclude-standard")))


def recipe_hashes(root, files=()):
    """Every sha256 any recipe lists (the game's own files and installers), in any case and any
    TOML form, from every recipe.toml: under recipes/ and anywhere else among the files checked.
    Returns ({sha256: where}, {recipe ids})."""
    out, ids = {}, set()
    paths = set()
    rdir = os.path.join(root, "recipes")
    if os.path.isdir(rdir):
        for d, _, names in os.walk(rdir):
            paths.update(os.path.join(d, n) for n in names if n == "recipe.toml")
    paths.update(os.path.join(root, f) for f in files if os.path.basename(f) == "recipe.toml")
    for p in sorted(paths):
        if not os.path.isfile(p) or os.path.islink(p):
            continue
        rel = os.path.relpath(os.path.dirname(p), root)
        ids.add(os.path.basename(os.path.dirname(p)))
        text = open(p, "rb").read().decode("utf-8", "replace")
        try:
            data = tomllib.loads(text)
            if isinstance(data.get("id"), str):
                ids.add(data["id"])
        except tomllib.TOMLDecodeError:
            pass
        # Every 64-digit hex string in the file, whatever its case or the table form around it.
        for m in re.finditer(r"(?<![0-9A-Fa-f])[0-9A-Fa-f]{64}(?![0-9A-Fa-f])", text):
            out.setdefault(m.group(0).lower(), f"{rel}/recipe.toml")
    return out, ids


def load_allow(path=ALLOW_FILE):
    """{path: sha256} of the project's own files the game rules allow."""
    allow = {}
    if os.path.isfile(path):
        for line in open(path):
            line = line.split("#")[0].strip()
            if line and not line.startswith("dir "):
                h, rel = line.split(None, 1)
                allow[rel.strip()] = h.lower()
    return allow


def load_out_dirs(path=ALLOW_FILE):
    """The project's own program directories under out/ ("dir out/<name>/" lines), or None when
    the file lists none (then out/ isn't restricted)."""
    dirs = set()
    if os.path.isfile(path):
        for line in open(path):
            f = line.split("#")[0].split()
            if len(f) == 2 and f[0] == "dir" and f[1].startswith("out/"):
                dirs.add(f[1].strip("/").split("/")[1])
    return dirs or None


def nested(body, depth=0, budget=None):
    """(label, bytes) for what is inside body: zip members (self-extracting ones too), tar members,
    and gzip, bzip2 and xz contents, recursively, within NEST_DEPTH and NEST_BYTES."""
    budget = budget if budget is not None else [NEST_BYTES]
    if depth >= NEST_DEPTH or budget[0] <= 0:
        return
    bio = io.BytesIO(body)
    inner = []
    try:
        if zipfile.is_zipfile(bio):
            with zipfile.ZipFile(bio) as z:
                for info in z.infolist():
                    if not info.is_dir() and info.file_size <= budget[0]:
                        inner.append((info.filename, z.read(info)))
    except (zipfile.BadZipFile, OSError, RuntimeError, NotImplementedError, EOFError, ValueError):
        pass
    if not inner:
        try:
            with tarfile.open(fileobj=io.BytesIO(body), mode="r:*") as t:
                for m in t.getmembers():
                    if m.isfile() and m.size <= budget[0]:
                        f = t.extractfile(m)
                        if f:
                            inner.append((m.name, f.read()))
        except (tarfile.TarError, OSError, EOFError, ValueError, lzma.LZMAError):
            pass
    if not inner:
        for magic, fn, name in ((b"\x1f\x8b", gzip.decompress, "(gzip)"), (b"BZh", bz2.decompress, "(bzip2)"),
                                (b"\xfd7zXZ", lzma.decompress, "(xz)")):
            if body.startswith(magic):
                try:
                    inner.append((name, fn(body)))
                except (OSError, EOFError, ValueError, lzma.LZMAError):
                    pass
    for label, data in inner:
        budget[0] -= len(data)
        if budget[0] < 0:
            return
        yield label, data
        for sub, d in nested(data, depth + 1, budget):
            yield f"{label}/{sub}", d


def embedded(text):
    """(label, bytes) for data embedded in a text file: byte-literal arrays, \\x escape runs, base64
    and long hex runs, decoded."""
    for m in BYTE_RUN_RE.finditer(text):
        vals = [int(v, 16) if v.lower().startswith("0x") else int(v) for v in re.findall(r"0[xX][0-9a-fA-F]{1,2}|\d{1,3}", m.group(0))]
        if all(v < 256 for v in vals):
            yield "byte array", bytes(vals)
    for m in ESC_RUN_RE.finditer(text):
        yield "escaped bytes", bytes.fromhex(m.group(0).replace("\\x", ""))
    for m in B64_RUN_RE.finditer(text):
        v = m.group(0)
        try:
            yield "base64", base64.b64decode(v + "=" * (-len(v) % 4), validate=True)
        except (binascii.Error, ValueError):
            pass
    run = []
    for line in text.splitlines() + [""]:
        toks = B64_LINE_RE.findall(line)
        if len(toks) == 1:
            run.append(toks[0])
            if not toks[0].endswith("="):
                continue
        if len(run) > 1:
            v = "".join(run)
            try:
                yield "wrapped base64", base64.b64decode(v + "=" * (-len(v) % 4), validate=True)
            except (binascii.Error, ValueError):
                pass
        run = []
    for m in HEX_RUN_RE.finditer(text):
        if len(m.group(0)) % 2 == 0:
            yield "hex", bytes.fromhex(m.group(0))


def game_content(data, games):
    """Why these bytes are a game's file or made from one, or None."""
    h = hashlib.sha256(data).hexdigest()
    if h in games:
        return f"a game's file ({games[h]})"
    if data[:4] == b"\0asm":
        return "a WebAssembly module (a translated program)"
    if data[:2] == b"MZ":
        return "an executable image (MZ header)"
    return None


def strict(rel, prefixes):
    return any(rel == p or (p.endswith("/") and rel.startswith(p)) for p in prefixes)


def marked_dir(root, rel, cache):
    """The nearest directory above rel (within root) holding a convert.py marker, or None."""
    d = os.path.dirname(rel)
    while True:
        if d not in cache:
            cache[d] = any(os.path.isfile(os.path.join(root, d, m)) for m in MARKERS)
        if cache[d]:
            return d or "."
        if not d:
            return None
        d = os.path.dirname(d)


def check(root, files, prefixes, deny, report=False, private=PRIVATE_SHA256, allow=None):
    findings, baseline = [], {}
    games, ids = recipe_hashes(root, files)
    if allow is None:
        allow, out_dirs = load_allow(), load_out_dirs()
    else:
        out_dirs = None
    marks = {}
    for rel in files:
        path = os.path.join(root, rel)
        parts = rel.replace("\\", "/").split("/")
        # Where it is: a work directory (by name, at any depth) or a recipe's translation
        # (out/<recipe id>/), whatever markers or ignore files say.
        if any(p.lower() == WORK_DIR_NAME for p in parts[:-1]):
            findings.append((rel, "game", f"inside a {WORK_DIR_NAME}/ directory (a convert.py work directory)"))
        if len(parts) > 2 and parts[0] == "out" and parts[1] in ids:
            findings.append((rel, "game", f"inside out/{parts[1]}/ (a recipe's translated game code)"))
        elif len(parts) > 2 and parts[0] == "out" and out_dirs is not None and parts[1] not in out_dirs:
            # A recipe from outside the repository translates into out/<its id>/ too: any out/
            # directory that isn't one of the project's own programs is refused.
            findings.append((rel, "game", f"inside out/{parts[1]}/, which isn't one of the project's own programs "
                                          f"(convert/leak_allow.sha256 'dir' lines)"))
        if os.path.islink(path):
            findings.append((rel, "game", "a symbolic link (not allowed in the repository: it could point at anything)"))
            continue
        if not os.path.isfile(path):
            continue
        name = os.path.basename(rel)
        body = open(path, "rb").read()
        is_strict = strict(rel, prefixes)
        if any(fnmatch.fnmatch(name, p) for p in SECRET_NAMES):
            findings.append((rel, "secret", f"a credentials file name ({name})"))
        h = hashlib.sha256(body).hexdigest()
        # An allow-listed file (the project's own executable, at its path with its hash) is let off
        # the executable and extension rules only: never a recipe-listed hash or what's inside it.
        allowed = allow.get(rel) == h
        if h in games:
            findings.append((rel, "game", game_content(body, games)))
        elif not allowed and game_content(body, games):
            findings.append((rel, "game", game_content(body, games)))
        if GAME_EXT.search(rel) and not allowed:
            findings.append((rel, "game", "a game data file extension"))
        # Inside archives and compressed files, at any depth.
        for label, data in nested(body):
            why = game_content(data, games)
            if why:
                findings.append((rel, "game", f"{label}: {why}"))
            elif GAME_EXT.search(label):
                findings.append((rel, "game", f"{label}: a game data file extension"))
        if name in MARKERS:
            findings.append((rel, "game", "a convert.py work or translation marker"))
        m = marked_dir(root, rel, marks)
        if m:
            findings.append((rel, "game", f"inside a convert.py work or translation directory ({m})"))
        binary = b"\0" in body[:8192]
        # Data embedded in text (byte arrays, escapes, base64, hex), decoded, and inside that.
        if not binary:
            text = body.decode("utf-8", "replace")
            for label, data in embedded(text):
                why = game_content(data, games)
                inner = None if why else next(((l, w) for l, d in nested(data) for w in [game_content(d, games)] if w), None)
                if why or inner:
                    findings.append((rel, "game", f"embedded {label}: " + (why or f"{inner[0]}: {inner[1]}")))
        # Words: hashed and compared with both lists (binary files too, for the identity list).
        for w in set(WORD_RE.findall(body)):
            for t in {w.lower(), w.lower().strip(b"._-"), w.lower().split(b".")[0]}:
                d = hashlib.sha256(t).hexdigest()
                if d in deny:
                    findings.append((rel, "identity", "a personal identifier from the deny list"))
                elif d in private and not binary:
                    if is_strict:
                        findings.append((rel, "wording", "a word from the hashed wording list"))
                    else:
                        baseline["hashed wording list"] = baseline.get("hashed wording list", 0) + 1
        # Paths: in binary files too (latin-1 keeps every byte).
        text = body.decode("latin-1" if binary else "utf-8", "replace")
        for lineno, line in enumerate(text.splitlines(), 1):
            where = f"{rel}:{lineno}"
            m = PATH_RE.search(line)
            if m:
                findings.append((where, "path", m.group(0)))
            if binary:
                continue
            m = SECRET_RE.search(line)
            if m:
                findings.append((where, "secret", m.group(0)[:16] + "..."))
            for kind, rx in WORDING:
                m = rx.search(line)
                if not m:
                    continue
                if is_strict:
                    findings.append((where, "wording", f"{kind}: {m.group(0)!r}"))
                else:
                    baseline[kind] = baseline.get(kind, 0) + 1
            if is_strict:
                m = HOST_RE.search(line)
                if m:
                    findings.append((where, "host", m.group(0)))
                for e in EMAIL_RE.findall(line):
                    if not EMAIL_OK.search(e):
                        findings.append((where, "email", "an e-mail address"))
    # One finding of a kind per file and line is enough.
    seen, out = set(), []
    for f in findings:
        key = (f[0], f[1], f[2])
        if key not in seen:
            seen.add(key)
            out.append(f)
    return out, baseline


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    ap.add_argument("--strict", action="append", help="a path (prefix with a trailing /) held to the wording rules")
    ap.add_argument("--report", action="store_true")
    ap.add_argument("--deny-hash", action="append", default=[])
    ap.add_argument("--private-hash", action="append", default=[])
    ap.add_argument("--files", nargs="*")
    a = ap.parse_args()
    root = os.path.abspath(a.root)
    files = a.files if a.files is not None else files_of(root)
    findings, baseline = check(root, files, a.strict or STRICT_DEFAULT, DENY_SHA256 | set(a.deny_hash), a.report,
                                 PRIVATE_SHA256 | set(a.private_hash))
    for where, kind, what in findings:
        print(f"{where}: {kind}: {what}")
    if a.report:
        print("wording outside the strict paths (not a failure): " +
              (", ".join(f"{k} {n}" for k, n in sorted(baseline.items())) or "none"))
    if findings:
        print(f"leak check: FAILED, {len(findings)} findings in {len(files)} files")
        return 1
    print(f"leak check: ok ({len(files)} files)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
