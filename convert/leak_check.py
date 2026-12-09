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
import fnmatch
import hashlib
import os
import re
import subprocess
import sys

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
GAME_EXT = re.compile(r"\.(grp|mpq|pk3|pk4|wad|gob|rez|u|utx|unr|uax|umx|dmo|rts|bik|smk|iso|bin|cue|mdf|nrg|cab|hdr|art|con|voc|kvx)$", re.I)
# Markers convert/convert.py leaves: a work directory (the game's files, its build, the site) and a
# translated program's crates under out/<id>/. Every file below either is the game's or made from it.
MARKERS = (".utsushi-work", ".utsushi-convert")
GAME_EXT_OK = re.compile(r"^(web/public/icons/|out/[^/]+/(data|[^/]+/data)/)")
# The upstream project's translated test programs keep their images here.
EXE_OK = re.compile(r"^(out/([^/]+/)+data/[0-9a-f]{8}\.raw|win32/tests/[^/]+/[^/]+\.exe)$")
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


def recipe_hashes(root):
    """Every sha256 a recipe lists (the game's own files)."""
    out = {}
    rdir = os.path.join(root, "recipes")
    if not os.path.isdir(rdir):
        return out
    for d, _, names in os.walk(rdir):
        for n in names:
            if n == "recipe.toml":
                for m in re.finditer(r'^\s*"?([^"=\n]+?)"?\s*=\s*"([0-9a-f]{64})"', open(os.path.join(d, n)).read(), re.M):
                    out[m.group(2)] = f"{os.path.relpath(d, root)}: {m.group(1)}"
    return out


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


def check(root, files, prefixes, deny, report=False, private=PRIVATE_SHA256):
    findings, baseline = [], {}
    games = recipe_hashes(root)
    marks = {}
    for rel in files:
        path = os.path.join(root, rel)
        if not os.path.isfile(path) or os.path.islink(path):
            continue
        name = os.path.basename(rel)
        body = open(path, "rb").read()
        is_strict = strict(rel, prefixes)
        if any(fnmatch.fnmatch(name, p) for p in SECRET_NAMES):
            findings.append((rel, "secret", f"a credentials file name ({name})"))
        h = hashlib.sha256(body).hexdigest()
        if h in games:
            findings.append((rel, "game", f"it is a game's file ({games[h]})"))
        if GAME_EXT.search(rel) and not GAME_EXT_OK.search(rel):
            findings.append((rel, "game", "a game data file extension"))
        if body[:2] == b"MZ" and not EXE_OK.search(rel):
            findings.append((rel, "game", "an executable image (MZ header)"))
        # A translated program, wherever it is: every wasm module here is a build of one.
        if body[:4] == b"\0asm":
            findings.append((rel, "game", "a WebAssembly module (a translated program)"))
        if name in MARKERS:
            findings.append((rel, "game", "a convert.py work or translation marker"))
        m = marked_dir(root, rel, marks)
        if m:
            findings.append((rel, "game", f"inside a convert.py work or translation directory ({m})"))
        binary = b"\0" in body[:8192]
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
