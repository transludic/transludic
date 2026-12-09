// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ntdll/env.c RtlExpandEnvironmentStrings (LGPL-2.1-or-later)
//! %VARIABLE% expansion, ported from Wine (dlls/ntdll/env.c RtlExpandEnvironmentStrings,
//! Copyright the Wine project authors, LGPL-2.1-or-later), with its exact partial-buffer
//! behaviour. Contained here so it can be replaced as a unit; ExpandEnvironmentStringsA/W
//! (system.rs) only call it.

/// Expand `src` (UTF-16 units, no terminator) into a buffer of `count` units, as Wine's
/// RtlExpandEnvironmentStrings does: a defined %NAME% (case-insensitive; a name holding '='
/// after its first character never matches) becomes its value, an undefined one stays as
/// written, an unfinished '%' runs to the end as text. A value that doesn't fit is copied not at
/// all; other text that doesn't fit is copied one unit short; the result is NUL-terminated where
/// it ends while there is room. Returns (the units written, terminator included where written;
/// the total size needed with the terminator; whether it all fit).
pub(crate) fn expand(
    src: &[u16],
    count: usize,
    lookup: &dyn Fn(&[u16]) -> Option<Vec<u16>>,
) -> (Vec<u16>, usize, bool) {
    let mut dst: Vec<u16> = Vec::new();
    let mut count = count;
    let mut total = 1usize;
    let mut s = src;
    let put = |dst: &mut Vec<u16>, at: usize, units: &[u16]| {
        if dst.len() < at + units.len() {
            dst.resize(at + units.len(), 0);
        }
        dst[at..at + units.len()].copy_from_slice(units);
    };
    let mut pos = 0usize; // where the next copy goes in dst
    while !s.is_empty() {
        let (var, len, copy_len): (Vec<u16>, usize, usize);
        if s[0] != u16::from(b'%') {
            let l = s
                .iter()
                .position(|&c| c == u16::from(b'%'))
                .unwrap_or(s.len());
            var = s[..l].to_vec();
            s = &s[l..];
            len = l;
            copy_len = l;
        } else {
            let close = s[1..]
                .iter()
                .position(|&c| c == u16::from(b'%'))
                .map(|i| i + 1);
            match close {
                Some(l) => match lookup(&s[1..l]) {
                    Some(value) => {
                        s = &s[l + 1..];
                        len = value.len();
                        let mut c = len;
                        if count <= c {
                            c = 0; // the entire value, or nothing at all
                        }
                        if count != 0 {
                            put(&mut dst, pos + c, &[0]);
                        }
                        var = value;
                        copy_len = c;
                    }
                    None => {
                        var = s[..l + 1].to_vec();
                        len = l + 1;
                        s = &s[l + 1..];
                        copy_len = len;
                    }
                },
                None => {
                    var = s.to_vec();
                    len = s.len();
                    s = &[];
                    copy_len = len;
                }
            }
        }
        total += len;
        if count != 0 {
            let mut copy = copy_len;
            let mut l = len;
            if count < l {
                l = count;
            }
            if count <= copy {
                copy = count - 1; // one unit short when it doesn't fit
            }
            put(&mut dst, pos, &var[..copy.min(var.len())]);
            count -= l;
            pos += copy;
        }
    }
    if count != 0 {
        put(&mut dst, pos, &[0]);
    }
    (dst, total, count != 0)
}
