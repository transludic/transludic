# SPDX-License-Identifier: Apache-2.0
"""List the functions winapi provides as builtins, one 'dll::func' per line (for tc --builtins),
from every winapi crate's sources (the core, the split-out crates, the facade)."""
import glob, os, re, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import winapi_roots  # noqa: E402
# winapi_have.py <src>...: theseus/win32/winapi/src stands for every winapi crate's sources
# (win32/winapi_*/src beside it: convert/winapi_roots.py); any other directory for itself.
ROOTS = [r for a in sys.argv[1:] for r in winapi_roots.roots(a)]
out = set()
for T, d in ((T, d) for T in ROOTS for d in sorted(os.listdir(T))):
    p = os.path.join(T, d)
    files = glob.glob(p + '/**/*.rs', recursive=True) if os.path.isdir(p) else ([p] if p.endswith('.rs') else [])
    for fn in files:
        for m in re.finditer(r'#\[win32_derive::dllexport[^\]]*\]\s*(?:(?:#\[[^\]]*\]|//[^\n]*)\s*)*pub (?:unsafe )?fn (\w+)', open(fn).read()):
            out.add(f"{d.replace('.rs', '')}::{m.group(1)}")
        # Inline modules (COM interfaces, e.g. dsound's IDirectSound): their methods are
        # builtins named dll::Interface::Method.
        src = open(fn).read()
        for m in re.finditer(r'\npub mod (\w+) \{', src):
            depth, i = 1, m.end()
            while depth and i < len(src):
                depth += {'{': 1, '}': -1}.get(src[i], 0)
                i += 1
            for f in re.finditer(r'#\[win32_derive::dllexport[^\]]*\]\s*(?:(?:#\[[^\]]*\]|//[^\n]*)\s*)*pub (?:unsafe )?fn (\w+)', src[m.end():i]):
                out.add(f"{d.replace('.rs', '')}::{m.group(1)}::{f.group(1)}")
        # Hand-written builtins (no dllexport wrapper), e.g. RaiseException.
        for m in re.finditer(r'pub fn (\w+)_stdcall\(ctx: &mut Context\) -> Cont', open(fn).read()):
            out.add(f"{d.replace('.rs', '')}::{m.group(1)}")
print('\n'.join(sorted(out)))
