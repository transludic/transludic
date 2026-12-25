#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Convert a game you own into a browser build: a static folder you serve on your own machine.

    python3 convert/convert.py <recipe> <installer or archive> [--work DIR] [--from STAGE] [--to STAGE]

<recipe> is a directory under recipes/ (or its name, e.g. duke3d-shareware). The installer is the
file the recipe names, checked against its sha256. Nothing in the installer is run.

Stages, in order (--from/--to pick a range; each one's output stays in the work directory):
  check      the tools docs/CONVERTING.md lists are installed
  extract    verify the installer's sha256 and unpack it into <work>/extract
  stage      the game's C:\\ tree: every file the recipe lists, found by sha256, into <work>/c
  tc         build the translator (cargo build --release -p tc)
  gate       the import gate, for a Windows program: Windows functions the program can reach that
             winapi doesn't implement fail the conversion here, before anything is built. A DOS
             program has no Windows imports: the stage says so and passes
  translate  translate the game's code into Rust crates under out/<recipe id>/ (a workspace of
             its own; nothing in the repository's own manifests changes)
  wasm       build the translated program for the browser (build-wasm.sh --release)
  page       build the web page (web/, vite) for this game
  package    the static site: <work>/site
At the end it prints the command that serves the site locally.

Settings (each read as UTSUSHI_<NAME> first, then THESEUS_<NAME>):
  UTSUSHI_WORK  where work directories go (default ./utsushi-work); <work> is <that>/<recipe id>
  UTSUSHI_FONTS a directory of fonts (*.ttf) a Windows program sees in C:\\windows\\Fonts
  CARGO_TARGET_DIR is honoured as cargo honours it.

The repository's root Cargo.toml may list generated crates that aren't in git (a developer's
translations): cargo refuses a workspace whose members are missing, so for the duration of the
cargo steps those members are left out of the manifest, and Cargo.toml and Cargo.lock are put
back afterwards, byte for byte.
"""
import argparse
import hashlib
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tomllib
import zipfile

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CONVERT = os.path.join(REPO, "convert")
# The file that marks out/<id>/ as this script's (generated, safe to replace).
MARKER = ".utsushi-convert"
# out/<id>/<GATE_STAMP>: the gate inputs the translation was made under.
GATE_STAMP = ".gate-inputs"
STAGES = ["check", "extract", "stage", "tc", "gate", "translate", "wasm", "page", "package"]
# The page's build needs Node 20.19+ or 22.12+ (vite 8).
NODE_MIN = (22, 12)


def setting(name, default=None):
    """UTSUSHI_<name>, else THESEUS_<name>, else the default."""
    for prefix in ("UTSUSHI_", "THESEUS_"):
        v = os.environ.get(prefix + name)
        if v is not None:
            return v
    return default


def die(msg):
    sys.exit(f"convert: {msg}")


def say(msg):
    print(f"== {msg}", flush=True)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run(cmd, cwd=REPO, env=None, check=True):
    print("$ " + " ".join(cmd), flush=True)
    r = subprocess.run(cmd, cwd=cwd, env=env)
    if check and r.returncode != 0:
        die(f"failed (exit {r.returncode}): {' '.join(cmd)}")
    return r.returncode


def no_symlinks(path, top, what):
    """Refuse a path with a symbolic link among its components below top (the recipe's directory:
    a link there could point anywhere on the machine). Links above top are the machine's own
    layout (FreeBSD's /home, macOS's /tmp and /var) and are fine."""
    p, top = os.path.abspath(path), os.path.abspath(top)
    while p != top:
        if os.path.islink(p):
            die(f"{what}: {p} is a symbolic link: recipes may not contain links")
        parent = os.path.dirname(p)
        if parent == p:
            die(f"{what}: {path} isn't inside the recipe's directory {top}")
        p = parent


def recipe_file(r, rel, what):
    """A file of the recipe, by its plain relative path: inside the recipe's directory, with no
    symbolic link on the way. None if it doesn't exist."""
    p = os.path.join(r["_dir"], *rel_parts(rel, what))
    if not os.path.lexists(p):
        return None
    no_symlinks(p, r["_dir"], what)
    if os.path.commonpath([os.path.realpath(p), os.path.realpath(r["_dir"])]) != os.path.realpath(r["_dir"]):
        die(f"{what}: {rel!r} is outside the recipe's directory")
    return p if os.path.isfile(p) else None


def load_recipe(arg):
    d = arg if os.path.isdir(arg) else os.path.join(REPO, "recipes", arg)
    path = os.path.join(d, "recipe.toml")
    if not os.path.isfile(path):
        die(f"no recipe at {path}")
    # The recipe's own directory, and everything in it, must be real files: no links (below, the
    # repository's own path may contain links; the recipe directory itself may not be one).
    for dp, dns, fns in os.walk(d):
        for n in dns + fns:
            if os.path.islink(os.path.join(dp, n)):
                die(f"recipe: {os.path.join(dp, n)} is a symbolic link: recipes may not contain links")
    if os.path.islink(d.rstrip("/")):
        die(f"recipe: {d} is a symbolic link")
    with open(path, "rb") as f:
        r = tomllib.load(f)
    r["_dir"] = os.path.abspath(d)
    for key in ("id", "platform", "source", "tree", "translate", "page"):
        if key not in r:
            die(f"{path}: no {key}")
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]*", r["id"]):
        die(f"{path}: id must be lowercase letters, digits and dashes")
    if r["platform"] not in ("dos", "win32"):
        die(f"{path}: platform is dos or win32")
    validate(r, path)
    return r


# tc settings and flags a recipe may give (anything else is refused: a recipe is data, and must not
# reach the environment of the tools it runs, e.g. LD_PRELOAD or BASH_ENV, or tc's output paths).
# TC_IR=all: every function through LLVM IR; the stage translate fails if tc left one as Rust text.
TC_ENV = {"TC_HOOK": r"0x[0-9a-fA-F]+(,0x[0-9a-fA-F]+)*", "TC_FOLD_LOW": r"[01]", "TC_IR": r"all"}
TC_FLAGS = {"--functions", "--scan-memory", "--scan-immediates", "--force-entries", "--sse", "--no-rustfmt"}


