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
# web/host.ts PROGRAMS creates each program's memory at least as large as the module says.
# The largest guest on the web is 1 GB (guest-1g or none; guest-768m below it): guest-2g and
# guest-3g are native-only.
guest_feature() {
    case $1 in
        # Red Alert: its guest top is 61 MB at the menu and 73 MB in a mission (NOTES.md, lane gofs).
        rap_prog) echo "-F runtime/guest-128m" ;;
        utp_prog) echo "-F runtime/guest-256m" ;;
        dxp_prog) echo "-F runtime/guest-256m" ;;
        # Duke Nukem 3D: its heap ends near 14 MB (duke3d/NOTES.md).
        duk_prog) echo "-F runtime/guest-64m" ;;
        # Hitman: Blood Money: its guest top reaches 643 MB (deusex-web hitmanbm/NOTES.md).
        hbm_prog) echo "-F runtime/guest-768m" ;;
        # The StarCraft demo: its guest top is 82 MB in the first mission (deusex-web starcraft/NOTES.md).
        sc_prog) echo "-F runtime/guest-128m" ;;
    esac
}

desired="$1"
# CARGO_TARGET_DIR=<dir>: build elsewhere than target/, e.g. so a long wasm build doesn't hold
# the lock native builds in target/ wait for.
target_dir=${CARGO_TARGET_DIR:-target}
# WASM_OUT=<dir>: where the page's modules go (default web/exe, which the dev server serves), e.g.
# to stage a build while pages still run the one there.
out_dir=${WASM_OUT:-${WASM_OUT_DIR:-web/exe}}  # WASM_OUT_DIR: the pgo lane's name for it
packages="winapi-exe mine basicdd bench benchfn benchfnt pathsf threadsf dxp_prog rap_prog utp_prog oa_prog gl4_prog duk_prog"
# A package named that isn't in the list (a local program crate, e.g. win32/tests/exthello's, which
# needs an extern builtin module configured) is built alone.
if [[ "$desired" != "" && " $(sed -e 's/-exe//g' -e 's/-/_/g' <<< "$packages sbaitso-sbtalker") " != *" $desired "* ]]; then
    packages=$desired
fi
for package in $packages; do
    file=$(sed -e 's/-exe//' -e 's/-/_/' <<< "$package")
    if [[ "$desired" != "" && "$desired" != "$file" ]]; then
        continue
    fi
    cargo +nightly build -F wasm_worker $(guest_feature $package) --lib $build_mode -Z build-std=std,panic_abort --target wasm32-unknown-unknown -p $package
    wasm-bindgen --out-dir $out_dir/${file} --typescript --target web --reference-types \
        $target_dir/wasm32-unknown-unknown/$build_path/${file}.wasm

    if [[ $build_mode == "--release" ]]; then
        path=$out_dir/${file}/${file}_bg.wasm
        if command -v "$wasm_opt" >/dev/null; then "$wasm_opt" -Oz -g -o "$path" "$path"; fi
    fi
    # No zero-fill of .bss (the guest memory) at startup: the page's memory is always new, so
    # already zero, and the fill made every guest page resident (web/wasm_bss.py).
    python3 -I web/wasm_bss.py $out_dir/${file}/${file}_bg.wasm
    echo "$file: wasm memory minimum and maximum (MB): $(python3 -I web/wasm_memory.py $out_dir/$file/${file}_bg.wasm)"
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
