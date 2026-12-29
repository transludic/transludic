#!/bin/bash
# audit-implicit-panics.sh [--accept] [report-file]: run clippy's restriction lints on each audited
# crate, winapi (the core), winapi_d3dx9, winapi_misc and dos (natively, and for wasm32 when that target is
# installed), then audit-implicit-panics.py on the result: implicit panics (computed clamp bounds,
# indexing, slicing, unwrap, division, underflow feeding an index) ranked by reachability, and a
# gate that fails on findings not in the crate's implicit-panics.accepted (win32/winapi/,
# win32/winapi_d3dx9/, win32/winapi_misc/, dos/). A few minutes (a clippy check of each crate and its deps).
#   --accept      rewrite the accepted lists with the current findings (after review only)
#   --shrink      no clippy run: from the last run's JSON (target-panic/implicit-panics/), drop the
#                 accepted keys with no finding and lower counts above the findings' (merge-fixes
#                 runs it after each merge: the counts ratchet down, issue 489)
#   report-file   the full ranked list (default: target-panic/implicit-panics.txt; the other
#                 crates' beside it, implicit-panics-<package>.txt)
#   PANIC_GATE=0 skips it. CARGO_TARGET_DIR defaults to target-panic (clippy's own build).
# Exit as audit-implicit-panics.py's: 0 pass, 1 new findings, 2 bad input or a build error.
set -uo pipefail
T=$(cd "$(dirname "$0")" && pwd)
[ "${PANIC_GATE:-1}" = 0 ] && { echo "implicit-panic gate: skipped (PANIC_GATE=0)"; exit 0; }
ACCEPT=
[ "${1:-}" = --accept ] && { ACCEPT=--accept; shift; }
[ "${1:-}" = --shrink ] && { ACCEPT=--shrink; shift; }
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$T/target-panic}
OUT=$CARGO_TARGET_DIR/implicit-panics; mkdir -p "$OUT"
REPORT=${1:-$CARGO_TARGET_DIR/implicit-panics.txt}
LINTS=(-A clippy::all -W clippy::indexing_slicing -W clippy::arithmetic_side_effects
       -W clippy::unwrap_used -W clippy::expect_used -W clippy::get_unwrap -W clippy::panic
       -W clippy::integer_division -W clippy::modulo_arithmetic -W clippy::string_slice
       -W clippy::unreachable -W clippy::todo -W clippy::unimplemented)
