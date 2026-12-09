#!/bin/bash
# host/test-wasm.sh: host's tests on the web's path (host/tests/*.rs with wasm-bindgen-test; the lib's
# own unit tests are native-only),
# run under node by wasm-bindgen-test-runner, twice: as a plain wasm32 build, and as the web's
# configuration (+atomics, shared memory; nightly build-std, as build-wasm.sh).
#   NODE_BIN=<dir with node >= 20> (default: the emsdk's under ../../emsdk/node, else PATH's;
#   node 18 aborts in wasm-bindgen-test's exception handling). Own target dirs (target-wasmtest*).
# Run by deusex-web tools/merge-fixes.sh when host/ changes. Exit 0 only if both runs passed tests.
set -uo pipefail
T=$(cd "$(dirname "$0")/.." && pwd)
cd "$T" || exit 2
NODE_BIN=${NODE_BIN:-$(ls -d "$T"/../emsdk/node/*/bin 2>/dev/null | sort -V | tail -1)}
[ -n "$NODE_BIN" ] && export PATH=$NODE_BIN:$PATH
command -v wasm-bindgen-test-runner > /dev/null || { echo "test-wasm: no wasm-bindgen-test-runner"; exit 2; }
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner
rc=0
check() {  # check <name> <log>: the run passed and ran tests
    if grep -qE '^test result: ok\. [1-9]' "$2"; then echo "test-wasm $1: $(grep -E '^test result' "$2" | tail -1)"
    else echo "test-wasm $1: FAILED"; tail -30 "$2"; rc=1; fi
}
log=$(mktemp); trap 'rm -f "$log"' EXIT
CARGO_TARGET_DIR=$T/target-wasmtest timeout 2400 cargo test -p host --target wasm32-unknown-unknown --test '*' > "$log" 2>&1
check plain "$log"
RUSTFLAGS="-Ctarget-feature=+atomics,+bulk-memory,+simd128 -Clink-args=--shared-memory \
-Clink-args=--max-memory=1073741824 -Clink-args=--import-memory -Clink-args=--export=__wasm_init_tls \
-Clink-args=--export=__tls_size -Clink-args=--export=__tls_align -Clink-args=--export=__tls_base" \
CARGO_TARGET_DIR=$T/target-wasmtest-atomics timeout 3600 cargo +nightly test -Z build-std=std,panic_abort \
    -p host --target wasm32-unknown-unknown --test '*' > "$log" 2>&1
check atomics "$log"
exit $rc