def rel_parts(value, what, allow_empty=False):
    """A recipe's relative path (C:\\ tree root, a file name) as its parts: no absolute path, drive,
    "..", "." or empty part, and nothing but letters, digits and . _ - in each part."""
    v = str(value).replace("\\", "/")
    if v == "" and allow_empty:
        return []
    parts = v.split("/")
    if (v.startswith("/") or re.match(r"^[A-Za-z]:", v)
            or any(p in ("", ".", "..") or not re.fullmatch(r"[A-Za-z0-9._-]+", p) for p in parts)):
        die(f"recipe: {what} {value!r} isn't a safe relative path (letters, digits, . _ - and /)")
    return parts


def validate(r, path):
    """Everything a recipe says that becomes a path, a name, a tool flag or an environment variable."""
    rel_parts(r["tree"].get("root", ""), "tree.root", allow_empty=True)
    for name in list(r["tree"].get("files", {})) + list(r["tree"].get("add", {})):
        rel_parts(name, "tree file")
    for rel in r["tree"].get("add", {}).values():
        rel_parts(rel, "tree.add source")
    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", str(r["page"].get("tree", ""))):
        die(f"{path}: page.tree must be a plain name (lowercase letters, digits, _ and -)")
    if r["page"].get("ship") and not re.fullmatch(r"[A-Z0-9_]+", r["page"]["ship"]):
        die(f"{path}: page.ship must be uppercase letters, digits and _")
    t = r["translate"]
    for k, v in t.get("env", {}).items():
        if k not in TC_ENV or not re.fullmatch(TC_ENV[k], str(v)):
            die(f"{path}: translate.env {k} isn't allowed (allowed: {', '.join(sorted(TC_ENV))}, in their formats)")
    for f in t.get("flags", []):
        if f not in TC_FLAGS:
            die(f"{path}: translate.flags {f!r} isn't allowed (allowed: {' '.join(sorted(TC_FLAGS))})")
    for key in ("exe", "entries", "layout", "accepted"):
        if t.get(key):
            rel_parts(t[key], f"translate.{key}")


def tree_root(r, work):
    """<work>/c/<tree.root>, validated."""
    return os.path.join(work, "c", *rel_parts(r["tree"].get("root", ""), "tree.root", allow_empty=True))


def page_tree(r):
    return r["page"]["tree"]


# ---------------------------------------------------------------------------------------------
# check

def tool_version(cmd):
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=60).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return None


def lock_version(name):
    """A crate's version in Cargo.lock."""
    with open(os.path.join(REPO, "Cargo.lock"), "rb") as f:
        lock = tomllib.load(f)
    for p in lock.get("package", []):
        if p["name"] == name:
            return p["version"]
    return None


# <work>/<WORK_MARKER>: marks a work directory (the game's files, its translation's output, the
# site), wherever it is; convert/leak_check.py refuses any file under a directory holding it.
WORK_MARKER = ".utsushi-work"


def mark_work(work):
    """Create the work directory, marked, and ignored by git wherever it sits (its own .gitignore).
    An existing directory that isn't one (no marker) and holds anything is refused: its own files
    would end up ignored by git, and the stages replace what they write there."""
    if os.path.isdir(work) and os.listdir(work) and not os.path.isfile(os.path.join(work, WORK_MARKER)):
        die(f"{work} isn't empty and isn't a convert.py work directory: give --work a new or empty directory")
    os.makedirs(work, exist_ok=True)
    for name, text in ((WORK_MARKER, "a convert/convert.py work directory: a game's files; never commit it\n"), (".gitignore", "*\n")):
        p = os.path.join(work, name)
        if not os.path.isfile(p):
            write(p, text)


def stage_check(r, work):
    problems = []
    if sys.version_info < (3, 11):
        problems.append("Python 3.11 or newer")
    if not tool_version(["cargo", "--version"]):
        problems.append("cargo (https://rustup.rs)")
    if not tool_version(["cargo", "+nightly", "--version"]):
        problems.append("the nightly toolchain: rustup toolchain install nightly")
    else:
        comps = tool_version(["rustup", "+nightly", "component", "list", "--installed"]) or ""
        if "rust-src" not in comps:
            problems.append("rust-src for nightly: rustup component add rust-src --toolchain nightly")
        targets = tool_version(["rustup", "+nightly", "target", "list", "--installed"]) or ""
        if "wasm32-unknown-unknown" not in targets:
            problems.append("the wasm target: rustup target add wasm32-unknown-unknown --toolchain nightly")
        if r["translate"].get("env", {}).get("TC_IR") and not os.environ.get("TCIR_LLVM_BIN") and "llvm-tools" not in comps:
            problems.append("LLVM's tools, for translate.env TC_IR: rustup component add llvm-tools --toolchain nightly")
    want = lock_version("wasm-bindgen")
    have = tool_version(["wasm-bindgen", "--version"])
    if not have or (want and have.split()[-1] != want):
        problems.append(f"wasm-bindgen-cli {want} exactly (it must match Cargo.lock): "
                        f"cargo install wasm-bindgen-cli --version {want} --locked" + (f" (found: {have})" if have else ""))
    node = tool_version(["node", "--version"])
    if not node:
        problems.append("Node.js 22.12 or newer")
    else:
        m = re.match(r"v(\d+)\.(\d+)", node)
        if not m or (int(m.group(1)), int(m.group(2))) < NODE_MIN:
            problems.append(f"Node.js 22.12 or newer (found {node})")
    if not tool_version(["npm", "--version"]):
        problems.append("npm (comes with Node.js)")
    if not shutil.which("wasm-opt"):
        print("note: no wasm-opt (Binaryen) on PATH: the wasm is left unoptimised (larger, a little slower)")
    if problems:
        die("missing:\n  " + "\n  ".join(problems))
    print("all present")


