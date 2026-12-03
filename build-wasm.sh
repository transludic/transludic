#!/bin/sh

set -e

# For worker wasm output we need to pass a bunch of flags to Rust.
# Linker flags end up looking like `-Clink-args=--XXX`, and these two loops accumulate the prefixes.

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

export RUSTFLAGS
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


desired="$1"
# CARGO_TARGET_DIR=<dir>: build elsewhere than target/, e.g. so a long wasm build doesn't hold
# the lock native builds in target/ wait for.
target_dir=${CARGO_TARGET_DIR:-target}
# WASM_OUT=<dir>: where the page's modules go (default web/exe, which the dev server serves), e.g.
# to stage a build while pages still run the one there.
out_dir=${WASM_OUT:-web/exe}
for package in winapi-exe mine basicdd bench benchfn benchfnt pathsf dxp_prog rap_prog utp_prog; do
    file=$(sed -e 's/-exe//' -e 's/-/_/' <<< "$package")
    if [[ "$desired" != "" && "$desired" != "$file" ]]; then
        continue
    fi
    cargo +nightly build -F wasm_worker --lib $build_mode -Z build-std=std,panic_abort --target wasm32-unknown-unknown -p $package
    wasm-bindgen --out-dir $out_dir/${file} --typescript --target web --reference-types \
        $target_dir/wasm32-unknown-unknown/$build_path/${file}.wasm

    if [[ $build_mode == "--release" ]]; then
        path=$out_dir/${file}/${file}_bg.wasm
        if command -v "$wasm_opt" >/dev/null; then "$wasm_opt" -Oz -g -o "$path" "$path"; fi
    fi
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
        target/wasm32-unknown-unknown/$build_path/${file}.wasm

    if [[ $build_mode == "--release" ]]; then
        path=web/exe/${file}/${file}_bg.wasm
        if command -v "$wasm_opt" >/dev/null; then "$wasm_opt" -Oz -g -o "$path" "$path"; fi
    fi
done
