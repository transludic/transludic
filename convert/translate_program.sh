#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Translate a multi-module program (tc --layout): one crate per module plus a program crate.
# Usage: convert/translate_program.sh <layout file> <out dir under out/> <crate prefix> [tc args]
#   e.g. convert/translate_program.sh my.layout mygame mg
#   TC=<path> uses another tc binary (relative to the checkout); UTSUSHI=<dir> (or THESEUS=<dir>)
#   uses another checkout (e.g. a git worktree) for the output crates and the build.
# Module crates: out/<dir>/<stem> (crate <prefix>_<stem>); program: out/<dir>/prog (<prefix>_prog,
# binary and wasm cdylib). Logs: $TC_LOGS/prog-<prefix>-<stem>.tc.log
# Module crates depend only on runtime: they call system imports by program-wide address, and
# the program crate's generated builtins.rs maps those to winapi (or to panicking stubs for
# what winapi lacks), so changing winapi only rebuilds the program crate.
set -euo pipefail
C=$(cd "$(dirname "$0")" && pwd)
T=${UTSUSHI:-${THESEUS:-$(dirname "$C")}}; TC=${TC:-target/release/tc}
# Generated code isn't formatted (rustfmt is most of tc's time); RUSTFMT=1 formats it.
FMT=--no-rustfmt; [ "${RUSTFMT:-0}" = 1 ] && FMT=
LAYOUT=$(realpath "$1"); D=$2; P=$3; shift 3
has_sse=0
for arg in "$@"; do [ "$arg" = --sse ] && has_sse=1; done
# TC_LOGS=<dir>: where tc's logs go (default out/<dir>.logs).
LOGS=${TC_LOGS:-$T/out/$D.logs}; mkdir -p "$LOGS"
LDIR=$(dirname "$LAYOUT")
# HAVE=<file>: where to list winapi's functions (every winapi crate's: convert/winapi_roots.py).
HAVE=${HAVE:-$LOGS/winapi_have.txt}
python3 -I "$C/winapi_have.py" "$T/win32/winapi/src" > "$HAVE"
# OWN_WORKSPACE=1: the program's crates form a workspace of their own, out/<dir>/Cargo.toml (its
# dependencies and profiles copied from the checkout's root manifest, its lock file started from the
# root's), so the root Cargo.toml and Cargo.lock aren't edited; build-wasm.sh builds such a program
# through that manifest. Otherwise the crates are added to the root workspace (uncommitted edits).
WS=$T/Cargo.toml
if [ "${OWN_WORKSPACE:-0}" = 1 ]; then
  WS=$T/out/$D/Cargo.toml
  mkdir -p "$T/out/$D"
  python3 -I - "$T" "$D" <<'PY'
import os, re, sys
t, d = sys.argv[1], sys.argv[2]
ws = os.path.join(t, "out", d, "Cargo.toml")
root = open(os.path.join(t, "Cargo.toml")).read()
up = os.path.relpath(t, os.path.join(t, "out", d))
# [workspace.dependencies] with paths relative to the program's directory; the root's profiles
# (not its per-package ones, which name the root's crates).
deps = re.search(r"^\[workspace\.dependencies\]\n(.*?)(?=^\[)", root, re.S | re.M).group(1)
deps = re.sub(r'path = "([^"]+)"', lambda m: f'path = "{up}/{m.group(1)}"', deps)
profiles = "".join(m.group(0) for m in re.finditer(r"^\[profile\.(?!release\.package\.)[^\]]+\]\n(?:[^\[\n].*\n|\n)*", root, re.M))
old = open(ws).read() if os.path.exists(ws) else ""
members = re.search(r"^members = \[\n(.*?)^\]", old, re.S | re.M)
packages = "".join(m.group(0) for m in re.finditer(r"^\[profile\.release\.package\.[^\]]+\]\n(?:[^\[\n].*\n|\n)*", old, re.M))
open(ws, "w").write("# Written by convert/translate_program.sh (OWN_WORKSPACE=1): this program's workspace.\n"
                    "[workspace]\nresolver = \"2\"\nmembers = [\n" + (members.group(1) if members else "") + "]\n\n"
                    "[workspace.dependencies]\n" + deps.rstrip() + "\n\n" + profiles.rstrip() + "\n" + ("\n" + packages.rstrip() + "\n" if packages else ""))
