<!-- SPDX-License-Identifier: Apache-2.0 -->
# Converting a game you own into a browser build

Transludic translates a game's original x86 program into Rust, builds that into WebAssembly, and runs
it in a web page with the game's own data files. This page shows how to do that on your own machine,
for a game you own, from a clone of this repository. The result is a folder of static files that you
serve on your own computer and play in your browser.

**For personal use only.**
- Convert only copies you own. They must be DRM-free: an installer or archive with no copy
  protection, such as GOG's offline installers, or freeware and shareware releases.
- Transludic does not remove or work around copy protection, and recipes for protected releases are
  not accepted.
- The output folder holds the game's own files, and they stay under the game's licence. Keep the
  folder for yourself. Do not host commercial game data publicly.
- Only a game whose licence explicitly allows redistribution may be shared, and then only on its
  terms.

## What you need

Tested on Linux x86-64. macOS, and Windows through WSL2, should work with the same tools but are untested.

| tool | version | how to get it |
|---|---|---|
| git, Python | Python 3.11 or newer | your system's packages |
| Rust | stable and nightly | <https://rustup.rs>, then `rustup toolchain install nightly` |
| the nightly's standard library source, LLVM tools and wasm target | | `rustup component add rust-src llvm-tools --toolchain nightly` and `rustup target add wasm32-unknown-unknown --toolchain nightly` |
| wasm-bindgen-cli | **exactly** the `wasm-bindgen` version in `Cargo.lock` (0.2.130 at the time of writing) | `cargo install wasm-bindgen-cli --version 0.2.130 --locked` |
| Node.js and npm | 22.12 or newer | <https://nodejs.org>; `npm ci` fetches the page's build tool (vite) |
| Binaryen's `wasm-opt` | any recent; optional | your packages (`binaryen`); without it the wasm is larger and a little slower |
| innoextract | optional, for Inno Setup installers (GOG); this path is not yet tested with a real installer | your packages (`innoextract`) |

You also need the game's installer or archive: the exact file its recipe names, checked by sha256.

Expect to need about 3 GB of free disk space, most of it Rust build output. A first conversion of
the Duke Nukem 3D example took about 10 minutes on a 2023 laptop: 6 minutes to build the translator,
2 minutes for the game's wasm, and a minute for the page. Larger Windows games take longer, and later
conversions reuse the translator build.

## Convert

Each game has a recipe in [recipes/](../recipes/README.md): the game's files by hash, where they go,
and how to translate the program. A recipe is either **tested**, meaning it was converted from a
fresh clone and played into the first level, or **untested**.

```sh
git clone https://github.com/transludic/transludic
cd transludic
python3 convert/convert.py duke3d-shareware ~/Downloads/3dduke13.zip
```

The example is Duke Nukem 3D's shareware episode, whose licence lets it be passed on. Its archive,
`3dduke13.zip`, is mirrored at
<https://www.gamers.org/pub/mirrors/ftp.3drealms.com/share/3dduke13.zip> and
<https://archive.org/details/3dduke13>.

`convert.py` runs these stages in order and stops at the first one that fails:

| stage | what it does |
|---|---|
| `check` | the tools above are installed (with the exact wasm-bindgen version) |
| `extract` | checks the installer's sha256 against the recipe, then unpacks it. Nothing in it is run |
| `stage` | lays out the game's `C:\` tree. Every file the recipe lists is found by its hash, so a renamed or missing file is reported by name |
| `tc` | builds the translator (`cargo build --release -p tc`) |
| `gate` | for a Windows program, the import gate: Windows functions the program can reach that aren't implemented fail here, before anything is built. A DOS program skips it, saying why |
| `translate` | translates the program into Rust crates under `out/<recipe id>/`, a workspace of its own. Those crates are the game's code and are never committed (the directory ignores itself) |
| `wasm` | builds the program for the browser (`build-wasm.sh --release`) |
| `page` | builds the web page for this game (`web/`, vite) |
| `package` | puts the page, the program and the game's files into one folder |

To run only some stages, use `--from` and `--to`, e.g. `--from page` after changing the page. Each
stage's output stays in the work directory: `./utsushi-work/<recipe id>/` by default, or `--work DIR`,
or `UTSUSHI_WORK=DIR`. That directory holds the game's files and everything made from them, so
convert.py writes a `.gitignore` into it, so git ignores it wherever it is, and the translated
crates under `out/<recipe id>/` get one too. That only keeps them out of `git add`: a forced add, a
copy, or an archive of the folder still carries the game. `convert/leak_check.py` refuses what it
can recognise:
- anything in a directory named `utsushi-work`, and anything under an `out/` directory that isn't
  one of the project's own programs (`convert/leak_allow.sha256` lists them);
- files a recipe in this repository lists by hash, also inside zip, tar, gzip, bzip2 and xz
  files nested up to 4 deep, and when embedded in source files as byte arrays, `\x` escapes,
  base64 (also wrapped over lines) or hex (also `0x`-prefixed);
