#!/bin/bash
# tc IR mode's executed tests as wasm, under node (deusex-web issue 2957).
#
#   win32/pe-interp/jit/tcexec_wasm.sh [--driver-only | --keep-dump] [<cargo test filter>]
#
# 1. Builds the runner (tcexec-wasm: the runtime, its interpreter and the entries compiled code
#    calls) as build-wasm.sh builds a program: nightly, build-std, atomics and simd128, a shared
#    imported memory.
# 2. Runs theseus-jit's tests once with TCEXEC_DUMP (src/tests_tcwasm.rs): every `check_target`
#    load's generic LLVM modules, compiled for wasm32 by the same toolchain's llc with the
#    generated crate's flags, and every run's start and ends.
# 3. Repeats every recorded run as wasm (tcexec_wasm.mjs), in $TCEXEC_WASM_JOBS processes.
# Prints the totals and `tcexec_wasm: PASS` or `FAIL`; exit status 0 only for PASS: every run
# that was repeated ends as the interpreter's did, every load linked, and no test failed in 2.
#
# TCX_REGISTERS=1: the functions in the form a Windows program's have on wasm, which calls with
#   the registers in host registers (src/llvm_body.rs). Without it only the tests that ask for
#   that form have it.
# --driver-only: step 3 alone, over the dump and runner already there.
# --keep-dump: steps 1 and 3, over the dump already there (after a change to the runner alone).
# CARGO_TARGET_DIR: the checkout's target/ by default; everything is written under
#   $CARGO_TARGET_DIR/tcexec-wasm/ (runner/, dump/, logs/).
# TCEXEC_WASM_TOOLCHAIN (nightly): the rustup toolchain whose rustc builds the runner and whose
#   llc and rust-lld (rustup component llvm-tools) compile and link the tests' modules.
# NODE (node): node 22 or later.  TCEXEC_WASM_JOBS (8).
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
driver_only=
keep_dump=
case ${1:-} in
    --driver-only) driver_only=1; shift ;;
    --keep-dump) keep_dump=1; shift ;;
esac
filter=${1:-}
toolchain=${TCEXEC_WASM_TOOLCHAIN:-nightly}
node=${NODE:-node}
jobs=${TCEXEC_WASM_JOBS:-8}
target=$(realpath -m "${CARGO_TARGET_DIR:-$root/target}")
work=$target/tcexec-wasm
runner=$work/runner/wasm32-unknown-unknown/release/tcexec_wasm.wasm
dump=$work/dump
logs=$work/logs

sysroot=$(rustc "+$toolchain" --print sysroot) || { echo "tcexec_wasm: no toolchain $toolchain"; exit 2; }
bin=$sysroot/lib/rustlib/$(rustc "+$toolchain" -vV | sed -n 's/^host: //p')/bin
for t in llc opt rust-lld; do
    [[ -x $bin/$t ]] || { echo "tcexec_wasm: no $bin/$t (rustup component add llvm-tools --toolchain $toolchain)"; exit 2; }
done
"$node" -e 'process.exit(+process.versions.node.split(".")[0] >= 22 ? 0 : 1)' ||
    { echo "tcexec_wasm: $node isn't node 22 or later (NODE=<path>)"; exit 2; }
mkdir -p "$logs"

if [[ -z $driver_only ]]; then
    # The runner, with build-wasm.sh's flags for a program's worker.
    flags="-Ctarget-feature=+atomics,+simd128 -Cllvm-args=-enable-dfa-jump-thread"
    for a in --shared-memory --max-memory=4294967296 --import-memory; do flags="$flags -Clink-args=$a"; done
    crate=$here/tcexec-wasm
    # Its own workspace, with the checkout's versions (as win32/pe-interp's lock).
    [[ -f $crate/Cargo.lock ]] || cp "$root/Cargo.lock" "$crate/Cargo.lock"
    if ! RUSTFLAGS=$flags CARGO_TARGET_DIR=$work/runner cargo "+$toolchain" build --release \
        -Z build-std=std,panic_abort --target wasm32-unknown-unknown --manifest-path "$crate/Cargo.toml" > "$logs/runner.log" 2>&1; then
        echo "tcexec_wasm: FAIL, the runner doesn't build ($logs/runner.log)"
        grep -E -m5 -A8 '^error' "$logs/runner.log"
        exit 1
    fi