# ---------------------------------------------------------------------------------------------
# extract

def safe_join(root, name):
    """root/name, refusing absolute names and .. (an archive must not write outside root)."""
    name = name.replace("\\", "/")
    parts = [p for p in name.split("/") if p not in ("", ".")]
    if not parts or any(p == ".." for p in parts) or name.startswith("/"):
        return None
    return os.path.join(root, *parts)


def unzip(data, dst, depth=0):
    """Extract a zip (bytes) into dst; zips inside it (by content, whatever their name, including
    self-extracting ones) are opened too, into <name>.d/ beside them."""
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        for info in z.infolist():
            if info.is_dir():
                continue
            out = safe_join(dst, info.filename)
            if out is None:
                die(f"archive member with an unsafe name: {info.filename!r}")
            os.makedirs(os.path.dirname(out), exist_ok=True)
            body = z.read(info)
            with open(out, "wb") as f:
                f.write(body)
            # (A self-extracting zip starts with an exe stub: found by its central directory.)
            if depth < 3 and zipfile.is_zipfile(io.BytesIO(body)):
                unzip(body, out + ".d", depth + 1)


def where_to_get(r):
    """The recipe's download sources, for messages."""
    urls = r["source"].get("urls", [])
    if not urls:
        return ""
    return "\nGet it from:\n" + "\n".join(f"  {u['url']} ({u.get('kind', 'unknown')})" for u in urls)


def fetch(r, work):
    """--fetch: download the recipe's installer from its first publisher or mirror source into the work
    directory (only when the user asks: nothing is downloaded otherwise), checked by sha256."""
    import urllib.request
    src = r["source"]
    official = [u["url"] for u in src.get("urls", []) if u.get("kind") in ("official", "mirror") and u["url"].startswith("https://")]
    if not official:
        die("this recipe names no publisher or mirror https download to fetch from: download it yourself" + where_to_get(r))
    dst = os.path.join(work, "download", os.path.basename(src["file"]))
    if os.path.isfile(dst) and sha256(dst) == src["sha256"]:
        return dst
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    print(f"downloading {official[0]}", flush=True)
    req = urllib.request.Request(official[0], headers={"User-Agent": "utsushi-convert"})
    with urllib.request.urlopen(req, timeout=60) as resp, open(dst + ".part", "wb") as f:
        shutil.copyfileobj(resp, f, 1 << 20)
    if sha256(dst + ".part") != src["sha256"]:
        die(f"the download from {official[0]} doesn't match the recipe's sha256 (left in {dst}.part)")
    os.replace(dst + ".part", dst)
    return dst


def stage_extract(r, work, installer):
    src = r["source"]
    if not installer:
        die(f"extract needs the installer: convert.py <recipe> <path to {src['file']}> (or --fetch)" + where_to_get(r))
    if os.path.isdir(installer):
        die(f"{installer} is a directory: give the file the recipe names ({src['file']})")
    got = sha256(installer)
    if got != src["sha256"]:
        die(f"{installer}: sha256 {got}, but the recipe expects {src['sha256']} ({src['file']}"
            + (f", {src['size']} bytes" if src.get("size") else "") + "). "
            "Another version or release of the game needs its own recipe." + where_to_get(r))
    print(f"{os.path.basename(installer)}: sha256 matches")
    out = os.path.join(work, "extract")
    if os.path.exists(out):
        shutil.rmtree(out)
    os.makedirs(out)
    fmt = src.get("format", "zip")
    if fmt == "zip":
        with open(installer, "rb") as f:
            unzip(f.read(), out)
    elif fmt == "innoextract":
        # GOG's Windows installers are Inno Setup: innoextract (https://constexpr.org/innoextract/)
        # unpacks them without running them.
        if not shutil.which("innoextract"):
            die("this recipe's installer needs innoextract (https://constexpr.org/innoextract/)")
        run(["innoextract", "--silent", "--output-dir", out, os.path.abspath(installer)], cwd=work)
    else:
        die(f"unknown source format {fmt!r}")
    n = sum(len(fs) for _, _, fs in os.walk(out))
    print(f"{n} files in {out}")


# ---------------------------------------------------------------------------------------------
# stage

def stage_tree(r, work):
    """<work>/c/<root>/<name> for every file of the recipe's tree, found anywhere in the extracted
    installer by its sha256, plus the recipe's own added files."""
    ext = os.path.join(work, "extract")
    if not os.path.isdir(ext):
        die("nothing extracted yet: run the extract stage")
    tree = r["tree"]
    # (Two files may have the same contents: a hash names a list of files.)
    want = {}
    for name, h in tree["files"].items():
        want.setdefault(h.lower(), []).append(name)
    found = {}
    sizes = {}
    for d, _, names in os.walk(ext):
        for n in names:
            p = os.path.join(d, n)
            sizes.setdefault(os.path.getsize(p), []).append(p)
    for paths in sizes.values():
        for p in paths:
            h = sha256(p)
            if h in want and h not in found:
                found[h] = p
    missing = [name for h, names in want.items() if h not in found for name in names]
    if missing:
        die(f"the installer has no file matching the recipe's hash for: {', '.join(sorted(missing))}")
    c = os.path.join(work, "c")
    if os.path.exists(c):
        shutil.rmtree(c)
    root = tree_root(r, work)
    for h, names in want.items():
        for name in names:
            dst = safe_join(root, name)
            if not dst:
                die(f"recipe file name {name!r} isn't a safe relative path")
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            shutil.copyfile(found[h], dst)
    for name, rel in tree.get("add", {}).items():
        src = recipe_file(r, rel, "tree.add")
        dst = safe_join(root, name)
        if not src or not dst:
            die(f"recipe file {rel!r} for {name!r} is missing")
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst)
    print(f"C:\\{tree['root']}: {len(tree['files'])} game files (all hashes match) + {len(tree.get('add', {}))} from the recipe")


