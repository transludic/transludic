#!/bin/bash
# Run the x86-TSO litmus suite (issue 2460; README.md) through herd7 and print one line per test:
#   <mapping> <test> <forbidden|allowed|ERROR>
# compared with expected.tsv unless --print.
#
#   runtime/litmus/run.sh [--print] [mapping...]
#
# herd7: $HERD7, else herd7 on PATH (herdtools7 7.58: github.com/herd/herdtools7). Absent, it says
# so and exits 77 (skipped). At most $LITMUS_JOBS (default 4) herd7 runs at once.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
herd=${HERD7:-$(command -v herd7 || true)}
if [ -z "$herd" ] || [ ! -x "$herd" ]; then
    echo "litmus: SKIPPED: herd7 not found (set HERD7 or put herd7 on PATH)" >&2
    exit 77
fi
print=0
[ "${1:-}" = --print ] && { print=1; shift; }
mappings=("$@")
[ ${#mappings[@]} -gt 0 ] || mappings=(x86 a64-tc a64-tc-tso a64-interp a64-interp-tso wasm-arm-llsc wasm-arm-tso c11 c11-tso)
python3 "$here/gen.py" --check || { echo "litmus: files are stale: run runtime/litmus/gen.py" >&2; exit 1; }

one() {
    local herd=$1 f=$2 m t model=() out v filt twin
    m=$(basename "$(dirname "$f")"); t=$(basename "$f" .litmus)
    case $m in c11*) model=(-model rc11.cat) ;; esac
    out=$(timeout 300 "$herd" -speedcheck true "${model[@]}" "$f" 2>&1) || true
    case $(printf '%s\n' "$out" | awk '/^Observation/ {print $3}') in
        Never) v=forbidden ;;
        Sometimes | Always) v=allowed ;;
        *) v=ERROR ;;
    esac
    # A run kept only if its store-exclusive or CAS try succeeded (X8/X9 = 0, gen.py): the
    # filter alone must be reachable, or the Never above says nothing.
    filt=$(grep '^exists' "$f" | grep -o '[0-9]:X[89]=0' | paste -sd' ' | sed 's| | /\\ |g')
    if [ -n "$filt" ] && [ "$v" = forbidden ]; then
        twin=$(mktemp --suffix=.litmus)
        { grep -v '^exists' "$f"; printf 'exists (%s)\n' "$filt"; } >"$twin"
        case $(timeout 300 "$herd" -speedcheck true "$twin" 2>&1 | awk '/^Observation/ {print $3}') in
            Sometimes | Always) ;;
            *) v=VACUOUS ;;
        esac
        rm -f "$twin"
    fi
    printf '%s\t%s\t%s\n' "$m" "$t" "$v"
}
export -f one
results=$(for m in "${mappings[@]}"; do ls "$here/$m"/*.litmus; done |
    xargs -P "${LITMUS_JOBS:-4}" -I{} bash -c 'one "$0" "$1"' "$herd" {} | sort)
if [ $print = 1 ]; then
    printf '%s\n' "$results"
    exit 0
fi
# expected.tsv: mapping, test, verdict, issue. Every verdict must match it, and an outcome x86
# forbids that a target mapping allows must name the issue that tracks it (c11, the language
# level, is reported but not held to that: see README.md).
bad=0
x86f=$(printf '%s\n' "$results" | awk -F'\t' '$1 == "x86" && $3 == "forbidden" {print $2}')
while IFS=$'\t' read -r m t v; do
    row=$(grep -v "^#" "$here/expected.tsv" | awk -F'\t' -v m="$m" -v t="$t" '$1 == m && $2 == t')
    want=$(printf '%s' "$row" | cut -f3); issue=$(printf '%s' "$row" | cut -f4)
    if [ "$v" != "$want" ]; then
        echo "litmus: $m $t: herd7 says $v, expected.tsv says ${want:-nothing}"
        bad=1
    fi
    case $m in x86 | c11*) continue ;; esac
    if [ "$v" = allowed ] && grep -qx -- "$t" <<<"$x86f" && [ -z "$issue" ]; then
        echo "litmus: $m $t: x86 forbids the outcome, $m allows it, and no issue tracks it"
        bad=1
    fi
done <<<"$results"
n=$(printf '%s\n' "$results" | wc -l)
[ $bad = 0 ] && echo "litmus: $n verdicts match expected.tsv"
exit $bad
