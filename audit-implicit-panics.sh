#!/bin/bash
# audit-implicit-panics.sh [--accept] [report-file]: run clippy's restriction lints on winapi
# (natively, and for wasm32 when that target is installed), then audit-implicit-panics.py on the
# result: implicit panics (computed clamp bounds, indexing, slicing, unwrap, division, underflow
# feeding an index) ranked by reachability, and a gate that fails on findings not in
# win32/winapi/implicit-panics.accepted. A few minutes (a clippy check of winapi and its deps).
#   --accept      rewrite the accepted list with the current findings (after review only)
#   report-file   the full ranked list (default: target-panic/implicit-panics.txt)
#   PANIC_GATE=0 skips it. CARGO_TARGET_DIR defaults to target-panic (clippy's own build).
# Exit as audit-implicit-panics.py's: 0 pass, 1 new findings, 2 bad input or a build error.
set -uo pipefail
T=$(cd "$(dirname "$0")" && pwd)
[ "${PANIC_GATE:-1}" = 0 ] && { echo "implicit-panic gate: skipped (PANIC_GATE=0)"; exit 0; }
ACCEPT=
[ "${1:-}" = --accept ] && { ACCEPT=--accept; shift; }
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$T/target-panic}
OUT=$CARGO_TARGET_DIR/implicit-panics; mkdir -p "$OUT"
REPORT=${1:-$CARGO_TARGET_DIR/implicit-panics.txt}
LINTS=(-A clippy::all -W clippy::indexing_slicing -W clippy::arithmetic_side_effects
       -W clippy::unwrap_used -W clippy::expect_used -W clippy::get_unwrap -W clippy::panic
       -W clippy::integer_division -W clippy::modulo_arithmetic -W clippy::string_slice
       -W clippy::unreachable -W clippy::todo -W clippy::unimplemented)
JSONS=()
run() {  # run <name> [cargo args]: clippy's JSON into $OUT/<name>.json
  local name=$1; shift
  # (touch: clippy reports only for a crate it checks, not one cargo considers fresh.)
  touch "$T/win32/winapi/src/lib.rs"
  if (cd "$T" && timeout 3600 cargo clippy -p winapi --lib --message-format=json "$@" -- "${LINTS[@]}" \
        > "$OUT/$name.json" 2> "$OUT/$name.log"); then
    JSONS+=("$OUT/$name.json")
  else
    echo "implicit-panic gate: clippy ($name) failed (see $OUT/$name.log)"; tail -3 "$OUT/$name.log"
    return 1
  fi
}
run native || exit 2
# The web's build (cfg(target_family = "wasm") code); stable clippy checks it without build-std.
if rustup target list --installed 2>/dev/null | grep -q wasm32-unknown-unknown; then
  run wasm32 --target wasm32-unknown-unknown || echo "implicit-panic gate: wasm32 pass skipped"
fi
python3 -I "$T/audit-implicit-panics.py" "${JSONS[@]}" --report "$REPORT" $ACCEPT
