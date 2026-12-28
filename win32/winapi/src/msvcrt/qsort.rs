// SPDX-License-Identifier: Apache-2.0 AND BSD-3-Clause
// The sort is a port of FreeBSD libc (the notice below); the rest is Apache-2.0.
// See NOTICE and doc/LICENSING.md.

//! qsort over guest memory, with the program's comparator.
//!
//! Provenance: a Rust port of FreeBSD libc's lib/libc/stdlib/qsort.c (Bentley & McIlroy's
//! "Engineering a Sort Function"), BSD-3-Clause (notice below). Added for msvcrt: only the
//! plumbing (guest addresses, the comparator called as cdecl code). Like msvcrt's own sort it
//! is not stable; the order of equal elements, and the sequence of comparisons, are
//! FreeBSD's rather than msvcrt's.
//!
//! FreeBSD's notice for qsort.c:
//!
//! Copyright (c) 1992, 1993 The Regents of the University of California. All rights
//! reserved.
//!
//! Redistribution and use in source and binary forms, with or without modification, are
//! permitted provided that the following conditions are met:
//! 1. Redistributions of source code must retain the above copyright notice, this list of
//!    conditions and the following disclaimer.
//! 2. Redistributions in binary form must reproduce the above copyright notice, this list of
//!    conditions and the following disclaimer in the documentation and/or other materials
//!    provided with the distribution.
//! 3. Neither the name of the University nor the names of its contributors may be used to
//!    endorse or promote products derived from this software without specific prior written
//!    permission.
//!
//! THIS SOFTWARE IS PROVIDED BY THE REGENTS AND CONTRIBUTORS ``AS IS'' AND ANY EXPRESS OR
//! IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF
//! MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE
//! REGENTS OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY,
//! OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//! SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
//! THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR
//! OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
//! POSSIBILITY OF SUCH DAMAGE.

use runtime::Context;

use super::call_cdecl;

struct Sorter<'a> {
    ctx: &'a mut Context,
    /// element size
    es: u32,
    /// the comparator
    cmp: u32,
}

