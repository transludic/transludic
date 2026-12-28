#!/bin/sh

set -e

# For worker wasm output we need to pass a bunch of flags to Rust.
# Linker flags end up looking like `-Clink-args=--XXX`, and these two loops accumulate the prefixes.

# The module's memory maximum is all of wasm32; the page creates the memory with a smaller one per
# program (web/host.ts PROGRAMS), which an import allows.
link_flags="--shared-memory --max-memory=4294967296 --import-memory --export=__heap_base --export=__wasm_init_tls --export=__tls_size --export=__tls_align --export=__tls_base"
link_args=""
for arg in $link_flags; do
    link_args="$link_args link-args=$arg"
done

RUSTFLAGS=""
# RUSTFLAGS replaces .cargo/config.toml's rustflags, so simd128 (MMX ops) and DFA jump
# threading are repeated here.
for arg in target-feature=+atomics,+simd128 llvm-args=-enable-dfa-jump-thread $link_args; do
    RUSTFLAGS="$RUSTFLAGS -C$arg"
done
# WASM_RUSTFLAGS: more flags for the worker builds (e.g. -Cprofile-use=<profdata>).
RUSTFLAGS="$RUSTFLAGS ${WASM_RUSTFLAGS:-}"

export RUSTFLAGS

# Out-of-tree builtin modules (doc/extern-builtins.md): warn if any show up in tracked files.
bash extern-builtins-check.sh || true
# Binaryen's wasm-opt (WASM_OPT=<path> if it isn't on PATH): -Oz is as fast as -O3 on Deus Ex (3-4% fewer
# cycles per frame than none) and 13% smaller. -g keeps the function names, for profiles and stacks.
wasm_opt=${WASM_OPT:-wasm-opt}

build_mode=
build_path=debug
if [[ "$1" == "--release" ]]; then\
    shift
    build_mode="--release"
    build_path=release
fi


# The guest memory per program (runtime GUEST_SIZE, a static array in the module's memory): what
# the game needs with room to spare (NOTES.md "Memory footprint"); others keep the default 1 GB.
# web/host.ts PROGRAMS creates each program's memory at least as large as the module says. Checked by
# web/wasm_memory.py: here on the built module, and without a build by web/wasm_memory_test.mjs.
# The largest guest on the web is 1280 MB (guest-1280m, Halo's; guest-1g or none is the default):
# guest-2g and guest-3g are native-only.
guest_feature() {
    case $1 in
        # Red Alert: its guest top is 61 MB at the menu and 73 MB in a mission (NOTES.md, lane gofs).
        rap_prog) echo "-F runtime/guest-128m" ;;
        utp_prog) echo "-F runtime/guest-256m" ;;
        dxp_prog) echo "-F runtime/guest-256m" ;;
        # Duke Nukem 3D: its heap ends near 14 MB (duke3d/NOTES.md).
        duk_prog) echo "-F runtime/guest-64m" ;;
        # The DOS demos (deusex-web demosweb/demos.sh): dos::flat's heap ends at the VBE framebuffer
        # (LFB_BASE, 56 MB), which a 64 MB guest still holds; the real-mode ones (foa, gk1) use 1 MB.
        sam_prog|ihnm_prog|sw_prog|foa_prog|ewj_prog|xcm_prog|gk1_prog|ssk_prog) echo "-F runtime/guest-64m" ;;
        # Hitman: Blood Money: its guest top reaches 643 MB (deusex-web hitmanbm/NOTES.md).
        hbm_prog) echo "-F runtime/guest-768m" ;;
        # The Blood Money demo hybrid (deusex-web hbmdemo/NOTES.md): the same exe, M00 only.
        hbmd_prog) echo "-F runtime/guest-768m" ;;
        # The Prey demo: its guest top is 240 MB in game/roadhouse (natively), gamex86.dll at its
        # preferred 0x10000000 (deusex-web prey/NOTES.md); host.ts gives it 832 MB.
        prey_prog) echo "-F runtime/guest-512m" ;;
        # The StarCraft demo: its guest top is 82 MB in the first mission (deusex-web starcraft/NOTES.md).
        sc_prog) echo "-F runtime/guest-128m" ;;
        # The Curse of Monkey Island demo: its guest top is 65 MB through the intro and the hold scene
        # (deusex-web comidemo); the default 1 GB guest made a 1 GB wasm memory minimum.
        comi_prog) echo "-F runtime/guest-128m" ;;
        # The Oddworld: Abe's Oddysee demo: its guest top is 50 MB into the first level (deusex-web
        # abedemo, native run r1); the default 1 GB guest made a 1 GB wasm memory minimum.
        abe_prog) echo "-F runtime/guest-128m" ;;
        # The Oddworld: Abe's Exoddus demo, the same engine: its guest top is 48-64 MB through the
        # menus, the prophecy movie and the first level (deusex-web exoddusdemo, native runs a1..inp3).
        exo_prog) echo "-F runtime/guest-128m" ;;
        # The Thief Gold demo: its guest top is 133 MB in the first mission natively, 130 MB in the
        # browser (deusex-web thief/NOTES.md).
        thf_prog) echo "-F runtime/guest-256m" ;;
        # The Thief II demo: its guest top is 154 MB in the first mission (deusex-web thief2/NOTES.md).
        th2_prog) echo "-F runtime/guest-256m" ;;
        # The Deus Ex demo: the full game's guest (dxp_prog; deusex-web dxdemo/NOTES.md, which has no
        # guest top of its own for it).
        dxd_prog) echo "-F runtime/guest-256m" ;;
        # The Halo Trial: its game state is at a fixed 0x4BAD0000-0x4D610000, reached through a
        # 512 MB guest with the address fold (runtime guest-fold; deusex-web halo/translate.sh
        # translates with TC_FOLD_LOW=1, the stack unmasked): CPU within ~2.5% of a 1280 MB
        # guest, half the declared memory (deusex-web halo/NOTES.md). HALO_GUEST=1280m: that one.
        halo_prog) if [ "${HALO_GUEST:-}" = 1280m ]; then echo "-F runtime/guest-1280m"
            else echo "-F runtime/guest-512m -F runtime/guest-fold"; fi ;;
        # The Crysis SP demo: Crysis.exe is fixed at 0x39000000-0x392B0000 (915 MB) and its guest
        # top stays there (deusex-web traces/crystc-NOTES.md "Web build 1": every allocation went
        # below it), so it needs more than the default 1 GB; 1280 MB is the largest web guest
        # (guest-2g, the native build's, is a compile_error on wasm32).
        cry_prog) echo "-F runtime/guest-1280m" ;;
    esac
}