# ---------------------------------------------------------------------------------------------
# cargo, with members the checkout lacks left out for the run

class Members:
    """Leaves out of the root Cargo.toml's members those whose directory has no Cargo.toml, and
    restores Cargo.toml and Cargo.lock afterwards: on success, on an error, on Ctrl-C, and on
    SIGTERM (what timeout(1) and docker stop send), which is turned into a clean exit here."""

    def __init__(self, root=None):
        self.root = root or REPO

    def __enter__(self):
        self.saved = {}
        self.old_term = None
        path = os.path.join(self.root, "Cargo.toml")
        s = open(path).read()
        a = s.find("members = [")
        if a < 0:
            return self
        b = s.index("]", a)
        ms = re.findall(r'"([^"]+)"', s[a:b])
        keep = [m for m in ms if os.path.isfile(os.path.join(self.root, m, "Cargo.toml"))]
        if keep == ms:
            return self
        for name in ("Cargo.toml", "Cargo.lock"):
            p = os.path.join(self.root, name)
            if os.path.exists(p):
                with open(p, "rb") as f:
                    self.saved[p] = f.read()
        self.old_term = signal.signal(signal.SIGTERM, lambda *_: sys.exit("convert: stopped (SIGTERM)"))
        print(f"note: {len(ms) - len(keep)} workspace members of Cargo.toml aren't in this checkout "
              "(generated, not in git): left out for this run, Cargo.toml restored afterwards")
        with open(path, "w") as f:
            f.write(s[:a] + "members = [\n" + "".join(f'  "{m}",\n' for m in keep) + s[b:])
        return self

    def __exit__(self, *exc):
        for p, body in self.saved.items():
            with open(p, "wb") as f:
                f.write(body)
        if self.old_term is not None:
            signal.signal(signal.SIGTERM, self.old_term)
        return False


def stage_tc(r, work):
    with Members():
        run(["cargo", "build", "--release", "-p", "tc"])


def tc_binary():
    target = os.environ.get("CARGO_TARGET_DIR", os.path.join(REPO, "target"))
    tc = os.path.join(os.path.abspath(target), "release", "tc")
    if not os.path.isfile(tc):
        die(f"no {tc}: run the tc stage")
    return tc


# ---------------------------------------------------------------------------------------------
# translate

def workspace_manifest(out_rel, members, packages):
    """A workspace of the program's own at out/<id>/Cargo.toml: the root manifest's
    [workspace.dependencies] with paths made relative to it, and its profiles."""
    root = open(os.path.join(REPO, "Cargo.toml")).read()
    up = os.path.relpath(REPO, os.path.join(REPO, out_rel))
    deps = re.search(r"^\[workspace\.dependencies\]\n(.*?)(?=^\[)", root, re.S | re.M).group(1)
    deps = re.sub(r'path = "([^"]+)"', lambda m: f'path = "{up}/{m.group(1)}"', deps)
    profiles = "".join(m.group(0) for m in re.finditer(r"^\[profile\.(?!release\.package\.)[^\]]+\]\n(?:[^\[\n].*\n|\n)*", root, re.M))
    per_package = "".join(f'\n[profile.release.package.{p}]\ndebug = "line-tables-only"\n' for p in packages)
    return ("# Written by convert/convert.py: this program's own workspace (generated; not in git).\n"
            "[workspace]\nresolver = \"2\"\nmembers = [\n" + "".join(f'  "{m}",\n' for m in members) + "]\n\n"
            "[workspace.dependencies]\n" + deps.rstrip() + "\n\n" + profiles.rstrip() + "\n" + per_package)


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def prog_name(r):
    p = r["translate"]["prog"]
    if not re.fullmatch(r"[a-z][a-z0-9]*_prog", p):
        die("translate.prog must look like <name>_prog")
    return p


def fresh_out(repo, rid):
    """An empty out/<rid>/ for the translation. out/ also holds the upstream project's own
    programs: only a directory this script made (its marker file) is ever replaced."""
    out = os.path.join(repo, "out", rid)
    if os.path.exists(out):
        if not os.path.isfile(os.path.join(out, MARKER)):
            die(f"out/{rid} exists and wasn't made by convert.py (no {MARKER}): choose another recipe id")
        shutil.rmtree(out)
    os.makedirs(out)
    write(os.path.join(out, MARKER), "made by convert/convert.py; replaced by its next translate stage\n")
    # Translated game code is the game's: never committed.
    write(os.path.join(out, ".gitignore"), "*\n")
    return out


def recipe_tc_env(r):
    """The environment tc runs in: ours, but tc's own settings (TC_*) are the recipe's and no others.
    One left over in a shell would change the translation, and gate_inputs wouldn't know."""
    left = sorted(k for k in os.environ if k.startswith("TC_"))
    if left:
        print(f"not used, tc's settings come from the recipe (translate.env): {' '.join(left)}")
    env = {k: v for k, v in os.environ.items() if k not in left}
    return env | {k: str(v) for k, v in r["translate"].get("env", {}).items() if k in TC_ENV}


