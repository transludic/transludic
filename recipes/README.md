<!-- SPDX-License-Identifier: Apache-2.0 -->
# Recipes

A recipe describes one release of one game as **data**: which files the game is (by sha256), where
they go under `C:\`, and how to translate and run it. `convert/convert.py` reads it
([docs/CONVERTING.md](../docs/CONVERTING.md)). A recipe holds no game files and no engine code.

| recipe | platform | status |
|---|---|---|
| [duke3d-shareware](duke3d-shareware/recipe.toml) | DOS (DOS/4GW) | **tested**: fresh clone to E1L1 in headless Chrome |

`status = "tested"` means the recipe was converted from a fresh clone by following
docs/CONVERTING.md and played into the first level. Anything else is `untested`, and the recipe says
what is known to be missing.

## Fields

```toml
id = "duke3d-shareware"        # the directory's name; also names out/<id>/ and the work directory
title = "..."
status = "tested"              # or "untested"
tested = "..."                 # when and how far it was tested
platform = "dos"               # "dos" (an LE/MZ image under the dos crate) or "win32"

[source]                       # the file the user supplies
file = "3dduke13.zip"          # its usual name (for messages only)
size = 5924374                 # its size in bytes
sha256 = "..."                 # checked before anything is unpacked
format = "zip"                 # "zip" (nested and self-extracting zips are opened too) or
                               # "innoextract" (Inno Setup installers, e.g. GOG's; not yet tested
                               # with a real installer, and a multi-part installer, setup plus .bin
                               # files, can't be named yet)

[[source.urls]]                # where to download it, one table per source
url = "https://..."
kind = "mirror"                # "official" (the publisher's own site), "mirror" (a copy of the
                               # publisher's own site) or "archive" (an archive of a published
                               # copy); convert.py --fetch uses only official and mirror sources

[tree]
root = "DUKE3D"                # the game's directory under C:\ ("" for C:\ itself)
[tree.files]                   # every file the game needs, by its path under root, with its sha256;
"DUKE3D.EXE" = "..."           # found anywhere in the unpacked installer by that hash
[tree.add]                     # files of the recipe copied into root (settings an installer or
"DUKE3D.CFG" = "DUKE3D.CFG"    # setup program would write), as <path under root> = <recipe file>

[translate]
exe = "DUKE3D.EXE"             # dos: the program, under root
layout = "game.layout"         # win32: a tc --layout file whose module lines are C:\ paths
flags = ["--functions", ...]   # tc flags
entries = "duke3d.entries"     # dos: code addresses tc's discovery misses (win32: <module>.entries
                               # files beside the layout, one per module)
accepted = "imports.accepted"  # win32: the import gate's reviewed keys, one per line with a "# why"
env = { TC_HOOK = "0x..." }    # tc settings for this game, if any: TC_HOOK, TC_FOLD_LOW, and TC_IR = "all"
                               # (its code goes through LLVM IR; a function that can't fails the build)
prog = "duk_prog"              # the program crate's name, <name>_prog
window_title = "..."           # dos: the window's title

[run]                          # not read yet: the page's built-in entry for the program sets
cwd = "DUKE3D"                 # these (the program's working directory under C:\)

[page]
tree = "duke"                  # the page's name for the file tree (data/<tree>-index.json, <tree>/)
ship = "DUKE"                  # the page's build flag for this program (VITE_THESEUS_SHIP_<ship>)

[smoke]                        # not read yet: for a future headless check
input = "..."                  # scripted keys into the first level
```

## Per-game code

Some games need code that knows their addresses: an entry hook at a guest address (`TC_HOOK`), a
replacement for a hot library routine, a view setter for scrolling. Such code is not a recipe and
does not belong in the shared engine crates. A recipe names it by address in `translate.env`.
Where the code itself should live is an open proposal (docs/CONVERTING.md, "Per-game code"). Every game
must still run, perhaps slower or rougher, without its hooks.

## Which games get a recipe

A recipe is added only for a release that is DRM-free, that can be downloaded from its publisher
or a mirror of the publisher's own site (or that the user bought DRM-free, e.g. from GOG), and
whose licence doesn't forbid converting your own copy for personal use. A title whose terms are
unclear waits until they are checked. Recipes never point at abandonware sites.

## Trust

A recipe is code-adjacent: it chooses what is copied into the game's tree, where translated code
hooks in, and what the translator is told. convert.py refuses paths that leave the recipe or the
work directory, symbolic links inside a recipe, and tc settings or flags outside its allow-list.
It can't judge a recipe's intent, so run only recipes you trust, and review a recipe change like
a code change.

## Adding a recipe

1. Unpack the installer and note the files the game reads (its install script lists them).
2. Write `recipe.toml` with their hashes (`sha256sum`), the tree root, the exe and the flags.
3. Run `python3 convert/convert.py <dir> <installer> --to gate` and fix what it reports.
4. Run the rest, play into the first level, and only then set `status = "tested"`.
5. Run `convert/check.sh` before committing: it refuses game files in the repository.