- WebAssembly modules and executables (but the project's own, pinned by path and hash), files with
  common game-data extensions, and symbolic links.

### Limits of the leak check

It is a safety net, not a guarantee. It does not catch:
- a work directory given another name with `--work` and placed inside the repository;
- a game's file that no recipe in this repository lists by hash, unless its form gives it away
  (an executable, a wasm module, a game-data extension);
- a file changed in any way, or cut into pieces, since it matches whole files by hash;
- 7z, zstd, lzma-alone and RAR archives, encrypted zip members, and nesting deeper than 4;
- data embedded in forms other than those above (e.g. base64 split across string fragments of
  different lengths, or other encodings);
- Git LFS pointers, whose content is stored outside the repository.

Give a work directory of another name a place outside the repository, and keep every work
directory out of anything you publish.

The end of a successful run looks like this:

```
== package
site: ./utsushi-work/duke3d-shareware/site (22 MB)
serve it on this machine with:
  python3 convert/serve.py utsushi-work/duke3d-shareware/site --port 8080
then open http://localhost:8080/play.html?exe=duk_prog
```

## Play

```sh
python3 convert/serve.py utsushi-work/duke3d-shareware/site --port 8080
```

Then open <http://localhost:8080/> in a current Chrome, Edge, Firefox or Safari, and pick the game.

The page needs a server that sends two headers, `Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: require-corp`, because the game's threads share memory. It also
needs byte ranges answered. `convert/serve.py` does both, using only Python's standard library, and
listens on 127.0.0.1 only. If you use another server, give it those headers.

The page keeps your saves and its downloaded files in the browser, per site address. Serving the
same folder at the same address keeps them, and after the first visit the game also starts offline.

The site folder is self-contained, with relative URLs, so it works under any path. Remember the
licence note above before putting it anywhere other people can reach.

## The pieces

| path | what it is |
|---|---|
| `convert/convert.py` | the driver: every stage above |
| `convert/serve.py` | the local server |
| `convert/import_gate.sh`, `convert/import_gate.py`, `convert/winapi_have.py` | the import gate (Windows programs) |
| `convert/translate_program.sh` | translates a Windows program's exe and DLLs (a tc layout) into crates |
| `convert/web_index.py` | the page's index of the game's files |
| `convert/leak_check.py`, `convert/leak_allow.sha256`, `convert/check.sh` | the repository's leak check, the project's own executables it allows (by hash), and the tooling's tests |
| `convert/ci/` | a GitHub Actions workflow for `convert/check.sh`, not enabled (`convert/ci/NOTE.md`) |
| `recipes/<id>/` | one game's recipe: data only |

Settings are read as `UTSUSHI_<NAME>`, with `THESEUS_<NAME>` as a fallback (both are earlier names
of the project; the settings keep them for now). The driver's own settings are `UTSUSHI_WORK`, the
work directory, and `UTSUSHI_FONTS`, a folder of `.ttf` fonts a Windows program sees in
`C:\windows\Fonts`. Wine's fonts (LGPL) and Liberation (OFL) are the usual choice. `CARGO_TARGET_DIR` works as it does for cargo.

A container image, `ghcr.io/transludic/transludic-convert`, is planned. It will wrap `convert.py` with
the tools above preinstalled, so the commands stay the same.

### Per-game code

Some games need code that knows their addresses: an entry hook at a guest address, a faster
replacement for a hot library routine, or a scrolling hook. That code is not data, so it isn't in a
recipe, and it does not belong in the shared engine crates. A recipe names a hook by address
(`translate.env`, e.g. `TC_HOOK`). Where the hook code itself should live is still open; one
proposal is a crate per game under `games/<id>/`, linked by the program crate when the recipe asks
for it. Every game must still run without its hooks, perhaps slower or rougher.

## Recipes you run are trusted

A recipe is data, but it decides which files are copied where, which addresses tc hooks, and
which settings the game gets. convert.py checks what it can: recipe paths must be plain relative
paths inside the recipe and the work directory, recipes may not contain symbolic links, and tc's
settings and flags come from a short allow-list. It still runs the translator and the compiler on
what the recipe describes, so only run recipes from this repository or from people you trust,
and read a recipe before running it.

## When it fails

- **`check` lists something missing:** install it. wasm-bindgen must be exactly the version in
  `Cargo.lock`.
- **`extract`: the sha256 doesn't match.** This is a different release or language of the game, and
  it needs its own recipe. Copying hashes from your file into the recipe is how a new recipe starts
  (recipes/README.md), but then it is untested.
- **`gate` fails:** the program can reach Windows functions that aren't implemented yet. The message
  lists them with the call chain that reaches each. Either implement them (in `win32/winapi`, checked
  against Wine's behaviour), or, after reading the call path, accept each in the recipe's
  `imports.accepted` with a `# why`.
- **`package` refuses: import-gate keys are still pending.** A Windows program's first conversion
  may let through functions that are reached only in theory (through a function pointer) as
  *pending*. They must be resolved like any other key before the result counts. To try the game on
  your own machine anyway, add `--allow-pending`: the site is built with a warning, and the game
  may stop when it reaches one of them.
- **The game stops in the browser:** the page's console shows `THESEUS_FAIL` lines with the reason.

To check the tooling itself, run `convert/check.sh`. It needs no game files.