# DLLs whose translated code goes into wasm modules of their own, loaded when the program loads
# the DLL (web/wasm_split.py): a pattern on the names of the functions to move out, whose first
# group names the module. Hitman: Blood Money's mission scripts (14 DLLs, 48 MB of wasm, one
# loaded at a time). WASM_SPLIT=0 builds one module; WASM_SPLIT=<path> is Binaryen's wasm-split
# (default: beside wasm-opt).
split_pattern() {
    case $1 in
        # Only the translated functions (generated::part_N::f_<addr>): the crate's init, which
        # copies the DLL's image into the guest at startup, stays.
        hbm_prog) echo 'hbm_(m\d\d|hideout)\[[0-9a-f]+\]::generated::(?:part_\d+::)?f_' ;;
        # The Deus Ex demo's software renderer and network driver: never loaded with the page's
        # ini (OpenGlDrv, no network play), 2 MB of code (deusex-web plans/MODULE_USAGE.md).
        dxd_prog) echo 'dxd_(softdrv|ipdrv)\[[0-9a-f]+\]::generated::(?:part_\d+::)?f_' ;;
    esac
}

# The split DLLs whose image (the sections their crate's init copies into the guest) is left out
# of the program's binary too: their crates' feature `split_image` (tc gen_init), each image a file
# of its own (<prog>.<stem>.img, beside the split modules in <prog>.split.json), which winapi's
# loader places when the program loads the DLL (program.rs place_image). The module stems (the
# crates are <prefix>_<stem>).
split_images() {
    case $1 in
        hbm_prog) echo m00 m01 m02 m03 m04 m05 m06 m08 m09 m10 m11 m12 m13 hideout ;;
        dxd_prog) echo softdrv ipdrv ;;
    esac
}

# Whether a program is a tc IR-mode build (TC_IR): one of its crates has ir/lowered.txt, which tc
# writes in IR mode and removes in Rust mode (tc/src/codegen/tcir.rs). $1: the program's package,
# $2: its file name, then the crate directories to look in; its crates are the package itself and
# <prefix>_<stem> (as the cold lists' below). For a Rust-mode program this runs no command: only
# the file tests.
ir_build() {
    local package=$1 file=$2 d
    shift 2
    for d in "$@"; do
        if [[ -f $d/ir/lowered.txt ]] && grep -qsE "^name = \"($package|${file%_prog}_[^\"]*)\"" "$d/Cargo.toml"; then
            return 0
        fi
    done
    return 1
}