def ask_tc_for_ir(r, work, tc):
    """A recipe that asks for IR code (translate.env TC_IR): tc says now, before the gate and the
    translation, if it can't make any of a module with the recipe's settings (tc --can-ir)."""
    env = recipe_tc_env(r)
    if "TC_IR" not in env:
        return
    flags = r["translate"].get("flags", [])
    if r["platform"] == "dos":
        modules = [safe_join(tree_root(r, work), r["translate"]["exe"])]
    else:  # (translate_program.sh always translates whole functions)
        flags = flags + ["--functions"] * ("--functions" not in flags)
        with open(layout_for(r, work)) as f:
            lines = [line.split("#")[0].split() for line in f]
        modules = [os.path.join(work, w[0]) for w in lines if w and w[0] not in LAYOUT_WORDS]
    for m in modules:
        p = subprocess.run([tc, "--exe", str(m), "--out", os.devnull, "--can-ir", *flags],
                           cwd=REPO, env=env, capture_output=True, text=True, errors="replace")
        if p.returncode:
            # (tc's log lines come first; its error is the line with "error: ")
            lines = (p.stderr.strip() or p.stdout.strip() or "no message").splitlines()
            why = next((x.split("error: ", 1)[1] for x in lines if "error: " in x), lines[-1])
            die(f"translate.env TC_IR: tc can't make IR code of {os.path.basename(str(m))} with this recipe's settings: {why}")


def stage_translate(r, work):
    tc = tc_binary()
    ask_tc_for_ir(r, work, tc)
    # Never translate without a passing gate for these inputs (running it here if needed).
    if not gate_passed(r, work):
        stage_gate(r, work)
    out_rel = os.path.join("out", r["id"])
    out = fresh_out(REPO, r["id"])
    prog = prog_name(r)
    prefix = prog[: -len("_prog")]
    t = r["translate"]
    # translate.env: tc's settings for this game (e.g. TC_HOOK, an entry hook at a guest address).
    tc_env = recipe_tc_env(r)
    root = tree_root(r, work)
    if r["platform"] == "dos":
        exe = safe_join(root, t["exe"])
        if not exe or not os.path.isfile(exe):
            die(f"no {t['exe']} in the staged tree: run the stage stage")
        entries = []
        if t.get("entries"):
            ef = recipe_file(r, t["entries"], "translate.entries")
            if not ef:
                die(f"recipe: translate.entries {t['entries']!r} is missing")
            entries = ["--entry-points-file", ef]
        crate = f"{prefix}_exe"
        log = os.path.join(work, "tc.log")
        print(f"$ tc --exe {t['exe']} --out {out_rel}/exe {' '.join(t.get('flags', []))} (log: {log})", flush=True)
        with open(log, "w") as f:
            rc = subprocess.run([tc, "--exe", exe, "--out", os.path.join(out_rel, "exe"), "--no-rustfmt"]
                                + t.get("flags", []) + entries, cwd=REPO, env=tc_env, stdout=f, stderr=subprocess.STDOUT).returncode
        if rc != 0:
            die(f"tc failed (exit {rc}): see {log}")
        for line in open(log):
            if re.search(r"LE:|functions:|coverage:", line):
                print("  " + re.sub(r"^INFO\s+\S+\s+", "", line.rstrip()))
        if tc_env.get("TC_IR") == "all":  # (translate_program.sh does this for a Windows program)
            run([sys.executable, "-I", os.path.join(CONVERT, "verify_ir.py"), os.path.join(out, "exe")])
        write(os.path.join(out, "exe", "Cargo.toml"),
              f'[package]\nname = "{crate}"\nversion = "0.1.0"\nedition = "2024"\n\n[lib]\ncrate-type = ["rlib"]\n\n'
              "[dependencies]\nruntime = { workspace = true }\n")
        write(os.path.join(out, "exe", "src", "lib.rs"), "mod generated;\npub use generated::EXEDATA;\n")
        cpath = "C:\\\\" + "\\\\".join(rel_parts(r["tree"].get("root", ""), "tree.root", allow_empty=True) + rel_parts(t["exe"], "translate.exe"))
        title = json.dumps(t.get("window_title", r.get("title", prefix)))
        write(os.path.join(out, "prog", "Cargo.toml"),
              f'[package]\nname = "{prog}"\nversion = "0.1.0"\nedition = "2024"\n\n'
              '[lib]\ncrate-type = ["cdylib", "rlib"]\n\n'
              f'[[bin]]\nname = "{prog}"\npath = "src/main.rs"\n\n'
              "[dependencies]\ndos = { workspace = true }\nhost = { workspace = true }\nruntime = { workspace = true }\n"
              f'{crate} = {{ path = "../exe" }}\n\n'
              "[target.'cfg(target_family = \"wasm\")'.dependencies]\nwasm-bindgen = { workspace = true }\n\n"
              "[features]\nwasm_worker = ['host/wasm_worker']\n")
        write(os.path.join(out, "prog", "src", "lib.rs"),
              '#[cfg(target_family = "wasm")]\nuse wasm_bindgen::prelude::*;\n\n'
              '#[cfg_attr(target_family = "wasm", wasm_bindgen)]\npub fn main() {\n'
              f'    dos::flat::run_titled(&{crate}::EXEDATA, "{cpath}", {title});\n}}\n')
        write(os.path.join(out, "prog", "src", "main.rs"), f"fn main() {{\n    {prog}::main();\n}}\n")
        write(os.path.join(out, "Cargo.toml"), workspace_manifest(out_rel, ["exe", "prog"], [crate]))
        shutil.copyfile(os.path.join(REPO, "Cargo.lock"), os.path.join(out, "Cargo.lock"))
    else:
        layout = layout_for(r, work)
        env = dict(tc_env, OWN_WORKSPACE="1", TC=tc, TC_LOGS=work, HAVE=os.path.join(work, "winapi_have.txt"))
        run(["bash", os.path.join(CONVERT, "translate_program.sh"), layout, r["id"], prefix] + t.get("flags", []), env=env)
    # The gate verdict this translation was made under (wasm checks it).
    write(os.path.join(out, GATE_STAMP), gate_inputs(r, work) + "\n")
    print(f"program crate: {out_rel}/prog ({prog})")


# The layout's keyword lines a recipe may use, with their argument's form.
LAYOUT_WORDS = {"dynamic": r"[A-Za-z0-9_]+(\.dll)?", "crt": r"[A-Za-z0-9_]+(\.dll)?", "exe_base": r"0x[0-9a-fA-F]{1,8}",
                "layer": r"[A-Za-z0-9_-]+\.layer"}
