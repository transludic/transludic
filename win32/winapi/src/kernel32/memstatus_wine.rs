// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/kernel32/heap.c GlobalMemoryStatus (LGPL-2.1-or-later)
//! GlobalMemoryStatus's DWORD figures, ported from Wine (dlls/kernel32/heap.c,
//! Copyright the Wine project authors, LGPL-2.1-or-later). Contained here so it can be
//! replaced as a unit; GlobalMemoryStatus (extra.rs) only calls it.

// provenance: wine-port dlls/kernel32/heap.c GlobalMemoryStatus (LGPL-2.1-or-later)
/// MEMORYSTATUS's six DWORD sizes from MEMORYSTATUSEX's (total/avail physical, page file,
/// virtual), as Wine's GlobalMemoryStatus derives them: clamped to MAXDWORD (the total page
/// file to 0xfff7ffff) when `clamp` (version 5+ or Win9x), else truncated; a program without
/// LARGE_ADDRESS_AWARE sees the physical and virtual figures at most MAXLONG; free physical +
/// free page file (a DWORD sum, which wraps) of 2 GB or more cuts the free page file to
/// 2 GB - free physical - 1 (the Photoshop fix); an old binary (OS or subsystem version below
/// 4) sees the page file figures at most MAXLONG.
pub(crate) fn memory_status_dwords(
    ex: [u64; 6],
    clamp: bool,
    laa: bool,
    old_binary: bool,
) -> [u32; 6] {
    const MAXLONG: u32 = 0x7fff_ffff;
    let dw = |v: u64| {
        if clamp {
            v.min(u32::MAX as u64) as u32
        } else {
            v as u32
        }
    };
    let [tp, ap, tpf, apf, tv, av] = ex;
    let (mut tp, mut ap, mut tpf, mut apf, mut tv, mut av) = (
        dw(tp),
        dw(ap),
        if clamp {
            tpf.min(0xfff7_ffff) as u32
        } else {
            tpf as u32
        },
        dw(apf),
        dw(tv),
        dw(av),
    );
    if !laa {
        tp = tp.min(MAXLONG);
        ap = ap.min(MAXLONG);
        tv = tv.min(MAXLONG);
        av = av.min(MAXLONG);
    }
    if ap.wrapping_add(apf) >= 0x8000_0000 {
        apf = (2u32 << 30).wrapping_sub(ap).wrapping_sub(1);
    }
    if old_binary {
        tpf = tpf.min(MAXLONG);
        apf = apf.min(MAXLONG);
    }
    [tp, ap, tpf, apf, tv, av]
}
