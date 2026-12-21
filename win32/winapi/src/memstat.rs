//! THESEUS_MEMSTAT=<secs>: where the memory goes, logged every <secs> seconds (checked at
//! Direct3D 9's Present): each kind of guest mapping with its reserved size, the pages holding
//! anything but zeros and (natively) the pages resident; each heap's reserved and free bytes;
//! the guest memory Direct3D 9 holds for resources; and, on wasm, the module's memory size. With
//! the `host-heap-stats` feature the host's own heap too (live and peak bytes, through the counting
//! allocator below; off by default: it puts two atomic adds on every allocation).

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use runtime::Context;

#[cfg(feature = "host-heap-stats")]
mod counting {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    };

    /// The host's heap: live bytes, the most live at once, and allocations made (counting only).
    pub static HOST_LIVE: AtomicUsize = AtomicUsize::new(0);
    pub static HOST_PEAK: AtomicUsize = AtomicUsize::new(0);
    pub static HOST_ALLOCS: AtomicU64 = AtomicU64::new(0);

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(layout) };
            if !p.is_null() {
                let live = HOST_LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
                HOST_PEAK.fetch_max(live, Relaxed);
                HOST_ALLOCS.fetch_add(1, Relaxed);
            }
            p
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(layout) };
            if !p.is_null() {
                let live = HOST_LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
                HOST_PEAK.fetch_max(live, Relaxed);
                HOST_ALLOCS.fetch_add(1, Relaxed);
            }
            p
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) };
            HOST_LIVE.fetch_sub(layout.size(), Relaxed);
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let p = unsafe { System.realloc(ptr, layout, new_size) };
            if !p.is_null() {
                if new_size >= layout.size() {
                    let live = HOST_LIVE.fetch_add(new_size - layout.size(), Relaxed)
                        + (new_size - layout.size());
                    HOST_PEAK.fetch_max(live, Relaxed);
                } else {
                    HOST_LIVE.fetch_sub(layout.size() - new_size, Relaxed);
                }
            }
            p
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;
}

/// The host heap's live and peak bytes and allocations made (zeros without host-heap-stats).
pub fn host_heap() -> (usize, usize, u64) {
    #[cfg(feature = "host-heap-stats")]
    return (
        counting::HOST_LIVE.load(Relaxed),
        counting::HOST_PEAK.load(Relaxed),
        counting::HOST_ALLOCS.load(Relaxed),
    );
    #[cfg(not(feature = "host-heap-stats"))]
    (0, 0, 0)
}

fn interval() -> Option<u64> {
    static SECS: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *SECS
        .get_or_init(|| host::env_var("THESEUS_MEMSTAT").and_then(|s| s.trim().parse::<u64>().ok()))
}

/// Called once a frame: reports every THESEUS_MEMSTAT seconds.
pub fn tick(ctx: &Context) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Some(secs) = interval() else { return };
    let now = host::host().time_ns();
    let next = NEXT.load(Relaxed);
    if next == 0 {
        NEXT.store(now + secs * 1_000_000_000, Relaxed);
        return;
    }
    if now < next {
        return;
    }
    NEXT.store(now + secs * 1_000_000_000, Relaxed);
    report(ctx);
}

/// The counting unit on wasm (no residency query there), and the fallback natively.
const PAGE_FALLBACK: usize = 4096;

/// The host's page size: mincore's unit (4 KB on x86-64 Linux, 16 KB on Apple silicon macOS and
/// iOS). Natively from sysconf(_SC_PAGESIZE), checked once on first use: it must be a power of
/// two of at least 4 KB (callers mask with `page.wrapping_neg()` and shift by its log2); anything
/// else is logged and 4 KB is used. On wasm 4 KB is just the counting unit.
fn page() -> usize {
    #[cfg(not(target_family = "wasm"))]
    {
        static PAGE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *PAGE.get_or_init(|| {
            // SAFETY: sysconf only reads a system constant.
            let p = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            match usize::try_from(p) {
                Ok(p) if p.is_power_of_two() && p >= PAGE_FALLBACK => p,
                _ => {
                    log::warn!(
                        "memstat: sysconf(_SC_PAGESIZE) = {p}: not a power of two >= 4096; counting 4 KB pages"
                    );
                    PAGE_FALLBACK
                }
            }
        })
    }
    #[cfg(target_family = "wasm")]
    {
        PAGE_FALLBACK
    }
}