LAYOUT_HELP = {"dynamic": "a DLL name", "crt": "a DLL name", "exe_base": "a hex address", "layer": "a .layer file of the recipe, by name"}


def layout_for(r, work):
    """A Windows program's layout (tc --layout): the recipe's, with its paths (relative to C:\\)
    resolved into the staged tree, written to <work>/<id>.layout."""
    t = r["translate"]
    if not t.get("layout"):
        die("a win32 recipe needs translate.layout")
    src = recipe_file(r, t["layout"], "translate.layout")
    if not src:
        die(f"recipe: translate.layout {t['layout']!r} is missing")
    c = os.path.join(work, "c")
    lines = []
    for line in open(src):
        body, _, comment = line.partition("#")
        f = body.split()
        if f and f[0] in LAYOUT_WORDS:
            # A keyword line: its argument is checked (tc reads "layer <file>" from the layout's
            # directory, and an absolute path from anywhere; the others are names or numbers).
            if len(f) != 2 or not re.fullmatch(LAYOUT_WORDS[f[0]], f[1]):
                die(f"recipe layout: {f[0]} line not allowed: {line.strip()} ({f[0]} takes {LAYOUT_HELP[f[0]]})")
            if f[0] == "layer" and not recipe_file(r, f[1], "layout layer"):
                die(f"recipe layout: layer file {f[1]!r} isn't in the recipe")
        elif f:
            # "C:\\dir\\name.dll" (or "<anything> C:\\dir\\name.dll"): the module at that path.
            if len(f) > 3 or (len(f) == 3 and f[2] != "smc"):
                die(f"recipe layout: module line not allowed: {line.strip()}")
            win = f[0] if len(f) == 1 else f[1]
            if not win.upper().startswith("C:\\"):
                die(f"layout line without a C:\\ path: {line.strip()}")
            # The module's file, relative to the layout's directory (the work directory), as tc and
            # translate_program.sh read it there. The layout is space-separated: rel_parts allows no spaces.
            host = "/".join(["c"] + rel_parts(win[3:], "layout module path"))
            body = f"{host} {win} " + " ".join(f[2:])
        lines.append(body + ("#" + comment if comment else "\n"))
    path = os.path.join(work, f"{r['id']}.layout")
    # Rewritten only when it changes: the import gate refuses a layout newer than the translation.
    text = "".join(lines)
    if not os.path.isfile(path) or open(path).read() != text:
        write(path, text)
    # The recipe's <stem>.entries and .layer files go beside the layout, where tc and
    # translate_program.sh look for them.
    for n in sorted(os.listdir(r["_dir"])):
        if n.endswith((".entries", ".layer")):
            shutil.copyfile(recipe_file(r, n, "recipe file"), os.path.join(work, n))
    return path


# ---------------------------------------------------------------------------------------------
# gate

def winapi_functions():
    """winapi's function list (what the gate and the builtins table are made against), from every
    winapi crate's sources (winapi_have.py expands the core's src: convert/winapi_roots.py)."""
    r = subprocess.run([sys.executable, "-I", os.path.join(CONVERT, "winapi_have.py"), os.path.join(REPO, "win32", "winapi", "src")],
                       capture_output=True, text=True, check=True)
    return r.stdout


def gate_inputs(r, work):
    """A hash of everything the gate's verdict depends on, read from the sources (never from the
    copies stage_gate makes): the recipe's layout, its .layer and .entries files, its accepted,
    pending and observed keys, translate.flags and translate.env; the staged module files the
    layout names; the first build's own imports.pending (the gate's record, when the recipe has
    none); the tc binary; and winapi's function list. A DOS program has no gate: "dos"."""
    if r["platform"] == "dos":
        return "dos"
    h = hashlib.sha256()

    def add(label, data):
        h.update(label.encode() + b"\0" + (data if data is not None else b"<none>") + b"\0")

    def read(path):
        if path is None or not os.path.isfile(path):
            return None
        with open(path, "rb") as f:
            return f.read()

    t = r["translate"]
    layout = layout_for(r, work)
    add("layout", read(layout))
    for n in sorted(os.listdir(r["_dir"])):
        if n.endswith((".layer", ".entries")):
            add("recipe:" + n, read(recipe_file(r, n, "recipe file")))
    # The keys, by their recipe-relative paths (translate.accepted may name a subdirectory).
    for rel in (t.get("accepted", "imports.accepted"), "imports.pending", "imports.observed"):
        add("keys:" + rel, read(recipe_file(r, rel, "gate keys")))
    if not recipe_file(r, "imports.pending", "gate keys"):
        add("work:imports.pending", read(os.path.join(work, "gate", "imports.pending")))
    for line in open(layout):
        f = line.partition("#")[0].split()
        if f and f[0] not in LAYOUT_WORDS:
            add("module:" + f[1], read(os.path.join(work, f[0])))
    add("flags", " ".join(t.get("flags", [])).encode())
    add("env", json.dumps(sorted(t.get("env", {}).items())).encode())
    add("tc", read(tc_binary()))
    add("winapi", winapi_functions().encode())
    return h.hexdigest()


def gate_passed(r, work):
    """Whether the gate passed for these exact inputs (its stamp, written only when it passes)."""
    stamp = os.path.join(work, "gate", "passed")
    return os.path.isfile(stamp) and open(stamp).read().strip() == gate_inputs(r, work)