PY
  [ -f "$T/out/$D/Cargo.lock" ] || cp "$T/Cargo.lock" "$T/out/$D/Cargo.lock"
fi
add_member() {
  local m=$1
  [ "$WS" = "$T/Cargo.toml" ] || m=${m#out/$D/}
  grep -q "\"$m\"" "$WS" || sed -i "s|^members = \[|members = [\n  \"$m\",|" "$WS"
}
# tc's time and memory in its log, where GNU time is installed.
# (GNU time only: the BSD/macOS one has no -f.)
TIME=(); /usr/bin/time -f "" true >/dev/null 2>&1 && TIME=(/usr/bin/time -f "tc: %es %MKB")
stems=(); deps=""; jobs_=(); x64=0
# The stem names a crate: lowercase, and dots or dashes (ioquake3.x86_64.exe) become _.
stem_of() { local s; s=$(basename "$1"); s=${s%.*}; echo "$s" | tr 'A-Z.-' 'a-z__'; }
# An exe that shares its name with one of the program's DLLs (the Deus Ex demo's DeusEx.exe and
# DeusEx.dll) is <stem>_exe, as tc names it (tc/src/layout.rs): the DLL keeps the stem.
all_stems=$(grep -vE '^\s*(#|dynamic\b|exe_base\b|layer\b|crt\b|$)' "$LAYOUT" | while read -r f _; do stem_of "$f"; done)
while read -r file winpath; do
  file=${file%%#*}; [ -z "$file" ] && continue
  [ "$file" = dynamic ] && continue  # "dynamic <dll>": not a module
  [ "$file" = exe_base ] && continue  # "exe_base <addr>": where the exe goes, not a module
  [ "$file" = layer ] && continue  # "layer <file>": a layer's export list (tc reads it), not a module
  [ "$file" = crt ] && continue  # "crt <dll>": a C runtime winapi's msvcrt serves (tc reads it), not a module
  stem=$(stem_of "$file")
  if [ ${#stems[@]} = 0 ] && [ "$(grep -cx "$stem" <<< "$all_stems")" -gt 1 ]; then stem=${stem}_exe; fi
  O=$T/out/$D/$stem
  mkdir -p "$O/src"
  cat > "$O/Cargo.toml" <<EOT
[package]
name = "${P}_$stem"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["rlib"]

[dependencies]
runtime = { workspace = true }
EOT
  printf 'mod generated;\npub use generated::MODULE;\n' > "$O/src/lib.rs"
  add_member "out/$D/$stem"
  # Full variable debug info makes LLVM quadratic on the giant generated functions (SoftDrv's
  # DrawComplexSurface didn't finish in 25 min); line tables are enough for profiling.
  grep -q "^\[profile.release.package.${P}_$stem\]" "$WS" ||
    printf '\n[profile.release.package.%s_%s]\ndebug = "line-tables-only"\n' "$P" "$stem" >> "$WS"
  # <stem>.entries beside the layout: code addresses tc's discovery misses in that module (one hex
  # address per line), e.g. targets of call tables it doesn't recognise.
  entries=(); [ -f "$LDIR/$stem.entries" ] && entries=(--entry-points-file "$LDIR/$stem.entries")
  # Modules translate in parallel.
  # A module's file: absolute, or relative to the layout's directory.
  case $file in /*) src=$file ;; *) src=$LDIR/$file ;; esac
  [ -f "$src" ] || { echo "translate_program.sh: no module file $src (layout line: $file $winpath)"; exit 1; }
  (cd "$T" && "${TIME[@]}" $TC --exe "$src" --layout "$LAYOUT" \
      --out "out/$D/$stem" --scan-memory --functions $FMT "${entries[@]}" "$@" > "$LOGS/prog-$P-$stem.tc.log" 2>&1) &
  jobs_+=("$!")
  stems+=("$stem"); deps+="${P}_$stem = { path = \"../$stem\" }"$'\n'
done < "$LAYOUT"
for k in "${!stems[@]}"; do
  stem=${stems[$k]}
  echo "== $stem"
  wait "${jobs_[$k]}" || { tail -5 "$LOGS/prog-$P-$stem.tc.log"; exit 1; }
  grep -E 'layout:|functions:|coverage:' "$LOGS/prog-$P-$stem.tc.log" | sed 's/^INFO *[^ ]* /  /'
  # Direct calls into other modules (tc guards.rs): tc lists the module crates the code calls
  # in <out>/deps, which reach them through their `exports`.
  O=$T/out/$D/$stem
  if grep -q '^pub mod exports' "$O/src/generated.rs"; then
    echo 'pub use generated::exports;' >> "$O/src/lib.rs"
  fi
  if [ -s "$O/deps" ]; then
    while read -r dep; do
      echo "m_$dep = { package = \"${P}_$dep\", path = \"../$dep\" }" >> "$O/Cargo.toml"
    done < "$O/deps"
  fi
  # 64-bit code, 32-bit SSE (--sse), and imports of winapi's variables need the x64 feature of
  # runtime (and of winapi, in the program crate). 32-bit programs build without it, which keeps
  # runtime's and winapi's data laid out as without 64-bit support. Functions lowered to LLVM IR
  # reach the xmm registers through the runtime's tcir_xmm_off, which needs it too (2699).
  if [ "$has_sse" = 1 ] || grep -rqsE 'ctx\.cpu64|register_data_import' "$O/src" || grep -rqsw tcir_xmm_off "$O/ir"; then
    sed -i 's|^runtime = { workspace = true }$|runtime = { workspace = true, features = ["x64"] }|' "$O/Cargo.toml"
    x64=1
  fi
done

# Every function has to be IR code, and every IR file good, before any of it compiles.
python3 -I "$C/verify_ir.py" "${stems[@]/#/$T/out/$D/}" ||
  { echo "translate_program.sh: the IR check failed (above): nothing to build"; exit 1; }

# Lifted replacements of translated functions (runtime hooks.rs), if out/<dir>/lift exists: a
# crate <prefix>_lift (depending on runtime) whose install() calls runtime::register_lifted.
# The functions need an entry hook: translate with TC_HOOK=<their addresses>.
lift_dep=""; lift_call=""
if [ -f "$T/out/$D/lift/Cargo.toml" ]; then
  lift_dep="${P}_lift = { path = \"../lift\" }"$'\n'; lift_call="    ${P}_lift::install();"$'\n'
  add_member "out/$D/lift"
fi
O=$T/out/$D/prog
mkdir -p "$O/src"
winapi_features=""; [ $x64 = 1 ] && winapi_features=', features = ["x64"]'
cat > "$O/Cargo.toml" <<EOT
[package]
name = "${P}_prog"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[[bin]]
name = "${P}_prog"
path = "src/main.rs"

[dependencies]
host = { workspace = true }
runtime = { workspace = true }
winapi = { workspace = true$winapi_features }
$deps$lift_dep
[target.'cfg(target_family = "wasm")'.dependencies]
wasm-bindgen = { workspace = true }

[features]
wasm_worker = ['host/wasm_worker']
EOT
exe=${stems[0]}; dlls=""
for s in "${stems[@]:1}"; do dlls+="&${P}_$s::MODULE, "; done
(cd "$T" && $TC --exe "$LAYOUT" --layout "$LAYOUT" --builtins "$HAVE" \
    --emit-builtins "$O/src/builtins.rs" --out /dev/null)
cat > "$O/src/lib.rs" <<EOT
#[cfg(target_family = "wasm")]
use wasm_bindgen::prelude::*;

mod builtins;

#[cfg_attr(target_family = "wasm", wasm_bindgen)]
pub fn main() {
$lift_call    winapi::program::run(&${P}_$exe::MODULE, &[$dlls], builtins::BUILTINS, builtins::register);
}
EOT
printf 'fn main() {\n    winapi::launcher_asks_for_network();\n    %s_prog::main();\n}\n' "$P" > "$O/src/main.rs"
add_member "out/$D/prog"
echo "program crate: out/$D/prog (${P}_prog)"
