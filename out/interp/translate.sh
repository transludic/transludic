#!/bin/bash
# The interpreter-fallback spike (deusex-web plans/interpreter-fallback.md): interp.exe from
# deusex-web's bench/interp.c (build_interp.sh). secret() and tproc() are reachable only through
# pointers computed at run time, so this translation leaves them out and they run in the
# interpreter (runtime feature `interp`).
# ENTRIES=<file> adds the addresses a run logged (THESEUS_MISSING_ADDRS=<file>) as entry points:
# the "learning" pass, after which nothing is interpreted.
set -e
cd "$(git rev-parse --show-toplevel)"
extra=()
[ -n "${ENTRIES:-}" ] && extra=(--entry-points-file "$ENTRIES")
cargo run --release -p tc -- --exe ../../bench/interp.exe --out out/interp --functions "${extra[@]}"