def stage_gate(r, work):
    """The import gate. It writes <work>/gate/passed (a hash of its inputs) only when it passes;
    translate runs it again unless that stamp matches, and wasm refuses a translation made
    against other inputs. So no stage order skips it: there is no bypass, silent or otherwise."""
    if r["platform"] == "dos":
        print("import gate: not applicable: a DOS program calls no Windows functions (its DOS services are the dos crate's)")
        return
    layout = layout_for(r, work)
    # The recipe's accepted keys (and pending and observed ones), copied into the work directory:
    # a first build writes imports.pending beside the accepted list, and the recipe stays as it is.
    gate = os.path.join(work, "gate")
    os.makedirs(gate, exist_ok=True)
    stamp = os.path.join(gate, "passed")
    if os.path.exists(stamp):
        os.remove(stamp)
    accepted = os.path.join(gate, "imports.accepted")
    has_accepted = recipe_file(r, r["translate"].get("accepted", "imports.accepted"), "gate keys") is not None
    for name, dst in ((r["translate"].get("accepted", "imports.accepted"), accepted),
                      ("imports.pending", os.path.join(gate, "imports.pending")),
                      ("imports.observed", os.path.join(gate, "imports.observed"))):
        src = recipe_file(r, name, "gate keys")
        if src:
            shutil.copyfile(src, dst)
        elif os.path.exists(dst) and not (name == "imports.pending" and not has_accepted):
            # A work copy the recipe no longer has goes: stale keys must not keep passing. (A
            # first build's own imports.pending stays while there's no accepted list: the gate
            # wrote it, and only ever prunes it.)
            os.remove(dst)
    # GATE_FRESH=1: the translation is about to be made (again), so the gate doesn't judge the old
    # one's staleness; wasm checks the new one against the stamp. IMPORT_GATE=accept (rewriting the
    # accepted list) is never taken from the environment here: accepting keys is a reviewed edit
    # of the recipe's imports.accepted.
    env = {k: v for k, v in recipe_tc_env(r).items() if k != "IMPORT_GATE"}
    env.update(TC=tc_binary(), GATE_OUT=work, GATE_FRESH="1")
    run(["bash", os.path.join(CONVERT, "import_gate.sh"), REPO, layout, accepted] + r["translate"].get("flags", []), env=env)
    write(stamp, gate_inputs(r, work) + "\n")


# ---------------------------------------------------------------------------------------------
# wasm

def stage_wasm(r, work):
    prog = prog_name(r)
    # The translation must have been made under a passing gate for the current inputs: winapi, the
    # layout or the keys changing since then means translating again (which runs the gate).
    made = os.path.join(REPO, "out", r["id"], GATE_STAMP)
    now = gate_inputs(r, work)
    if not os.path.isfile(made) or open(made).read().strip() != now or (r["platform"] != "dos" and not gate_passed(r, work)):
        die("the translation wasn't made under a passing import gate for the current winapi, layout and keys: run from the translate stage (it runs the gate)")
    exe_dir = os.path.join(work, "exe")
    env = dict(os.environ, WASM_OUT=exe_dir, WASM_WORKSPACE=os.path.join("out", r["id"]))
    with Members():
        run(["bash", "build-wasm.sh", "--release", prog], env=env)
    wasm = os.path.join(exe_dir, prog, f"{prog}_bg.wasm")
    if not os.path.isfile(wasm):
        die(f"no {wasm} after the build")
    print(f"{wasm}: {os.path.getsize(wasm) / 2**20:.1f} MB")


# ---------------------------------------------------------------------------------------------
# page

def stage_page(r, work):
    web = os.path.join(REPO, "web")
    if not os.path.isdir(os.path.join(web, "node_modules", "vite")):
        run(["npm", "ci", "--no-audit", "--no-fund"], cwd=web)
    prog = prog_name(r)
    page = os.path.join(work, "page")
    env = dict(os.environ,
               THESEUS_SITE_OUT=page, THESEUS_SITE_BASE="./",
               VITE_THESEUS_HOSTED="1", VITE_THESEUS_RELATIVE="1",
               VITE_THESEUS_DATA="./", VITE_THESEUS_INDEX="data/", VITE_THESEUS_EXE="exe/", VITE_THESEUS_WASM="wasm/",
               VITE_THESEUS_GAMES=prog, VITE_THESEUS_DIAG="0", VITE_THESEUS_BUILD="local")
    ship = r["page"].get("ship")
    if ship:
        env[f"VITE_THESEUS_SHIP_{ship}"] = "1"
    run(["node", "node_modules/vite/bin/vite.js", "build", "-c", "vite.host.config.js"], cwd=web, env=env)


# ---------------------------------------------------------------------------------------------
# package

def credits(r, site):
    """credits.html (the landing page links it): what made the build, under which licences, and
    the game's own licence files in its tree."""
    import html
    tree = page_tree(r)
    docs = sorted(os.path.relpath(os.path.join(d, n), site).replace(os.sep, "/")
                  for d, _, ns in os.walk(os.path.join(site, tree)) for n in ns
                  if re.match(r"(licen[cs]e|eula|readme|copying)", n, re.I))
    items = "".join(f'<li><a href="{html.escape(p)}">{html.escape(p)}</a></li>' for p in docs) or "<li>none in the game's files</li>"
    title = html.escape(r.get("title", r["id"]))
    page = f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Credits</title>