fn page_nonzero(p: &[u8]) -> bool {
    let (pre, words, post) = unsafe { p.align_to::<u64>() };
    pre.iter().any(|&b| b != 0) || words.iter().any(|&w| w != 0) || post.iter().any(|&b| b != 0)
}

/// Pages of `bytes` (page-aligned) resident and, of those, holding anything but zeros.
/// Natively residency comes from mincore, and only resident pages are read (a read maps an
/// untouched page); on wasm there's no such query: every page counts as resident.
#[cfg(not(target_family = "wasm"))]
fn pages(bytes: &[u8]) -> (usize, usize) {
    // Host pages: the guest memory's base needn't be page-aligned natively.
    // page() is a power of two, so `page.wrapping_neg()` is the mask `!(page - 1)`.
    let page = page();
    let addr = bytes.as_ptr() as usize;
    if bytes.is_empty() {
        return (0, 0);
    }
    // A slice never wraps the address space; these checks only keep the arithmetic total.
    let Some(last) = addr.checked_add(bytes.len()) else {
        return (0, 0);
    };
    let start = addr & page.wrapping_neg();
    let Some(end) = last.checked_next_multiple_of(page) else {
        return (0, 0);
    };
    let len = end.saturating_sub(start);
    let mut v = vec![0u8; len >> page.trailing_zeros()];
    let r = unsafe { libc::mincore(start as *mut libc::c_void, len, v.as_mut_ptr().cast()) };
    if r != 0 {
        return (0, 0);
    }
    let mut res = 0usize;
    let mut nz = 0usize;
    // Host page i covers [start + i*page, start + (i+1)*page), clipped to the slice.
    let mut lo_host = start;
    for &b in &v {
        let hi_host = lo_host.saturating_add(page);
        if b & 1 != 0 {
            res = res.saturating_add(1);
            let lo = lo_host.max(addr).saturating_sub(addr);
            let hi = hi_host.min(last).saturating_sub(addr);
            if bytes.get(lo..hi).is_some_and(page_nonzero) {
                nz = nz.saturating_add(1);
            }
        }
        lo_host = hi_host;
    }
    (res, nz)
}
#[cfg(target_family = "wasm")]
fn pages(bytes: &[u8]) -> (usize, usize) {
    (
        bytes.len().div_ceil(PAGE_FALLBACK),
        bytes
            .chunks(PAGE_FALLBACK)
            .filter(|p| page_nonzero(p))
            .count(),
    )
}

fn nonzero_pages(bytes: &[u8]) -> usize {
    pages(bytes).1
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / (1 << 20) as f64
}