desired="$1"
# CARGO_TARGET_DIR=<dir>: build elsewhere than target/, e.g. so a long wasm build doesn't hold
# the lock native builds in target/ wait for.
target_dir=${CARGO_TARGET_DIR:-target}
# WASM_FEATURES="-F runtime/tso-atomic": more cargo features (threads/PARALLEL.md's measurement).
# WASM_OUT=<dir>: where the page's modules go (default web/exe, which the dev server serves), e.g.
# to stage a build while pages still run the one there.
out_dir=${WASM_OUT:-${WASM_OUT_DIR:-web/exe}}  # WASM_OUT_DIR: the pgo lane's name for it
packages="winapi-exe mine basicdd bench benchfn benchfnt pathsf threadsf dxp_prog rap_prog utp_prog oa_prog gl4_prog duk_prog"
# A package named that isn't in the list (a local program crate, e.g. win32/tests/exthello's, which
# needs an extern builtin module configured) is built alone.
if [[ "$desired" != "" && " $(sed -e 's/-exe//g' -e 's/-/_/g' <<< "$packages sbaitso-sbtalker") " != *" $desired "* ]]; then
    packages=$desired
fi
unread=()  # reports of loops nobody has read yet (WASM_CHECK below)
for package in $packages; do
    file=$(sed -e 's/-exe//' -e 's/-/_/' <<< "$package")
    if [[ "$desired" != "" && "$desired" != "$file" ]]; then
        continue
    fi
    # A program whose crates are a workspace of their own (out/<dir>/Cargo.toml beside its prog/,
    # deusex-web tools/translate_program.sh OWN_WORKSPACE=1; the StarCraft demo's): built through
    # that manifest, into the same target directory, so the root Cargo.toml needs no edits for it.
    # Theseus's crates are path dependencies outside that workspace, whose source paths rustc
    # would keep absolute in panic messages (this checkout's location): made relative to the
    # checkout, as a root workspace member's are.
    # Two workspaces with a prog of the same name (a game's build and its coverage build, both
    # translated with the same prefix) are ambiguous: the build stops and names them, and
    # WASM_WORKSPACE=out/<dir> picks one. (It used to take the last in glob order, silently: a
    # coverage build's wasm went out as the game's.)
    manifest=()
    remap=
    found=()
    for ws in out/*/Cargo.toml out/*/*/Cargo.toml; do
        if [[ -f "${ws%/Cargo.toml}/prog/Cargo.toml" ]] && grep -q '^\[workspace\]' "$ws" &&
            grep -q "^name = \"$package\"" "${ws%/Cargo.toml}/prog/Cargo.toml"; then
            if [[ -z "${WASM_WORKSPACE:-}" || "${ws%/Cargo.toml}" == "${WASM_WORKSPACE%/}" ]]; then
                found+=("$ws")
            fi
        fi
    done
    if (( ${#found[@]} > 1 )); then
        echo "build-wasm.sh: $package is in more than one workspace: ${found[*]%/Cargo.toml}; pick one with WASM_WORKSPACE=<dir>" >&2
        exit 1
    fi
    if (( ${#found[@]} == 1 )); then
        manifest=(--manifest-path "${found[0]}")
        remap="--remap-path-prefix=$PWD/="
    elif [[ -n "${WASM_WORKSPACE:-}" ]]; then
        echo "build-wasm.sh: no $package in WASM_WORKSPACE=$WASM_WORKSPACE" >&2
        exit 1
    fi
    # The DLLs whose image is split out (split_images): their crates' data/split.img (tc writes
    # it), beside the program's crate in its own workspace, else the root workspace's member of
    # that name; WASM_SPLIT=0 keeps them in.
    images=(); image_features=()
    if [[ "${WASM_SPLIT:-}" != 0 ]]; then
        for stem in $(split_images $file); do
            crate=${file%_prog}_$stem
            if (( ${#found[@]} == 1 )); then
                dir=${found[0]%/Cargo.toml}/$stem
            else
                dir=$(sed -n '/^members = \[/,/^\]/s/^ *"\([^"]*\)",*$/\1/p' Cargo.toml |
                      while read -r m; do grep -qs "^name = \"$crate\"" "$m/Cargo.toml" && echo "$m"; done | head -1)
            fi
            img=$dir/data/split.img
            # A translation from before split images (no data/split.img, or a crate without the
            # feature: deusex-web translate_program.sh declares it) keeps the image in the binary.
            if [[ ! -f $img ]] || ! grep -qs '^split_image = ' "$dir/Cargo.toml"; then
                echo "$file: $crate's image stays in the program (no data/split.img or no split_image feature: retranslate)"
                continue
            fi
            images+=("$stem=$img"); image_features+=(-F "$crate/split_image")
        done
    fi
    # Prune to profile (tc TC_KEEP_FUNCS): the program's crates' cold code (generated::cold_NN)
    # goes into a module of its own, "cold", fetched in the background (runtime cold.rs), with the
    # list of the cold functions (their crates' cold.funcs), which the runtime reads first.
    cold_list=
    # (Its workspace's members: a crate an earlier translation left beside them isn't in the program.)
    cold_dirs=$(python3 -I -c 'import os, sys, tomllib
for m in tomllib.load(open(sys.argv[1], "rb"))["workspace"].get("members", []):
    print(os.path.join(os.path.dirname(sys.argv[1]), m))' "${found[0]:-Cargo.toml}")
    if [[ -z $cold_dirs ]]; then
        echo "build-wasm.sh: $file: no members found in ${found[0]:-Cargo.toml}" >&2
        exit 1
    fi
    for d in $cold_dirs; do
        if [[ -f $d/cold.funcs ]] && grep -qs "^name = \"${file%_prog}_" "$d/Cargo.toml"; then
            cold_list=$(realpath -m "$target_dir")/$file.cold.funcs
            break
        fi
    done
    if [[ -n $cold_list && "${WASM_SPLIT:-}" != 0 ]]; then
        for d in $cold_dirs; do
            # (if, not &&: a crate of another program would end the loop, and set -e the script)
            if grep -qs "^name = \"${file%_prog}_" "$d/Cargo.toml"; then cat "$d/cold.funcs" 2>/dev/null || true; fi
        done > "$cold_list"
        images+=("cold=$cold_list")
        echo "$file: $(wc -l < "$cold_list") cold functions (prune to profile)"
    else
        cold_list=
    fi
    # A pruned build: no function merging either (rustc's MergeFunctions folds identical
    # functions of a crate, a hot one into a cold one: the same "null function" as wasm-opt's
    # duplicate-function-elimination; issue 0763). Only builds with a cold list change.
    RUSTFLAGS="$RUSTFLAGS $remap ${cold_list:+-Zmerge-functions=disabled}" CARGO_TARGET_DIR=$(realpath -m "$target_dir") \
    cargo +nightly build "${manifest[@]}" -F wasm_worker "${image_features[@]}" $(guest_feature $package) ${WASM_FEATURES:-} --lib $build_mode -Z build-std=std,panic_abort --target wasm32-unknown-unknown -p $package
    # A tc IR-mode build links llc's objects beside rustc's: a call whose signature differs from
    # the function's definition is only a warning to wasm-ld (the call then traps), and llc has
    # target features of its own. Both fail the build here, on the linked module
    # (web/wasm_check.py). A Rust-mode build has no such step.
    if ir_build "$package" "$file" $cold_dirs; then
        python3 -I web/wasm_check.py $target_dir/wasm32-unknown-unknown/$build_path/${file}.wasm
    fi
    wasm-bindgen --out-dir $out_dir/${file} --typescript --target web --reference-types \
        $target_dir/wasm32-unknown-unknown/$build_path/${file}.wasm

    pattern=$(split_pattern $file)
    if [[ -n $cold_list ]]; then
        cold="${file%_prog}_\w+\[[0-9a-f]+\]::generated::(cold)_\d+::"
        pattern="${pattern:+(?:$pattern)|}(?:$cold)"
    fi
    if [[ $build_mode == "--release" ]]; then
        path=$out_dir/${file}/${file}_bg.wasm
        # A build that is split below: no duplicate-function-elimination. It keeps one of several
        # identical functions, whichever module they are in, and if that one's module isn't loaded,
        # the others' callers and code-map entries lead to an empty table slot ("null function";
        # issues 0763, 3300). web/wasm_split.py runs it on each module after the split.
        skip=
        if [[ -n $pattern && "${WASM_SPLIT:-}" != 0 ]]; then skip=--skip-pass=duplicate-function-elimination; fi
        if command -v "$wasm_opt" >/dev/null; then "$wasm_opt" -Oz -g $skip -o "$path" "$path"; fi
        # tc's IR mode: the page bounds nested translated calls by the largest frame the
        # program's crates measured before the link. The module that will run must still fit
        # that (web/wasm_frames.py; issue 3001), or the build fails here.
        python3 -I web/wasm_frames.py $out_dir/${file}/${file}_bg.wasm
        # WASM_CHECK=<script>: `<script> --wasm <module>` before the module is split, and its status
        # is the build's (deusex-web tools/verify_ir.py: a loop that nothing can end and that isn't
        # in the program's list of accepted ones, issue 3037). For a program whose loops nobody has
        # read yet it leaves <module>.loops.txt; the first line of that ends the build's output.
        rm -f "${path%.wasm}.loops.txt"
        if [[ -n "${WASM_CHECK:-}" ]]; then
            python3 -I "$WASM_CHECK" --wasm "$path"
            if [[ -f "${path%.wasm}.loops.txt" ]]; then unread+=("${path%.wasm}.loops.txt"); fi
        else
            echo "$file: no WASM_CHECK: its loops were not checked"
        fi
    fi
    # A loop that polls for stop requests must go on polling in a browser, which may move a plain
    # load out of a loop that nothing can change memory in: such a loop in the module that will
    # run fails the build here (web/wasm_requests.py).
    python3 -I web/wasm_requests.py $out_dir/${file}/${file}_bg.wasm
    # No zero-fill of .bss (the guest memory) at startup: the page's memory is always new, so
    # already zero, and the fill made every guest page resident (web/wasm_bss.py).
    python3 -I web/wasm_bss.py $out_dir/${file}/${file}_bg.wasm
    rm -f $out_dir/${file}/${file}.*.wasm $out_dir/${file}/${file}.*.img $out_dir/${file}/${file}.split.json
    wasm_split=${WASM_SPLIT:-$(dirname "$(command -v "$wasm_opt" || echo .)")/wasm-split}
    if [[ -n "$pattern" && "$wasm_split" != 0 ]]; then
        if [[ -x "$wasm_split" ]]; then
            python3 -I web/wasm_split.py $out_dir/${file}/${file}_bg.wasm "$pattern" "$wasm_split" "${images[@]}"
        elif (( ${#images[@]} )); then
            echo "build-wasm.sh: $file: no wasm-split (WASM_SPLIT=<path>), and its DLLs' images are split out" >&2
            exit 1
        else
            echo "$file: no wasm-split (WASM_SPLIT=<path>): one module"
        fi
    fi
    # How its translated code was made, IR or Rust text, in $file.mode.json beside the finished module
    # (web/build_mode.py).
    mode_dirs=()
    for d in $cold_dirs; do
        if grep -qsE "^name = \"($package|${file%_prog}_[^\"]*)\"" "$d/Cargo.toml"; then mode_dirs+=("$d"); fi
    done
    python3 -I web/build_mode.py $file $out_dir/${file}/${file}_bg.wasm $out_dir/${file} "${mode_dirs[@]}"
    echo "$file: wasm memory minimum and maximum (MB): $(python3 -I web/wasm_memory.py $out_dir/$file/${file}_bg.wasm)"
    # It must start with the memory its page creates (a missing guest_feature case is a LinkError
    # there). WASM_PAGE=<host.ts>: another checkout's page, e.g. a hosted one's, which lists programs
    # this checkout's doesn't (those are reported as not checked).
    python3 -I web/wasm_memory.py --page "${WASM_PAGE:-web/host.ts}" --allow-unlisted --wasm $file=$out_dir/$file/${file}_bg.wasm
done

# build sbaitso in non-worker mode
export RUSTFLAGS=
for package in sbaitso-sbtalker; do
    file=$(sed -e 's/-exe//' -e 's/-/_/' <<< "$package")
    if [[ "$desired" != "" && "$desired" != "$file" ]]; then
        continue
    fi
    cargo build --lib $build_mode --target wasm32-unknown-unknown -p $package
    wasm-bindgen --out-dir web/exe/${file} --typescript --target web --reference-types \
        $target_dir/wasm32-unknown-unknown/$build_path/${file}.wasm

    if [[ $build_mode == "--release" ]]; then
        path=web/exe/${file}/${file}_bg.wasm
        if command -v "$wasm_opt" >/dev/null; then "$wasm_opt" -Oz -g -o "$path" "$path"; fi
    fi
done

for report in "${unread[@]}"; do
    echo "$(head -n 1 "$report") ($report)"
done