# Audited crates: package, path, and (for a crate without dllexports) its entry points: the DOS
# layers' dispatchers and port handlers, which translated code calls with the guest's registers.
DOS_ENTRY='int|in_|in16|out|out16|service|bios_stub|irq16|interrupt|port_in|port_out|int21|int21_real|int10|int10_real|int16|int1a|int33|int2f|int15|int31|services|real_mode_call|deliver_pending|poll_host|mouse_events'
rc=0
if [ "$ACCEPT" = --shrink ]; then
  for spec in "winapi:win32/winapi:" "winapi_compat:win32/winapi_compat:" "winapi_d3dx9:win32/winapi_d3dx9:" "winapi_dsound:win32/winapi_dsound:" "winapi_dx_legacy:win32/winapi_dx_legacy:" "winapi_misc:win32/winapi_misc:" "winapi_msvcrt:win32/winapi_msvcrt:" "winapi_winmm:win32/winapi_winmm:" "dos:dos:$DOS_ENTRY"; do
    IFS=: read -r PKG CRATE ENTRY <<< "$spec"
    JSONS=()
    for j in "$OUT/$PKG-native.json" "$OUT/$PKG-wasm32.json"; do [ -s "$j" ] && JSONS+=("$j"); done
    [ ${#JSONS[@]} -gt 0 ] || { echo "implicit-panic gate: no clippy JSON of $PKG to shrink from"; exit 2; }
    python3 -I "$T/audit-implicit-panics.py" "${JSONS[@]}" --crate "$CRATE" ${ENTRY:+--entry "$ENTRY"} \
      --report /dev/null --shrink || exit 2
  done
  exit 0
fi
# A suppressed lint hides its findings from the gate: none of the audited lints may be allowed or
# expected in an audited crate's sources (issue 489).
AUDITED=$(printf '%s\n' "${LINTS[@]}" | sed -n 's/^clippy::\(.*\)/\1/p' | grep -vx all | paste -sd'|')
# A group allow turns them off too (issue 2340): warnings or clippy::restriction, at crate or
# module level, and a [lints] table in the crate's Cargo.toml (or lints.workspace).
SUPP=$(cd "$T" && { grep -rnE "(allow|expect)\([^)]*clippy::($AUDITED)\b" win32/winapi/src win32/winapi_compat/src win32/winapi_d3dx9/src win32/winapi_dsound/src win32/winapi_dx_legacy/src win32/winapi_misc/src win32/winapi_msvcrt/src win32/winapi_winmm/src dos/src
  grep -rnE "(allow|expect)\([^)]*(\bwarnings\b|clippy::restriction\b)" win32/winapi/src win32/winapi_compat/src win32/winapi_d3dx9/src win32/winapi_dsound/src win32/winapi_dx_legacy/src win32/winapi_misc/src win32/winapi_msvcrt/src win32/winapi_winmm/src dos/src
  grep -nHE "^[[:space:]]*(\[lints|lints[.[:space:]=])" win32/winapi/Cargo.toml win32/winapi_compat/Cargo.toml win32/winapi_d3dx9/Cargo.toml win32/winapi_dsound/Cargo.toml win32/winapi_dx_legacy/Cargo.toml win32/winapi_misc/Cargo.toml win32/winapi_msvcrt/Cargo.toml win32/winapi_winmm/Cargo.toml dos/Cargo.toml; } 2>/dev/null)
if [ -n "$SUPP" ]; then
  echo "implicit-panic gate: FAILED, an audited lint is suppressed (fix the site instead):"; echo "$SUPP"
  rc=1
fi
for spec in "winapi:win32/winapi:" "winapi_compat:win32/winapi_compat:" "winapi_d3dx9:win32/winapi_d3dx9:" "winapi_dsound:win32/winapi_dsound:" "winapi_dx_legacy:win32/winapi_dx_legacy:" "winapi_misc:win32/winapi_misc:" "winapi_msvcrt:win32/winapi_msvcrt:" "winapi_winmm:win32/winapi_winmm:" "dos:dos:$DOS_ENTRY"; do
  IFS=: read -r PKG CRATE ENTRY <<< "$spec"
  JSONS=()
  run() {  # run <name> [cargo args]: clippy's JSON into $OUT/<name>.json
    local name=$1; shift
    # (touch: clippy reports only for a crate it checks, not one cargo considers fresh.)
    touch "$T/$CRATE/src/lib.rs"
    if (cd "$T" && timeout 3600 cargo clippy -p "$PKG" --lib --message-format=json "$@" -- "${LINTS[@]}" \
          > "$OUT/$name.json" 2> "$OUT/$name.log"); then
      JSONS+=("$OUT/$name.json")
    else
      echo "implicit-panic gate: clippy ($name) failed (see $OUT/$name.log)"; tail -3 "$OUT/$name.log"
      return 1
    fi
  }
  run "$PKG-native" || exit 2
  # The web's build (cfg(target_family = "wasm") code); stable clippy checks it without build-std.
  if rustup target list --installed 2>/dev/null | grep -q wasm32-unknown-unknown; then
    # A failed pass is a build error, not a skip: the cfg(wasm) sites would go unchecked (issue 489).
    run "$PKG-wasm32" --target wasm32-unknown-unknown || exit 2
  fi
  R=$REPORT; [ "$PKG" = winapi ] || R=${REPORT%.txt}-$PKG.txt
  python3 -I "$T/audit-implicit-panics.py" "${JSONS[@]}" --crate "$CRATE" ${ENTRY:+--entry "$ENTRY"} \
    --report "$R" $ACCEPT
  r=$?
  [ $r -gt $rc ] && rc=$r
done
exit $rc
