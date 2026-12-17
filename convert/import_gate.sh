#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# import_gate.sh <repo> <layout> <accepted-file> [tc flags]: run tc --report-imports for a
# layout with the translate flags (translate_program.sh adds --scan-memory --functions), then
# convert/import_gate.py on the result. Takes a few seconds; run it before every game build.
# Reports in $GATE_OUT/stubreport/<layout stem>.{txt,json} (GATE_OUT default: <repo>/out/gate).
# Exit as import_gate.py's.
#   TC=<path> uses another tc binary (default <repo>/target/release/tc).
#   IMPORT_GATE=accept rewrites the accepted list (after reviewing each key only).
# A game's FIRST build (no accepted file, no imports.pending beside it) writes imports.pending: keys
# reached only through the callback tier and never seen in a run (imports.observed) pass as PENDING
# (see convert/import_gate.py).
set -uo pipefail
C=$(cd "$(dirname "$0")" && pwd)
T=$1; L=$2; A=$3; shift 3
stem=$(basename "$L" .layout)
# GATE_FRESH=1: the translation is about to be made again (convert.py), so the two checks of the
# existing translation's staleness below don't apply; the gate's verdict on the imports still does.
FRESH=${GATE_FRESH:-0}
# A layout edited after the last translation: the modules' IATs carry the old builtin numbering
# and the program jumps to the wrong builtins (a "jmp to null ptr" at startup). Retranslate.
for m in "$T/out/$stem"/*/src/lib.rs; do
  [ "$FRESH" = 1 ] && break
  [ -e "$m" ] || continue
  if [ "$L" -nt "$m" ]; then
    echo "import gate: $L changed after $m was translated: translate again first"; exit 1
  fi
done
OUT=${GATE_OUT:-$T/out/gate}/stubreport; mkdir -p "$OUT" "$T/out"
HAVE=$OUT/$stem.winapi_have.txt
python3 -I "$C/winapi_have.py" "$T/win32/winapi/src" > "$HAVE" || exit 2
# No functions at all: a wrong <repo> (or a winapi_have.py that matches nothing) would leave the
# stale-builtins check below comparing against nothing.
grep -q . "$HAVE" || { echo "import gate: no winapi functions found under $T/win32/winapi*/src"; exit 2; }
# A builtins table older than winapi: an import winapi now implements would still panic as a
# stub. Fail until the table is regenerated (translate again).
for B in "$T/out/$stem/prog/src/builtins.rs" "$T/out/$stem/p/prog/src/builtins.rs"; do
  [ "$FRESH" = 1 ] && break
  [ -e "$B" ] || continue
  stale=$(grep -o 'panic!("import [A-Za-z0-9_.]*![A-Za-z0-9_@]* is not implemented")' "$B" |
          sed 's/panic!("import \([^!]*\)!\([^ ]*\) .*/\1::\2/' | tr 'A-Z' 'a-z' |
          grep -Fxf <(tr 'A-Z' 'a-z' < "$HAVE") || true)
  if [ -n "$stale" ]; then
    echo "import gate: $B is older than winapi: it stubs functions winapi implements:"
    echo "$stale" | sed 's/^/  /'
    echo "  regenerate it (translate again) before building"
    exit 1
  fi
done
TCB=${TC:-$T/target/release/tc}
"$TCB" --help 2>/dev/null | grep -q report-imports ||
  { echo "import gate: $TCB has no --report-imports (build tc from this checkout)"; exit 2; }
# This run's report only: a tc that exits 0 without writing it must not pass on the last run's.
rm -f "$OUT/$stem.json"
if ! (cd "$T" && timeout 1200 "$TCB" --exe "$L" --layout "$L" --builtins "$HAVE" \
      --report-imports "$OUT" --out /dev/null --scan-memory --functions "$@" > "$OUT/$stem.gate.log" 2>&1); then
  echo "import gate: tc --report-imports failed (see $OUT/$stem.gate.log)"; tail -3 "$OUT/$stem.gate.log"; exit 2
fi
if [ "${IMPORT_GATE:-1}" = accept ]; then
  python3 -I "$C/import_gate.py" "$OUT/$stem.json" "$A" --accept
else
  python3 -I "$C/import_gate.py" "$OUT/$stem.json" "$A"
fi
