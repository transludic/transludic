#!/bin/bash
# Warn if out-of-tree builtin modules (doc/extern-builtins.md) show up in what git tracks:
# - a configured module directory inside this checkout that git doesn't ignore, or tracks files of;
# - a tracked or staged file with the same content as a file of a configured module (a copy);
# - a tracked or staged file naming an extern module's builtins (`winapi::ext::<name>::`), e.g. a
#   program crate's builtins.rs generated while a module was configured;
# - the setting file itself tracked.
# The fixture win32/tests/exthello and this mechanism's own docs are exempt.
# Usage: extern-builtins-check.sh [--strict]   (--strict: exit 1 on a warning, for a
# pre-commit hook; build-wasm.sh runs it without). Reads the same setting as winapi's build.rs:
# UTSUSHI_EXTERN_BUILTINS if set, else THESEUS_EXTERN_BUILTINS (the old name) if set, else
# win32/winapi/extern_builtins.local.
set -uo pipefail
strict=0; [ "${1:-}" = --strict ] && strict=1
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel 2>/dev/null) || exit 0
cd "$root" || exit 0
conf=win32/winapi/extern_builtins.local
exempt='^(win32/tests/exthello/|doc/extern-builtins\.md$|extern-builtins-check\.sh$)'
warnings=0
warn() { echo "extern-builtins-check: warning: $*" >&2; warnings=$((warnings + 1)); }

# The configured directories (as build.rs reads them).
dirs=()
if [ -n "${UTSUSHI_EXTERN_BUILTINS+set}" ]; then
  IFS=: read -ra entries <<< "$UTSUSHI_EXTERN_BUILTINS"
  base=/
elif [ -n "${THESEUS_EXTERN_BUILTINS+set}" ]; then
  IFS=: read -ra entries <<< "$THESEUS_EXTERN_BUILTINS"
  base=/
else
  entries=()
  if [ -f "$conf" ]; then
    while IFS= read -r line; do entries+=("$line"); done < <(sed 's/#.*//' "$conf")
  fi
  base=$root/win32/winapi
fi
for e in "${entries[@]}"; do
  e=$(echo "$e" | xargs)
  [ -z "$e" ] && continue
  d=${e#*=}
  [ "${d#/}" = "$d" ] && d=$base/$d
  d=$(realpath -e "$d" 2>/dev/null) || { warn "configured module directory $e does not exist"; continue; }
  dirs+=("$d")
done

if git ls-files --error-unmatch "$conf" >/dev/null 2>&1; then
  warn "$conf is tracked: it is this checkout's private setting"
fi

# Blob ids of what is tracked or staged (the index), to spot copies of module files.
index=$(git ls-files -s | awk '{print $2 "\t" $0}' | cut -f1,3)
for d in "${dirs[@]}"; do
  case "$d/" in
    "$root"/*)
      rel=${d#"$root"/}
      if grep -qE "$exempt" <<< "$rel/"; then
        :
      elif [ -n "$(git ls-files -- "$rel" | grep -Ev "$exempt")" ]; then
        warn "git tracks files of the extern module $rel"
      elif ! git check-ignore -q "$rel"; then
        warn "the extern module $rel is inside the checkout and not ignored (move it out, or ignore it)"
      fi
      ;;
  esac
  while IFS= read -r -d '' f; do
    h=$(git hash-object "$f")
    hits=$(grep "^$h"$'\t' <<< "$index" | cut -f2 | grep -Ev "$exempt")
    [ -n "$hits" ] && warn "$f has the content of the tracked file(s): $(echo $hits)"
  done < <(find "$d" -type f -not -path '*/.git/*' -print0)
done

hits=$(git grep --cached -lE 'winapi::ext::[A-Za-z0-9_]+::' 2>/dev/null | grep -Ev "$exempt")
[ -n "$hits" ] && warn "tracked files call extern builtins (winapi::ext::...): $(echo $hits)"

if [ $warnings -gt 0 ] && [ $strict = 1 ]; then
  echo "extern-builtins-check: $warnings warning(s); not committing (doc/extern-builtins.md)" >&2
  exit 1
fi
exit 0
