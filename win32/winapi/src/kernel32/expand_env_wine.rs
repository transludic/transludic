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
    let pct = u16::from(b'%');
    // Store `units` at `at`, growing the buffer as needed.
    let put = |dst: &mut Vec<u16>, at: usize, units: &[u16]| {
        let end = at.saturating_add(units.len());
        if dst.len() < end {
            dst.resize(end, 0);
        }
        if let Some(d) = dst.get_mut(at..end) {
            for (x, &u) in d.iter_mut().zip(units) {
                *x = u;
            }
        }
    };
    let mut pos = 0usize; // where the next copy goes in dst
    while let Some((&first, after)) = s.split_first() {
        let (var, len, copy_len): (Vec<u16>, usize, usize);
        if first != pct {
            let l = s.iter().position(|&c| c == pct).unwrap_or(s.len());
            let (text, rest) = s.split_at_checked(l).unwrap_or((s, &[]));
            var = text.to_vec();
            s = rest;
            len = l;
            copy_len = l;
        } else {
            // `after` is s without its '%'; `name` runs to the closing '%'.
            match after.iter().position(|&c| c == pct) {
                Some(n) => {
                    let (name, rest) = after.split_at_checked(n).unwrap_or((after, &[]));
                    let rest = rest.get(1..).unwrap_or(&[]); // past the closing '%'
                    match lookup(name) {
                        Some(value) => {
                            s = rest;
                            len = value.len();
                            let mut c = len;
                            if count <= c {
                                c = 0; // the entire value, or nothing at all
                            }
                            if count != 0 {
                                put(&mut dst, pos.saturating_add(c), &[0]);
                            }
                            var = value;
                            copy_len = c;
                        }
                        None => {
                            // "%name%" as written
                            len = n.saturating_add(2);
                            var = s.get(..len).unwrap_or(s).to_vec();
                            s = rest;
                            copy_len = len;
                        }
                    }
                }
                None => {
                    var = s.to_vec();
                    len = s.len();
                    s = &[];
                    copy_len = len;
                }
            }
        }
        total = total.saturating_add(len);
        if count != 0 {
            let mut copy = copy_len;
            let l = len.min(count);
            if count <= copy {
                copy = count.saturating_sub(1); // one unit short when it doesn't fit
            }
            put(&mut dst, pos, var.get(..copy.min(var.len())).unwrap_or(&[]));
            count = count.saturating_sub(l);
            pos = pos.saturating_add(copy);
        }
    }
    if count != 0 {
        put(&mut dst, pos, &[0]);
    }
    (dst, total, count != 0)
}