pub fn report(ctx: &Context) {
    let mem = &ctx.memory.bytes;
    let mappings = crate::hooks::mappings().vec().clone();
    // By kind: (count, reserved, nonzero pages, resident pages).
    let mut kinds: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
    let mut total = (0, 0, 0, 0);
    for m in &mappings {
        let end = (m.addr as usize + m.size as usize).min(mem.len());
        if m.addr as usize >= end {
            continue;
        }
        let bytes = &mem[m.addr as usize..end];
        let (res, nz) = pages(bytes);
        let key: String = m
            .desc
            .chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .collect();
        let e = kinds.entry(key).or_default();
        e.0 += 1;
        e.1 += bytes.len();
        e.2 += nz;
        e.3 += res;
        total.0 += 1;
        total.1 += bytes.len();
        total.2 += nz;
        total.3 += res;
    }
    // Pages outside every mapping (below the guest top).
    let top = (runtime::GUEST_TOP.load(Relaxed) as usize).min(mem.len());
    let mut outside = (0, 0);
    let mut prev = 0usize;
    for m in mappings.iter().chain(std::iter::once(&runtime::Mapping {
        addr: top as u32,
        size: 0,
        ..Default::default()
    })) {
        let a = (m.addr as usize).min(top);
        if a > prev {
            let (res, nz) = pages(&mem[prev..a]);
            outside.0 += nz;
            outside.1 += res;
        }
        prev = prev.max((m.addr as usize + m.size as usize).min(top));
    }
    let resident_all = mem
        .get(..mem.len() & page().wrapping_neg())
        .map_or(0, |m| pages(m).0);
    let mb_pages = |n: usize| mb(n.saturating_mul(page()));
    log::info!(
        "memstat: guest top {:.1} MB; mapped {:.1} MB in {} mappings, nonzero {:.1} MB, resident {:.1} MB (whole guest {:.1} MB); outside mappings nonzero {:.1} MB resident {:.1} MB",
        mb(top),
        mb(total.1),
        total.0,
        mb_pages(total.2),
        mb_pages(total.3),
        mb_pages(resident_all),
        mb_pages(outside.0),
        mb_pages(outside.1),
    );
    for (k, (n, size, nz, res)) in &kinds {
        if *size < 1 << 20 && *nz < 64 {
            continue;
        }
        log::info!(
            "memstat:   {k:<28} x{n:<4} reserved {:8.1} MB  nonzero {:8.1} MB  resident {:8.1} MB",
            mb(*size),
            mb_pages(*nz),
            mb_pages(*res)
        );
    }
    {
        let mut heaps = crate::hooks::heaps();
        heaps.sort_by_key(|h| h.addr);
        for h in heaps {
            let addr = h.addr;
            let (size, free, top) = h.stats;
            if size < 1 << 20 {
                continue;
            }
            let segs = &h.segments;
            let nz: usize = segs
                .iter()
                .map(|(r, _)| r.clone())
                .chain(h.big_ranges.iter().cloned())
                .map(|r| nonzero_pages(&mem[r.start as usize..(r.end as usize).min(mem.len())]))
                .sum();
            let (nbig, big) = h.big_blocks;
            let seglist: Vec<String> = segs
                .iter()
                .map(|(r, free)| {
                    format!(
                        "{:#x}+{:.1}M({:.1}M free)",
                        r.start,
                        mb((r.end - r.start) as usize),
                        mb(*free as usize)
                    )
                })
                .collect();
            log::info!("memstat:     segments {}", seglist.join(" "));

            log::info!(
                "memstat:   heap {addr:#010x} {:<14} {} segments, {nbig} big blocks ({:.1} MB), reserved {:7.1} MB, in use {:7.1} MB, free {:7.1} MB, nonzero {:7.1} MB, top {top:#x}",
                h.desc,
                segs.len(),
                mb(big as usize),
                mb(size as usize),
                mb((size - free) as usize),
                mb(free as usize),
                mb_pages(nz),
            );
        }
    }
    let (pool, ranges) = crate::hooks::heap_pool_stats();
    log::info!(
        "memstat:   heaps' pool of freed big blocks: {:.1} MB in {ranges} ranges",
        mb(pool as usize)
    );
    for line in crate::hooks::d3d9_memstat() {
        log::info!("memstat:   d3d9 {line}");
    }
    #[cfg(target_family = "wasm")]
    {
        let (held, size, hits, misses) = host::fs::cache_stats();
        log::info!(
            "memstat:   file block cache {:.1} of {:.1} MB, {hits} blocks found, {misses} fetched",
            mb(held),
            mb(size)
        );
    }
    let (live, peak, allocs) = host_heap();
    #[cfg(target_family = "wasm")]
    let wasm = format!(
        "; wasm memory {:.1} MB",
        mb(core::arch::wasm32::memory_size::<0>() * 65536)
    );
    #[cfg(not(target_family = "wasm"))]
    let wasm = String::new();
    log::info!(
        "memstat:   host heap live {:.1} MB, peak {:.1} MB, {} allocations{wasm}",
        mb(live),
        mb(peak),
        allocs
    );
}

#[cfg(test)]
#[path = "memstat_tests_page.rs"]
mod tests_page;