<style>body{{font:16px/1.5 system-ui,sans-serif;max-width:46rem;margin:2rem auto;padding:0 1rem;background:#f7f5f0;color:#1d1d1b}}a{{color:#1f6b47}}</style>
</head><body>
<h1>Credits</h1>
<p>This build of {title} was made on this computer with
<a href="https://github.com/transludic/transludic">Transludic</a> (Apache-2.0), which began as a fork of Evan Martin's
<a href="https://github.com/evmar/theseus">Theseus</a>. Transludic translated the game's own program into WebAssembly;
its runtime and web page are Apache-2.0 too, with the third-party notices kept in its source.</p>
<p>The game and its files belong to their publisher and are under the game's own licence. This build is for the
personal use of the person who owns the game.</p>
<h2>The game's licence and documentation files</h2>
<ul>{items}</ul>
<p><a href="./">Back</a></p>
</body></html>
"""
    with open(os.path.join(site, "credits.html"), "w") as f:
        f.write(page)


def stage_package(r, work, allow_pending=False):
    prog = prog_name(r)
    page, site = os.path.join(work, "page"), os.path.join(work, "site")
    if not os.path.isfile(os.path.join(page, "index.html")):
        die("no page built yet: run the page stage")
    wasm_src = os.path.join(work, "exe", prog)
    if not os.path.isfile(os.path.join(wasm_src, f"{prog}_bg.wasm")):
        die("no wasm built yet: run the wasm stage")
    if os.path.exists(site):
        shutil.rmtree(site)
    shutil.copytree(page, site)
    pending = os.path.join(work, "gate", "imports.pending")
    if os.path.isfile(pending):
        keys = [l.split("#")[0].strip() for l in open(pending) if l.split("#")[0].strip()]
        if keys and not allow_pending:
            die(f"{len(keys)} import-gate keys are still pending ({pending}): resolve each (implement it, or accept it in "
                "the recipe's imports.accepted with a why), or package anyway for a try on this machine with --allow-pending")
        if keys:
            print(f"WARNING: --allow-pending: {len(keys)} import-gate keys are still pending ({pending}); the game may stop "
                  "at a function that isn't implemented. Don't call the recipe tested until none are left.")
    # The landing page: only this game's card.
    index = open(os.path.join(site, "index.html")).read()
    index = re.sub(r'\s*<section class="game" data-prog="(?!%s")[^"]+">.*?</section>' % prog, "", index, flags=re.S)
    if f'data-prog="{prog}"' not in index:
        print(f"note: the landing page has no card for {prog}: open play.html?exe={prog}")
    open(os.path.join(site, "index.html"), "w").write(index)
    # The program: its glue under exe/<prog>/, its module under wasm/ (config.ts EXE_BASE, WASM_BASE).
    os.makedirs(os.path.join(site, "exe", prog))
    shutil.copyfile(os.path.join(wasm_src, f"{prog}.js"), os.path.join(site, "exe", prog, f"{prog}.js"))
    os.makedirs(os.path.join(site, "wasm"))
    shutil.copyfile(os.path.join(wasm_src, f"{prog}_bg.wasm"), os.path.join(site, "wasm", f"{prog}_bg.wasm"))
    credits(r, site)
    # The offline service worker, at the site's root (the scope a worker needs).
    sw = os.path.join(REPO, "web", "public", "sw.js")
    if os.path.isfile(sw):
        shutil.copyfile(sw, os.path.join(site, "sw.js"))
    # The game's files, and the page's index of them.
    tree = page_tree(r)
    shutil.copytree(os.path.join(work, "c"), os.path.join(site, tree))
    data = os.path.join(site, "data")
    os.makedirs(data, exist_ok=True)
    cmd = [sys.executable, "-I", os.path.join(CONVERT, "web_index.py"), os.path.join(site, tree), os.path.join(data, f"{tree}-index.json")]
    fonts = setting("FONTS")
    if r["platform"] == "win32" and fonts:
        dst = os.path.join(site, "shared", "fonts")
        shutil.copytree(fonts, dst)
        cmd += ["--shared", "windows/Fonts", "../shared/fonts", dst]
    elif r["platform"] == "win32":
        print("note: no UTSUSHI_FONTS: the program gets no C:\\windows\\Fonts (docs/CONVERTING.md, Fonts)")
    run(cmd)
    with open(os.path.join(data, f"{tree}-first.json"), "w") as f:
        json.dump({"wasm": os.path.getsize(os.path.join(site, "wasm", f"{prog}_bg.wasm")), "files": 0}, f)
    total = sum(os.path.getsize(os.path.join(d, n)) for d, _, ns in os.walk(site) for n in ns)
    print(f"site: {site} ({total / 2**20:.0f} MB)")
    print("serve it on this machine with:")
    print(f"  python3 {os.path.relpath(os.path.join(CONVERT, 'serve.py'))} {os.path.relpath(site)} --port 8080")
    print(f"then open http://localhost:8080/play.html?exe={prog}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("recipe")
    ap.add_argument("installer", nargs="?")
    ap.add_argument("--work", help="the work directory (default: $UTSUSHI_WORK/<recipe id>, UTSUSHI_WORK default ./utsushi-work)")
    ap.add_argument("--from", dest="start", choices=STAGES, default=STAGES[0])
    ap.add_argument("--to", dest="end", choices=STAGES, default=STAGES[-1])
    ap.add_argument("--allow-pending", action="store_true",
                    help="package even with import-gate keys still pending (a warning, not an error; for a try on this machine)")
    ap.add_argument("--fetch", action="store_true",
                    help="download the installer from the recipe's official source (instead of giving its path)")
    a = ap.parse_args()
    r = load_recipe(a.recipe)
    work = os.path.abspath(a.work or os.path.join(setting("WORK", "utsushi-work"), r["id"]))
    mark_work(work)
    print(f"recipe {r['id']}: {r.get('title', '')} ({r.get('status', 'untested')}); work directory {work}")
    if r.get("status") != "tested":
        print("note: this recipe hasn't been tested end to end: expect to finish it by hand")
    if a.fetch and a.installer:
        die("give the installer's path or --fetch, not both")
    if a.fetch and STAGES.index(a.start) <= STAGES.index("extract") <= STAGES.index(a.end):
        a.installer = fetch(r, work)
    steps = {"check": lambda: stage_check(r, work), "extract": lambda: stage_extract(r, work, a.installer),
             "stage": lambda: stage_tree(r, work), "tc": lambda: stage_tc(r, work),
             "translate": lambda: stage_translate(r, work), "gate": lambda: stage_gate(r, work),
             "wasm": lambda: stage_wasm(r, work), "page": lambda: stage_page(r, work),
             "package": lambda: stage_package(r, work, a.allow_pending)}
    for s in STAGES[STAGES.index(a.start): STAGES.index(a.end) + 1]:
        say(s)
        steps[s]()


if __name__ == "__main__":
    main()