impl Sorter<'_> {
    fn cmp(&mut self, a: u32, b: u32) -> i32 {
        call_cdecl(self.ctx, self.cmp, &[a, b])
    }

    // provenance-begin: other-BSD-3-Clause FreeBSD libc (freebsd-ltp/fbsd-src/lib/libc) stdlib/qsort.c swapfunc (56-65), med3 (81-90), local_qsort (104-198) (BSD-3-Clause)
    /// Swap `n` bytes at `a` and `b` (swapfunc; vecswap when n may be 0).
    fn swap(&mut self, a: u32, b: u32, n: u32) {
        let m = &mut self.ctx.memory;
        for k in 0..n {
            let t = m[a + k];
            m[a + k] = m[b + k];
            m[b + k] = t;
        }
    }

    fn med3(&mut self, a: u32, b: u32, c: u32) -> u32 {
        if self.cmp(a, b) < 0 {
            if self.cmp(b, c) < 0 {
                b
            } else if self.cmp(a, c) < 0 {
                c
            } else {
                a
            }
        } else if self.cmp(b, c) > 0 {
            b
        } else if self.cmp(a, c) < 0 {
            a
        } else {
            c
        }
    }

    /// Sort the `n` elements at `a` (local_qsort).
    fn sort(&mut self, mut a: u32, mut n: u32) {
        let es = self.es;
        // if there are less than 2 elements, then sorting is not needed
        if n < 2 {
            return;
        }
        loop {
            if n < 7 {
                let mut pm = a + es;
                while pm < a + n * es {
                    let mut pl = pm;
                    while pl > a && self.cmp(pl - es, pl) > 0 {
                        self.swap(pl, pl - es, es);
                        pl -= es;
                    }
                    pm += es;
                }
                return;
            }
            let mut pm = a + (n / 2) * es;
            if n > 7 {
                let mut pl = a;
                let mut pn = a + (n - 1) * es;
                if n > 40 {
                    let d = (n / 8) * es;
                    pl = self.med3(pl, pl + d, pl + 2 * d);
                    pm = self.med3(pm - d, pm, pm + d);
                    pn = self.med3(pn - 2 * d, pn - d, pn);
                }
                pm = self.med3(pl, pm, pn);
            }
            self.swap(a, pm, es);
            let (mut pa, mut pb) = (a + es, a + es);
            let (mut pc, mut pd) = (a + (n - 1) * es, a + (n - 1) * es);
            loop {
                while pb <= pc {
                    let r = self.cmp(pb, a);
                    if r > 0 {
                        break;
                    }
                    if r == 0 {
                        self.swap(pa, pb, es);
                        pa += es;
                    }
                    pb += es;
                }
                while pb <= pc {
                    let r = self.cmp(pc, a);
                    if r < 0 {
                        break;
                    }
                    if r == 0 {
                        self.swap(pc, pd, es);
                        pd -= es;
                    }
                    pc -= es;
                }
                if pb > pc {
                    break;
                }
                self.swap(pb, pc, es);
                pb += es;
                pc -= es;
            }

            let pn = a + n * es;
            let d1 = (pa - a).min(pb - pa);
            self.swap(a, pb - d1, d1);
            let d1 = (pd - pc).min(pn - pd - es);
            self.swap(pb, pn - d1, d1);

            let d1 = pb - pa;
            let d2 = pd - pc;
            if d1 <= d2 {
                // Recurse on left partition, then iterate on right partition
                if d1 > es {
                    self.sort(a, d1 / es);
                }
                if d2 > es {
                    a = pn - d2;
                    n = d2 / es;
                    continue;
                }
            } else {
                // Recurse on right partition, then iterate on left partition
                if d2 > es {
                    self.sort(pn - d2, d2 / es);
                }
                if d1 > es {
                    n = d1 / es;
                    continue;
                }
            }
            return;
        }
    }
    // provenance-end
}

// provenance: other-BSD-3-Clause lib/libc/stdlib/qsort.c [qsort] (BSD-3-Clause)
// Wine: include/msvcrt/stdlib.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn qsort(
    ctx: &mut Context,
    base: u32,
    #[size_t(nothing)] nmemb: u32,
    #[size_t(nothing)] size: u32,
    compar: u32,
) {
    if size == 0 {
        return;
    }
    Sorter {
        ctx,
        es: size,
        cmp: compar,
    }
    .sort(base, nmemb);
}

/// bsearch: the element of the sorted array at `base` that compares equal to `key`, or NULL.
/// Not part of the FreeBSD port above: a plain binary search probing the middle element
/// (lower middle) first, as msvcrt's does, so the comparator sees the same calls.
// Wine: dlls/msvcrt/misc.c bsearch (bsearch_s: probes min + (max - min) / 2; EINVAL and NULL
// for a zero size or a NULL comparator).
#[win32_derive::dllexport(cdecl)]
pub fn bsearch(
    ctx: &mut Context,
    key: u32,
    base: u32,
    #[size_t(nothing)] nmemb: u32,
    #[size_t(nothing)] size: u32,
    compar: u32,
) -> u32 {
    if size == 0 || compar == 0 {
        super::set_errno(ctx, super::EINVAL);
        return 0;
    }
    let (mut min, mut max) = (0i64, i64::from(nmemb).wrapping_sub(1));
    while min <= max {
        let cursor = min.wrapping_add(max.wrapping_sub(min).wrapping_div(2));
        let elem = base.wrapping_add((cursor as u32).wrapping_mul(size));
        let ret = super::call_cdecl(ctx, compar, &[key, elem]);
        if ret == 0 {
            return elem;
        }
        if ret < 0 {
            max = cursor.wrapping_sub(1);
        } else {
            min = cursor.wrapping_add(1);
        }
    }
    0
}
