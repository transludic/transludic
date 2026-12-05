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

const PAGE: usize = 4096;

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
    let addr = bytes.as_ptr() as usize;
    let start = addr & !(PAGE - 1);
    let end = (addr + bytes.len() + PAGE - 1) & !(PAGE - 1);
    if bytes.is_empty() {
        return (0, 0);
    }
    let mut v = vec![0u8; (end - start) / PAGE];
    let r = unsafe { libc::mincore(start as *mut libc::c_void, end - start, v.as_mut_ptr()) };
    if r != 0 {
        return (0, 0);
    }
    let mut res = 0;
    let mut nz = 0;
    for (i, &b) in v.iter().enumerate() {
        if b & 1 == 0 {
            continue;
        }
        res += 1;
        let lo = (start + i * PAGE).max(addr) - addr;
        let hi = (start + (i + 1) * PAGE).min(addr + bytes.len()) - addr;
        if page_nonzero(&bytes[lo..hi]) {
            nz += 1;
        }
    }
    (res, nz)
}
#[cfg(target_family = "wasm")]
fn pages(bytes: &[u8]) -> (usize, usize) {
    (
        bytes.len().div_ceil(PAGE),
        bytes.chunks(PAGE).filter(|p| page_nonzero(p)).count(),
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
    let mappings = crate::kernel32::mappings().vec().clone();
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
    let resident_all = pages(&mem[..mem.len() & !(PAGE - 1)]).0;
    log::info!(
        "memstat: guest top {:.1} MB; mapped {:.1} MB in {} mappings, nonzero {:.1} MB, resident {:.1} MB (whole guest {:.1} MB); outside mappings nonzero {:.1} MB resident {:.1} MB",
        mb(top),
        mb(total.1),
        total.0,
        mb(total.2 * PAGE),
        mb(total.3 * PAGE),
        mb(resident_all * PAGE),
        mb(outside.0 * PAGE),
        mb(outside.1 * PAGE),
    );
    for (k, (n, size, nz, res)) in &kinds {
        if *size < 1 << 20 && *nz < 64 {
            continue;
        }
        log::info!(
            "memstat:   {k:<28} x{n:<4} reserved {:8.1} MB  nonzero {:8.1} MB  resident {:8.1} MB",
            mb(*size),
            mb(nz * PAGE),
            mb(res * PAGE)
        );
    }
    {
        let k = crate::kernel32::lock();
        let mut heaps: Vec<(u32, &crate::heap::Heap)> =
            vec![(k.process_heap.addr, &k.process_heap)];
        heaps.extend(k.heaps.iter().map(|(a, h)| (*a, h)));
        heaps.sort_by_key(|h| h.0);
        for (addr, h) in heaps {
            let (size, free, top) = h.stats();
            if size < 1 << 20 {
                continue;
            }
            let segs = h.segments();
            let nz: usize = segs
                .iter()
                .map(|(r, _)| r.clone())
                .chain(h.big_ranges())
                .map(|r| nonzero_pages(&mem[r.start as usize..(r.end as usize).min(mem.len())]))
                .sum();
            let (nbig, big) = h.big_blocks();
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
                h.desc(),
                segs.len(),
                mb(big as usize),
                mb(size as usize),
                mb((size - free) as usize),
                mb(free as usize),
                mb(nz * PAGE),
            );
        }
    }
    let (pool, ranges) = crate::heap::pool_stats();
    log::info!(
        "memstat:   heaps' pool of freed big blocks: {:.1} MB in {ranges} ranges",
        mb(pool as usize)
    );
    for line in crate::d3d9::memstat() {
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