fi
tests=ok
if [[ -z $driver_only && -z $keep_dump ]]; then
    # The dump: only ever this script's own directory is removed.
    case $dump in */tcexec-wasm/dump) rm -rf "$dump" ;; esac
    mkdir -p "$dump"
    [[ -f $root/win32/pe-interp/Cargo.lock ]] || cp "$root/Cargo.lock" "$root/win32/pe-interp/Cargo.lock"
    # shellcheck disable=SC2086
    if ! TCEXEC_DUMP=$dump TCIR_LLVM_BIN=$bin CARGO_TARGET_DIR=$target cargo test -q --release \
        --manifest-path "$root/win32/pe-interp/Cargo.toml" -p theseus-jit --lib -- $filter > "$logs/tests.log" 2>&1; then
        tests=failed
        echo "tcexec_wasm: the tests failed on the build host ($logs/tests.log); the driver runs what they recorded"
        grep -E '^test result|^---- |panicked at' "$logs/tests.log" | head -20
    fi
fi
[[ -f $runner && -d $dump ]] || { echo "tcexec_wasm: no $runner or $dump"; exit 2; }

"$node" "$here/tcexec_wasm.mjs" --runner "$runner" --self-test platform ||
    { echo "tcexec_wasm: FAIL, the driver's self-test"; exit 1; }
rm -f "$logs"/shard-*
seq 0 $((jobs - 1)) | xargs -P "$jobs" -I{} bash -c \
    "'$node' '$here/tcexec_wasm.mjs' --runner '$runner' --dump '$dump' --lld '$bin/rust-lld' --shard {}/$jobs \
     --out '$logs/shard-{}.jsonl' > '$logs/shard-{}.log' 2>&1"
"$node" - "$logs" "$jobs" "$tests" "$(wc -l < "$dump/skipped.tsv" 2> /dev/null || echo 0)" << 'JS'
const fs = require('node:fs');
const [logs, jobs, tests, native] = process.argv.slice(2);
const total = {};
const imports = {};
let reported = 0;
for (let k = 0; k < +jobs; k++) {
  const file = `${logs}/shard-${k}.log`;
  const line = fs.existsSync(file) && fs.readFileSync(file, 'utf8').split('\n').find((l) => l.startsWith('summary '));
  if (!line) {
    console.log(`tcexec_wasm: shard ${k} didn't finish (${file})`);
    continue;
  }
  reported++;
  const s = JSON.parse(line.slice(8));
  for (const [key, v] of Object.entries(s)) if (typeof v === 'number') total[key] = (total[key] ?? 0) + v;
  for (const [key, v] of Object.entries(s.imports)) imports[key] = (imports[key] ?? 0) + v;
}
console.log(`tcexec_wasm: ${Object.entries(total).map(([k, v]) => `${k}=${v}`).join(', ')}`);
console.log(`tcexec_wasm: loads of an x86-64 variant only, not repeated: ${native}; imports the modules took: ` +
  (Object.entries(imports).sort().map(([k, v]) => `${k}=${v}`).join(', ') || 'none'));
const ok = reported === +jobs && tests === 'ok' && total.failed === 0 && total.loads_broken === 0 && total.runs > 0;
console.log(`tcexec_wasm: ${ok ? 'PASS' : 'FAIL'}`);
process.exit(ok ? 0 : 1);
JS
rc=$?
grep -h -m8 -E '^(FAIL|BROKEN) ' "$logs"/shard-*.log | cut -c1-400 | head -24
exit $rc
