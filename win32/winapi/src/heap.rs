//! Heap memory allocator. Used for win32 API HeapCreate() etc. implementation
//! and also for win32-visible allocations created by other calls (like in
//! DirectDraw).

use std::cell::RefCell;

use runtime::Memory;

mod lfh;
mod nodes;
mod owner;
#[cfg(test)]
mod release_tests;
#[cfg(test)]
mod tests_large_zero;
#[cfg(test)]
mod tests_large_zero_review;
#[cfg(test)]
mod tests_perf_fix1_release;
mod walk;

pub use owner::Heap;
pub(crate) use owner::{Guard, by_handle};

use nodes::{FreeNode, Nodes};

/// A heap: blocks carved from segments of guest memory. It starts with one segment and, when
/// a block doesn't fit, maps another (at least `grow` bytes) wherever the guest memory has
/// room, so its reservation follows what the program uses rather than a guess made up front
/// (the guest memory's size, runtime GUEST_SIZE, must cover every heap's reservation).
#[derive(Default)]
pub struct Core {
    /// The first segment's address, which is also the heap's handle.
    pub addr: u32,
    desc: String,
    grow: u32,
    segments: RefCell<Vec<std::ops::Range<u32>>>,
    freelist: RefCell<FreeList>,
    /// Blocks of at least BIG bytes (growable heaps only), each in a range of its own, by the
    /// block's address: freed, the range goes to POOL rather than to this heap's free list.
    big: RefCell<std::collections::BTreeMap<u32, std::ops::Range<u32>>>,
    /// True while `big` is non-empty (lets regular alloc/free skip borrowing `big`).
    has_big: std::cell::Cell<bool>,
    /// The live blocks allocated with HEAP_ADD_USER_INFO (`alloc_padded`): each is PADDING bytes
    /// longer than its size, which `size` leaves out.
    padded: RefCell<std::collections::BTreeSet<u32>>,
    /// True while `padded` is non-empty (lets regular free/size skip borrowing `padded`).
    has_padded: std::cell::Cell<bool>,
    /// HeapCreate's growable heaps (`Core::created`): the size of the next segment, which
    /// doubles with each one up to WINE_MAX_GROW (Wine's subheap schedule); None for the others,
    /// whose segments are at least `grow`.
    next_grow: Option<std::cell::Cell<u32>>,
    /// HeapCreate's heaps: each grown segment is a reservation of its own that VirtualQuery
    /// reports with this protection (kernel32::vprot), as Wine's subheaps are.
    segment_prot: Option<u32>,
    /// The alignment of the blocks, as the free list has it too.
    rounding: Rounding,
    /// HeapCreate with a maximum size: the heap isn't HEAP_GROWABLE (Windows refuses what
    /// doesn't fit, and large blocks).
    fixed: bool,
    /// HeapCreate's HEAP_NO_SERIALIZE: HeapSetInformation can't turn the LFH on.
    no_serialize: bool,
    /// Stands in for a heap whose lists a panic may have left half written (`refused`).
    refused: bool,
    /// Windows 2000/XP (NT 5.x): the LFH serves nothing until HeapSetInformation sets
    /// HeapCompatibilityInformation 2 (Vista and later: on by allocation pattern).
    lfh_opt_in: bool,
    /// HeapCompatibilityInformation (HeapQueryInformation): 0, or 2 once the LFH is on.
    compat: std::cell::Cell<u32>,
    /// The low-fragmentation front end of a growable HeapCreate heap (heap/lfh.rs); None for
    /// the others.
    lfh: Option<RefCell<lfh::Lfh>>,
}

/// A HeapCreate heap's first subheap size when it grows, and the most it grows by at once.
// Wine: dlls/ntdll/heap.c HEAP_INITIAL_GROW_SIZE, HEAP_MAX_GROW_SIZE, find_free_block
// (grow_size doubles after each subheap; on failure it halves while above 4 MB)
const WINE_INITIAL_GROW: u32 = 0x10_0000;
const WINE_MAX_GROW: u32 = 0xfd_0000;

/// HEAP_ADD_USER_INFO's padding past a block's size: 2 * sizeof(void *), zero, where Windows keeps
/// the block's user info (Wine kernel32 tests heap.c 3113-3129).
pub const PADDING: u32 = 8;

/// Blocks this large get a range of guest memory of their own, which goes back to POOL when
/// they're freed, as Windows' heaps hand large blocks to VirtualAlloc and release them with
/// VirtualFree. Programs take large buffers while they load and free them again: Hitman: Blood
/// Money's CRT heap took blocks of 34.5, 66.5, 52 and 92 MB loading the front end and M00 (the
/// scene archives and what they unpack to) and freed them, while the process heap grew 128 MB
/// elsewhere for textures. Left on the CRT heap's free list, that memory served only the CRT
/// heap's small blocks: other heaps mapped fresh memory, and on wasm every page touched once
/// stays in the process for good.
///
/// Windows does this past ~512 KB, but here only past 32 MB: with 1 MB (and with 16 MB), Blood
/// Money drew M00's world black once the training dialog was closed (the post-processing
/// chain's output, already wrong behind the dialog). What breaks it is a 16.4 MB block of the
/// CRT heap, allocated right after the 92 MB one is freed and never freed, being outside the
/// heap's free list: not its address (fresh range, start or end of a pooled one, 8, 16 or
/// 2056 bytes into a page), not its contents (cleared, or the old buffer's) and not stale
/// reads of the freed blocks (poisoned on free: no change). Not explained.
const BIG: u32 = 32 << 20;

/// Freed ranges of big blocks, sorted by address and coalesced: they serve any heap's next big
/// block or segment. They stay mapped, so nothing but a heap is placed there: heap memory needn't
/// be zero, but VirtualAlloc's and the images' must be (runtime Mappings::never_mapped_from).
static POOL: std::sync::Mutex<Vec<std::ops::Range<u32>>> = std::sync::Mutex::new(Vec::new());

/// The start of a range of `size` bytes (a multiple of the page size) taken from POOL: the lowest
/// address of the smallest free range that fits, if any does. It is cleared: the memory a
/// Windows heap gets for a big block or a segment comes from VirtualAlloc, zeroed, and programs
/// count on it (Blood Money drew its world black on a reused load buffer's leftovers). The pages
/// were touched before, so clearing them costs no memory.
fn pool_take(size: u32, mem: &mut Memory) -> Option<u32> {
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::MAPPINGS_POOL_VPROT, "heap::POOL");
    let mut pool = POOL.lock().unwrap();
    let (i, _) = pool
        .iter()
        .enumerate()
        .filter(|(_, r)| r.end - r.start >= size)
        .min_by_key(|(_, r)| r.end - r.start)?;
    let addr = pool[i].start;
    pool[i].start += size;
    if pool[i].is_empty() {
        pool.remove(i);
    }
    drop(pool);
    drop(_audit);
    // (The pool's ranges are heap memory, so guest memory: one that isn't is a pool bug, and
    // the range is dropped rather than handed out.)
    if !crate::guest::fill(mem, addr, size as usize, 0) {
        log::error!("heap pool: range {addr:#x}+{size:#x} isn't guest memory");
        return None;
    }
    Some(addr)
}

/// Map `size` bytes of heap memory: their address, and up to where they may hold what was there
/// before (0: nowhere). That is the end of the highest mapping made so far: a released range lies
/// below it, but memory never used can too.
fn map_segment(mappings: &mut runtime::Mappings, desc: String, size: u32) -> (u32, u32) {
    let used_to = mappings.never_mapped_from();
    let addr = mappings.alloc_heap(desc, size);
    (addr, if used_to > addr { used_to } else { 0 })
}

/// Give `range` back to POOL, merging it with its neighbours.
fn pool_give(range: std::ops::Range<u32>) {
    if range.is_empty() {
        return;
    }
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::MAPPINGS_POOL_VPROT, "heap::POOL");
    let mut pool = POOL.lock().unwrap();
    let i = pool.partition_point(|r| r.start < range.start);
    pool.insert(i, range);
    if i + 1 < pool.len() && pool[i].end == pool[i + 1].start {
        pool[i].end = pool[i + 1].end;
        pool.remove(i + 1);
    }
    if i > 0 && pool[i - 1].end == pool[i].start {
        pool[i - 1].end = pool[i].end;
        pool.remove(i);
    }
}

/// POOL's free bytes and ranges (THESEUS_MEMSTAT).
pub fn pool_stats() -> (u32, usize) {
    let pool = POOL.lock().unwrap();
    (pool.iter().map(|r| r.end - r.start).sum(), pool.len())
}

/// Result of validating a block. A regular segment block carries the
/// header already read by the validator. Other blocks have their own
/// allocation records (the big-block map or an LFH group).
enum LiveBlock {
    Regular { header: u32, segment: usize },
    Other,
}

impl Core {
    /// A heap of one fixed range (no growth).
    pub fn new(addr: u32, size: u32) -> Self {
        Core {
            addr,
            desc: String::new(),
            grow: 0,
            // The segment list: a Vec of ranges, one so far (more are pushed as the heap grows).
            #[allow(clippy::single_range_in_vec_init)]
            segments: RefCell::new(vec![addr..addr.wrapping_add(size)]),
            freelist: RefCell::new(FreeList::new(addr, size)),
            big: Default::default(),
            has_big: Default::default(),
            padded: Default::default(),
            has_padded: Default::default(),
            next_grow: None,
            segment_prot: None,
            rounding: Rounding::default(),
            fixed: false,
            no_serialize: false,
            refused: false,
            lfh_opt_in: false,
            compat: Default::default(),
            lfh: None,
        }
    }

    /// A heap mapped as `desc` with a first segment of `size` bytes, which grows by segments of
    /// at least `grow` bytes.
    pub fn create(desc: &str, size: u32, grow: u32) -> Self {
        let size = runtime::round_to_page(size.max(0x1000));
        let (addr, used_to) = map_segment(&mut crate::kernel32::mappings(), desc.into(), size);
        let heap = Core::at(desc, addr, size, grow);
        heap.freelist.borrow_mut().last_segment_used_to(used_to);
        heap
    }

    /// A heap named `desc` over the `size` bytes already mapped at `addr` (HeapCreate's 64 KiB
    /// aligned reservation), growing by segments of at least `grow` bytes.
    pub fn at(desc: &str, addr: u32, size: u32, grow: u32) -> Self {
        Core {
            grow,
            desc: desc.into(),
            ..Core::new(addr, size)
        }
    }

    /// HeapCreate's heap over the `size` bytes mapped at `addr`: its blocks start `header`
    /// bytes in (where Windows keeps the heap's own structure), and a `growable` one grows by
    /// Wine's schedule of segments, each a reservation VirtualQuery reports with `prot`. One
    /// that isn't growable never grows (HeapCreate with a maximum size).
    pub fn created(
        desc: &str,
        addr: u32,
        size: u32,
        header: u32,
        growable: bool,
        prot: u32,
    ) -> Self {
        let header = header.min(size);
        Core {
            desc: desc.into(),
            grow: if growable { WINE_INITIAL_GROW } else { 0 },
            next_grow: growable.then(|| std::cell::Cell::new(WINE_INITIAL_GROW)),
            segment_prot: Some(prot),
            fixed: !growable,
            freelist: RefCell::new(FreeList::new(
                addr.wrapping_add(header),
                size.saturating_sub(header),
            )),
            ..Core::new(addr, size)
        }
    }

    /// The heap as the program that makes it needs it: its blocks at multiples of
    /// MEMORY_ALLOCATION_ALIGNMENT, 8 for a 32-bit program and 16 for a 64-bit one (`long_mode`).
    /// Only for a heap that has given out no block; heaps of winapi's own need no call.
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    pub fn for_program(mut self, long_mode: bool) -> Self {
        #[cfg(feature = "x64")]
        if long_mode {
            let rounding = Rounding { mask: 15 };
            let end = self.segments.borrow().first().map_or(0, |r| r.end);
            let list = self.freelist.get_mut();
            let used_to = list.segs.first().map_or(0, |s| s.used_to);
            let base = list.base;
            *list = FreeList::rounded(base, end.saturating_sub(base), rounding);
            list.last_segment_used_to(used_to);
            self.rounding = rounding;
        }
        #[cfg(not(feature = "x64"))]
        let _ = long_mode;
        self
    }

    /// The bytes HEAP_ZERO_MEMORY clears in a block of `bytes` (Rounding::zeroed_size).
    pub fn zeroed_size(&self, bytes: u32) -> u32 {
        self.rounding.zeroed_size(bytes)
    }

    /// Whether `bytes` is more than a heap of fixed size gives in one block: a request for a
    /// large block, which only a growable heap can make (and which no block grows into where
    /// it is). The limits are Wine's largest fixed-heap blocks, recorded in both widths
    /// (deusex-web tools/wineprobe/kernel32_heap_large_zero.c).
    pub fn is_large_request(&self, bytes: u32) -> bool {
        let largest = if self.rounding.align() > ALIGN {
            0xf_efd8
        } else {
            0x7_efe8
        };
        bytes > largest
    }

    /// What takes the place of the heap `desc` at `addr` after a panic under its lock
    /// (owner.rs, `Shell::refuse`): a heap with no memory that never grows, so it gives no block
    /// and no address is one of its blocks.
    fn refused(addr: u32, desc: &str) -> Self {
        Core {
            addr,
            desc: format!("{desc}, refused after a panic"),
            refused: true,
            ..Core::default()
        }
    }

    /// Whether this heap was damaged by a panic and refuses every call (`refused`).
    pub fn is_refused(&self) -> bool {
        self.refused
    }

    /// Whether the heap is HEAP_GROWABLE as Windows has it: all but HeapCreate's heaps with a
    /// maximum size (`created`).
    pub fn growable(&self) -> bool {
        !self.fixed
    }

    /// Whether the heap was created with HEAP_NO_SERIALIZE.
    pub fn no_serialize(&self) -> bool {
        self.no_serialize
    }

    /// Whether the heap currently has any live `HEAP_ADD_USER_INFO` (`alloc_padded`) blocks.
    #[inline(always)]
    pub(crate) fn has_padded(&self) -> bool {
        self.has_padded.get()
    }

    /// Whether `addr` was allocated with HEAP_ADD_USER_INFO (`alloc_padded`).
    pub fn is_padded(&self, addr: u32) -> bool {
        self.has_padded.get() && self.padded.borrow().contains(&addr)
    }

    pub fn alloc(&self, mem: &mut Memory, size: u32) -> u32 {
        self.try_alloc(mem, size).unwrap_or_else(|| {
            panic!(
                "heap {:#x} ({}) out of memory for {size:#x} bytes",
                self.addr, self.desc
            )
        })
    }

    /// `try_alloc` for HEAP_ADD_USER_INFO: a block of `size` bytes followed by PADDING zero bytes
    /// that stay inside it (a program writing its user info there doesn't reach the next block's
    /// header); `size` still reports `size`.
    pub fn alloc_padded(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        let addr = self.try_alloc(mem, size.checked_add(PADDING)?)?;
        // The header's slack can't hold the padding: the header keeps the padded size, and
        // `padded` takes PADDING off it.
        if !crate::guest::fill(mem, addr.wrapping_add(size), PADDING as usize, 0) {
            self.free(mem, addr);
            return None;
        }
        self.padded.borrow_mut().insert(addr);
        self.has_padded.set(true);
        Some(addr)
    }

    /// `alloc`, or None when the heap is full and can't grow (malloc's NULL): from an LFH group
    /// when the LFH serves the size (heap/lfh.rs), otherwise from the free list.
    pub fn try_alloc(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        // lfh_count sets compatibility 2 when it enables the first bin.
        if self.compat.get() == 2
            && let Some(addr) = self.lfh_alloc(mem, size)
        {
            return Some(addr);
        }
        let addr = self.backend_alloc(mem, size)?;
        self.lfh_count(size, true);
        Some(addr)
    }

    /// A block from the free list (growing the heap if need be), or a big block.
    #[inline]
    fn backend_alloc(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        if self.grow != 0 && size >= BIG {
            return self.alloc_big(mem, size);
        }
        if let Some(addr) = self.freelist.borrow_mut().alloc_fast(mem, size) {
            return Some(addr);
        }
        self.backend_alloc_slow(mem, size)
    }

    #[cold]
    #[inline(never)]
    fn backend_alloc_slow(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        let (addr, drained) = self.freelist.borrow_mut().alloc_slow(mem, size, false);
        if drained {
            self.release_empty_segments();
        }
        if addr.is_some() {
            return addr;
        }
        if self.grow == 0 {
            return None;
        }
        self.grow_segment(mem, size)
    }

    #[cold]
    fn grow_segment(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        // A segment holding the block with its header and alignment, whatever the free list's
        // leftovers: blocks don't span segments unless they happen to be adjacent.
        let room = (self.rounding.align() << 1).wrapping_add(4);
        let large_room = room.wrapping_add(self.rounding.large_align() << 1);
        let need = size.checked_add(if comes_zeroed(size) { large_room } else { room })?;
        let grow = self.next_grow.as_ref().map_or(self.grow, |g| g.get());
        let mut seg = runtime::round_to_page(need.max(grow));
        let (addr, used_to) = if let Some(addr) = pool_take(seg, mem) {
            (addr, 0)
        } else {
            let mut mappings = crate::kernel32::mappings();
            // Wine's schedule halves the next size while it is over 4 MB and past the block's.
            while !mappings.has_room(seg) {
                match &self.next_grow {
                    Some(g) if g.get() > need && g.get() > 4 << 20 => {
                        g.set(g.get() >> 1);
                        seg = runtime::round_to_page(need.max(g.get()));
                    }
                    _ => {
                        log::warn!(
                            "heap {:#x} ({}): no guest memory left for a {} KB segment",
                            self.addr,
                            self.desc,
                            seg >> 10
                        );
                        return None;
                    }
                }
            }
            map_segment(&mut mappings, self.desc.clone(), seg)
        };
        if let Some(g) = &self.next_grow {
            g.set(g.get().saturating_mul(2).min(WINE_MAX_GROW));
        }
        log::info!(
            "heap {:#x} ({}): grew by {} KB at {addr:#x}",
            self.addr,
            self.desc,
            seg >> 10
        );
        if let Some(prot) = self.segment_prot {
            crate::kernel32::vprot::reserved_heap(addr, seg, prot);
        } else {
            crate::faked::faked!(
                "kernel32",
                "heap growth: a new segment isn't a VirtualAlloc allocation to VirtualQuery (untracked: committed read/write/execute)"
            );
        }
        self.segments
            .borrow_mut()
            .push(addr..addr.wrapping_add(seg));
        let mut freelist = self.freelist.borrow_mut();
        freelist.add_segment(mem, addr, seg);
        freelist.last_segment_used_to(used_to);
        // (The list was searched before: the block comes from the new segment.)
        freelist
            .alloc_fast(mem, size)
            .or_else(|| freelist.alloc_slow(mem, size, true).0)
    }

    /// A block of BIG bytes or more in a range of its own: from POOL if a freed range fits,
    /// otherwise newly mapped. Laid out as the free list's blocks are (the header, then the
    /// aligned data), so that size() and shrink() read it the same way.
    fn alloc_big(&self, mem: &mut Memory, requested: u32) -> Option<u32> {
        let block = self.rounding.round_up(requested)?;
        // (Rounded up with a checked add: round_to_page wrapped a request near 4 GB to a 0-byte
        // range, handed out as a block.)
        // The data at start + large_align (its header just before), as a large block's.
        let header_at = self.rounding.large_header_at();
        let range_size = block.checked_add(header_at)?.checked_add(0xfff)? & !0xfff;
        let start = match pool_take(range_size, mem) {
            Some(addr) => addr,
            None => {
                let mut mappings = crate::kernel32::mappings();
                if !mappings.has_room(range_size) {
                    log::warn!(
                        "heap {:#x} ({}): no guest memory left for a {} KB block",
                        self.addr,
                        self.desc,
                        range_size >> 10
                    );
                    return None;
                }
                let desc = format!("{} big block", self.desc);
                let (addr, used_to) = map_segment(&mut mappings, desc, range_size);
                let used = used_to.saturating_sub(addr).min(range_size);
                if used > 0 && !crate::guest::fill(mem, addr, used as usize, 0) {
                    log::error!("heap: range {addr:#x}+{range_size:#x} isn't guest memory");
                    return None;
                }
                log::info!(
                    "heap {:#x} ({}): a {} KB block mapped at {addr:#x} (pool: {} KB free)",
                    self.addr,
                    self.desc,
                    range_size >> 10,
                    pool_stats().0 >> 10
                );
                addr
            }
        };
        runtime::note_guest_top(start + range_size);
        if let Some(prot) = self.segment_prot {
            crate::interp::note_protection(start, range_size, prot);
            if prot != 0x04 {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "HeapCreate(HEAP_CREATE_ENABLE_EXECUTE): VirtualQuery reports a block of 32 MB or more as PAGE_READWRITE"
                );
            }
        }
        let header = start.wrapping_add(header_at);
        mem.write::<u32>(header, block | (block - 4 - requested));
        self.big.borrow_mut().insert(
            header.wrapping_add(4),
            start..start.wrapping_add(range_size),
        );
        self.has_big.set(true);
        Some(header.wrapping_add(4))
    }

    /// Whether `addr` can be a block of this heap: a big block's address, or one whose header
    /// (the 4 bytes before it) is in a segment. Checked before a block's header is trusted.
    pub fn owns(&self, addr: u32) -> bool {
        (self.has_big.get() && self.big.borrow().contains_key(&addr)) || self.in_segment(addr)
    }

    fn in_segment(&self, addr: u32) -> bool {
        addr >= 4
            && self
                .segments
                .borrow()
                .iter()
                .any(|r| r.contains(&addr.wrapping_sub(4)))
    }

    /// Whether `addr` is a block of this heap that is allocated now: owned (`owns`), and neither
    /// waiting in a bin nor inside a free range (a freed block's address, issue 1409).
    pub fn is_live(&self, mem: &Memory, addr: u32) -> bool {
        self.live_block(mem, addr).is_some()
    }

    fn live_block(&self, mem: &Memory, addr: u32) -> Option<LiveBlock> {
        if addr & (ALIGN - 1) != 0 || addr < 4 {
            return None;
        }
        if self.has_big.get() && self.big.borrow().contains_key(&addr) {
            return Some(LiveBlock::Other);
        }
        if let Some(live) = self.lfh_is_live(addr) {
            return live.then_some(LiveBlock::Other);
        }
        let at = addr.wrapping_sub(4);
        let f = self.freelist.borrow();
        let (segment, seg_end) = f.live_regular_start(at)?;
        let header = mem.read::<u32>(at);
        if header & BINNED != 0 {
            return None;
        }
        let size = self.rounding.block_size(header);
        if size < ALIGN || at.checked_add(size).is_none_or(|end| end > seg_end) {
            return None;
        }
        Some(LiveBlock::Regular { header, segment })
    }

    /// Whether `addr` is in one of the LFH's groups (tests).
    #[cfg(test)]
    pub fn is_lfh(&self, addr: u32) -> bool {
        self.lfh_is_live(addr).is_some()
    }

    /// Whether the block at `addr` is a large block (Wine's: a region of its own): a big block,
    /// or one the free list placed as a large block (LARGE_BLOCK).
    pub fn is_large(&self, addr: u32) -> bool {
        self.big.borrow().contains_key(&addr)
            || self.freelist.borrow().large.contains(&addr.wrapping_sub(4))
    }

    /// The size the block at `addr` was allocated with.
    #[allow(unused)]
    pub fn size(&self, mem: &mut Memory, addr: u32) -> u32 {
        self.size_and_padded(mem, addr).0
    }

    /// The size the block at `addr` was allocated with, and whether it was allocated with
    /// HEAP_ADD_USER_INFO (`alloc_padded`), sharing the single padding lookup.
    pub fn size_and_padded(&self, mem: &mut Memory, addr: u32) -> (u32, bool) {
        let pad = self.padding(addr);
        if let Some(size) = self.lfh_size(addr) {
            return (size.saturating_sub(pad), pad != 0);
        }
        let header = mem.read::<u32>(addr.wrapping_sub(4)) & !BINNED;
        let size = self
            .rounding
            .block_size(header)
            .saturating_sub(4)
            .saturating_sub(self.rounding.spare(header));
        (size.saturating_sub(pad), pad != 0)
    }

    /// The bytes past its size the block at `addr` keeps: PADDING if it was allocated with
    /// HEAP_ADD_USER_INFO (`alloc_padded`), else 0.
    fn padding(&self, addr: u32) -> u32 {
        if self.has_padded.get() && self.padded.borrow().contains(&addr) {
            PADDING
        } else {
            0
        }
    }

    /// Bytes reserved (all segments), free (the free list and the bins), and the end of the
    /// highest block handed out (THESEUS_MEMSTAT, memstat.rs).
    pub fn stats(&self) -> (u32, u32, u32) {
        let f = self.freelist.borrow();
        let binned = f.bins.iter().enumerate().map(|(i, v)| {
            (i as u32)
                .saturating_mul(ALIGN)
                .saturating_mul(v.len() as u32)
        });
        let free = f
            .nodes
            .iter()
            .map(|n| n.size)
            .chain(binned)
            .fold(0u32, u32::saturating_add);
        (f.size + self.big_blocks().1, free, f.top)
    }

    /// Big blocks: how many, and the bytes of their ranges (THESEUS_MEMSTAT).
    pub fn big_blocks(&self) -> (usize, u32) {
        let big = self.big.borrow();
        (big.len(), big.values().map(|r| r.end - r.start).sum())
    }

    /// The ranges of the heap's big blocks (THESEUS_MEMSTAT).
    pub fn big_ranges(&self) -> Vec<std::ops::Range<u32>> {
        self.big.borrow().values().cloned().collect()
    }

    /// Tests: how many separate free ranges the free list holds (binned blocks not counted).
    #[cfg(test)]
    pub(crate) fn free_range_count(&self) -> usize {
        self.freelist.borrow().nodes.len()
    }

    /// The heap's segments with the bytes free in each (THESEUS_MEMSTAT; bins not counted).
    pub fn segments(&self) -> Vec<(std::ops::Range<u32>, u32)> {
        let f = self.freelist.borrow();
        self.segments
            .borrow()
            .iter()
            .map(|r| {
                let free = f
                    .nodes
                    .iter()
                    .filter(|n| r.contains(&n.addr))
                    .map(|n| n.size)
                    .sum();
                (r.clone(), free)
            })
            .collect()
    }

    /// The bytes of the live blocks, each its size as HeapSize reports it (HeapSummary's
    /// cbAllocated), and the bytes of the heap's memory (its segments and big blocks' ranges).
    /// Walks the blocks: each segment holds free list nodes, binned blocks and live blocks back
    /// to back from its first header on, each starting with its size header (adjacent
    /// segments don't share blocks: each starts with its alignment gap).
    pub fn summary(&self, mem: &mut Memory) -> (u64, u64) {
        let merged = self.segments.borrow().clone();
        let mut total: u64 = merged
            .iter()
            .map(|r| u64::from(r.end.saturating_sub(r.start)))
            .fold(0, u64::saturating_add);
        let free: std::collections::HashMap<u32, u32> = self
            .freelist
            .borrow()
            .nodes
            .iter()
            .map(|n| (n.addr, n.size))
            .collect();
        let mut live = Vec::new();
        for r in &merged {
            // The first header: as FreeList::rounded / add_segment place it, past HeapCreate's
            // header in the first segment.
            let mut at = if r.contains(&self.freelist.borrow().first) {
                self.freelist.borrow().first
            } else {
                self.rounding.first_header(r.start)
            };
            while u64::from(at).saturating_add(self.rounding.align().into()) <= u64::from(r.end) {
                let step = if let Some(&size) = free.get(&at) {
                    size
                } else {
                    let header = mem.read::<u32>(at);
                    let size = self.rounding.block_size(header) & !BINNED;
                    if size < ALIGN {
                        log::error!("heap {:#x}: no block header at {at:#x}", self.addr);
                        break;
                    }
                    if header & BINNED == 0 {
                        live.push(at.wrapping_add(4));
                    }
                    size
                };
                if step == 0 {
                    log::error!("heap {:#x}: a 0-byte free block at {at:#x}", self.addr);
                    break;
                }
                at = at.saturating_add(step);
            }
        }
        live.extend(self.big.borrow().keys().copied());
        total = total.saturating_add(
            self.big
                .borrow()
                .values()
                .map(|r| u64::from(r.end.saturating_sub(r.start)))
                .fold(0, u64::saturating_add),
        );
        // An LFH group is one block of the free list's: its live blocks are what it holds.
        let live = self.lfh_expand_live(live);
        let allocated = live
            .into_iter()
            .map(|addr| u64::from(self.size(mem, addr)))
            .fold(0, u64::saturating_add);
        (allocated, total)
    }

    /// What the heap was created as (for diagnostics).
    pub fn desc(&self) -> &str {
        &self.desc
    }

    /// Shrink the block at `addr` to `size` bytes where it is (HeapReAlloc's
    /// HEAP_REALLOC_IN_PLACE_ONLY, msvcrt's _expand): `size` must not exceed the block's
    /// current size. The header is rewritten so `size()` reports the new size, and the
    /// whole units of the alignment no longer needed go back to the free list.
    pub fn shrink(&self, mem: &mut Memory, addr: u32, size: u32) {
        // A HEAP_ADD_USER_INFO block keeps its padding past the new size.
        let size = size.saturating_add(self.padding(addr));
        // An LFH block keeps its slot (Wine: heap_resize_block, a block of the same bin).
        if self.lfh_resize(addr, size).is_some() {
            return;
        }
        let at = addr - 4;
        let old_block = self.rounding.block_size(mem.read::<u32>(at)) & !BINNED;
        let new_block = self.rounding.round_up(size).unwrap_or(u32::MAX);
        assert!(
            new_block <= old_block,
            "shrink to {size:#x} grows the block"
        );
        mem.write::<u32>(at, new_block | (new_block - 4 - size));
        if let Some(range) = self.big.borrow_mut().get_mut(&addr) {
            // A big block's whole pages past its new end go back to POOL.
            let end = runtime::round_to_page(at + new_block);
            pool_give(end..range.end);
            range.end = end;
            return;
        }
        if new_block < old_block {
            let tail = at.wrapping_add(new_block);
            let tail_size = old_block.wrapping_sub(new_block);
            mem.write::<u32>(tail, tail_size);
            let trimmed = self.freelist.borrow_mut().free_tail(mem, tail, tail_size);
            if trimmed {
                self.release_empty_segments();
            }
        }
    }

    /// Grow the block at `addr` to `size` bytes where it is (HeapReAlloc's
    /// HEAP_REALLOC_IN_PLACE_ONLY): within its own units, or into the free space right after
    /// it (FreeList::grow_in_place). False, the block untouched, when it can't; a big block
    /// (BIG) never grows. The new bytes are left as they were.
    pub fn grow_in_place(&self, mem: &mut Memory, addr: u32, size: u32) -> bool {
        if self.big.borrow().contains_key(&addr) {
            return false;
        }
        let at = addr.wrapping_sub(4);
        let header = mem.read::<u32>(at);
        if header & BINNED != 0 {
            return false; // (a freed block: callers check is_live first)
        }
        let old_block = self.rounding.block_size(header);
        // A HEAP_ADD_USER_INFO block keeps its padding past the new size.
        let Some(size) = size.checked_add(self.padding(addr)) else {
            return false;
        };
        // An LFH block grows only within its slot (Wine: heap_resize_in_place, the same bin).
        if let Some(grown) = self.lfh_resize(addr, size) {
            return grown;
        }
        let Some(new_block) = self.rounding.round_up(size) else {
            return false;
        };
        if new_block > old_block
            && !self
                .freelist
                .borrow_mut()
                .grow_in_place(mem, at, old_block, new_block)
        {
            return false;
        }
        // (new_block >= size + 4 by its rounding above.)
        mem.write::<u32>(at, new_block | new_block.wrapping_sub(4).wrapping_sub(size));
        true
    }

    /// HeapFree validates before freeing, with no guest code in between.
    /// Retain the classification locally so a regular block needn't repeat
    /// the ownership, LFH and header checks.
    pub(crate) fn free_live(&self, mem: &mut Memory, addr: u32) -> bool {
        if addr & (ALIGN - 1) != 0 || addr < 4 {
            return false;
        }
        if self.has_big.get() && self.big.borrow().contains_key(&addr) {
            self.free(mem, addr);
            return true;
        }
        if let Some(live) = self.lfh_is_live(addr) {
            if live {
                self.free(mem, addr);
            }
            return live;
        }
        let at = addr.wrapping_sub(4);
        let (header, segment, release_check) = {
            let mut f = self.freelist.borrow_mut();
            let Some((segment, seg_end)) = f.live_regular_start(at) else {
                return false;
            };
            let header = mem.read::<u32>(at);
            if header & BINNED != 0 {
                return false;
            }
            let size = self.rounding.block_size(header);
            if size < ALIGN || at.checked_add(size).is_none_or(|end| end > seg_end) {
                return false;
            }
            if self.has_padded.get() {
                let mut padded = self.padded.borrow_mut();
                padded.remove(&addr);
                if padded.is_empty() {
                    self.has_padded.set(false);
                }
            }
            let can_release = self.segment_prot.is_some() && segment != 0 && f.segs.len() > 1;
            let large = can_release && !f.large.is_empty() && f.large.contains(&at);
            let freed = f.free_header_checked(mem, at, size);
            let release_check = match freed {
                Freed::Trimmed if self.segment_prot.is_some() && f.segs.len() > 1 => {
                    Some((false, Freed::Trimmed))
                }
                Freed::Range(node) if can_release => Some((large, Freed::Range(node))),
                _ => None,
            };
            (header, segment, release_check)
        };
        if self.lfh.is_some() {
            let size = self.rounding.requested(header);
            self.lfh_count(size, false);
        }
        if let Some((large, freed)) = release_check {
            self.finish_segment_release(Some(segment), at, large, freed);
        }
        true
    }

    pub fn free(&self, mem: &mut Memory, addr: u32) {
        if self.has_padded.get() {
            let mut padded = self.padded.borrow_mut();
            padded.remove(&addr);
            if padded.is_empty() {
                self.has_padded.set(false);
            }
        }
        if self.lfh_free(mem, addr) {
            return;
        }
        if self.has_big.get() {
            let mut big = self.big.borrow_mut();
            if let Some(range) = big.remove(&addr) {
                if big.is_empty() {
                    self.has_big.set(false);
                }
                drop(big);
                pool_give(range);
                return;
            }
        }
        if addr & (ALIGN - 1) != 0 || addr < 4 {
            log::error!("free of addr not on heap");
            return;
        }
        let at = addr.wrapping_sub(4);
        if self.freelist.borrow().live_regular_start(at).is_none() {
            // (A refused heap said so once, when it was damaged.)
            if !self.refused {
                log::error!("free of addr not on heap");
            }
            return;
        }
        let header = mem.read(at);
        self.free_regular(mem, addr, header, None);
    }

    fn free_regular(&self, mem: &mut Memory, addr: u32, header: u32, segment: Option<usize>) {
        if header & BINNED == 0 {
            // (The size it was allocated with: Wine counts a bin's frees by its block size.)
            let size = self.rounding.requested(header);
            self.lfh_count(size, false);
        }
        self.backend_free(mem, addr, header, segment);
    }

    /// Free a block of the free list's, and give back the grown segment it was the last block
    /// of. `segment`: the segment of the block's header, from `live_block` just before (with
    /// nothing done to the free list since), or None for a block that wasn't checked.
    fn backend_free(&self, mem: &mut Memory, addr: u32, header: u32, segment: Option<usize>) {
        let at = addr.wrapping_sub(4);
        // The first segment owns the heap itself. A heap which has never
        // grown cannot give a segment back, regardless of the block size.
        let has_grown = self.segment_prot.is_some() && self.segments.borrow().len() > 1;
        let can_release = has_grown && segment != Some(0);
        let (large, freed) = {
            let mut f = self.freelist.borrow_mut();
            let large = can_release && !f.large.is_empty() && f.large.contains(&at);
            let freed = f.free_header(mem, at, header);
            (large, freed)
        };
        match freed {
            Freed::Trimmed if has_grown => self.release_empty_segments(),
            Freed::Range(node) if can_release => {
                self.finish_segment_release(segment, at, large, Freed::Range(node));
            }
            _ => {}
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_segment_release(&self, segment: Option<usize>, at: u32, large: bool, freed: Freed) {
        if matches!(freed, Freed::Trimmed) {
            self.release_empty_segments();
            return;
        }
        let f = self.freelist.borrow();
        let segments = self.segments.borrow();
        let Some(k) = segment.or_else(|| segments.iter().position(|r| r.contains(&at))) else {
            return;
        };
        if k == 0 {
            return;
        }
        let Some(r) = segments.get(k) else {
            return;
        };
        let all = self.segment_blocks(r);
        let node = match freed {
            Freed::Binned if segment.is_some() && all.range().contains(&at) => return,
            Freed::Range(node) if segment.is_some() && all.range().contains(&at) => {
                if node != all {
                    return;
                }
                node
            }
            _ => match Self::empty_segment_node(&f, r) {
                Some(node) => node,
                None => return,
            },
        };
        drop(segments);
        drop(f);
        self.release_empty_segment(k, node, large);
    }

    /// `Rounding::segment_blocks`, with this heap's rounding.
    fn segment_blocks(&self, r: &std::ops::Range<u32>) -> FreeNode {
        self.rounding.segment_blocks(r)
    }

    /// The free list node that is all of grown segment `r` (it is empty).
    fn empty_segment_node(f: &FreeList, r: &std::ops::Range<u32>) -> Option<FreeNode> {
        let all = f.rounding.segment_blocks(r);
        f.nodes
            .starting_at(all.addr)
            .map(|(_, n)| n)
            .filter(|n| n.size == all.size)
    }

    /// A grown segment of a HeapCreate heap with nothing left in it but one free block is given
    /// back (to POOL, and VirtualQuery no longer reports it), as Wine frees a subheap other than
    /// the first once it is empty. The first segment stays (it holds the heap).
    // Wine: dlls/ntdll/heap.c free_used_block ("free the subheap if it's empty and not the main
    // one": NtFreeVirtualMemory MEM_RELEASE)
    //
    // Two departures keep a block freed and allocated again from releasing and regrowing a
    // segment each time (zero-filling it, at double the size each time): a segment emptied by
    // freeing a small block stays while it is the heap's only empty grown segment (a large
    // block's is released at once: Windows' large blocks are regions of their own, heap.c 737),
    // and a release takes back the doubling of the next segment's size.
    #[inline(never)]
    fn release_empty_segment(&self, k: usize, node: FreeNode, large: bool) {
        let mut segments = self.segments.borrow_mut();
        let Some(r) = segments.get(k).cloned() else {
            return;
        };
        let mut f = self.freelist.borrow_mut();
        if !large
            && !segments
                .iter()
                .enumerate()
                .skip(1)
                .any(|(j, o)| j != k && Self::empty_segment_node(&f, o).is_some())
        {
            log::debug!(
                "heap {:#x} ({}): segment at {:#x} empty, kept (the only empty one)",
                self.addr,
                self.desc,
                r.start
            );
            return;
        }
        // (A free list that a program's stray free put out of order can hide the node from the
        // search: the segment stays then, as it did when the search for an empty one found none.)
        let Some((pos, _)) = f.nodes.starting_at(node.addr) else {
            return;
        };
        f.nodes.remove(pos);
        f.size = f.size.saturating_sub(node.size);
        if k < f.segs.len() {
            f.segs.remove(k);
        }
        segments.remove(k);
        drop(f);
        drop(segments);
        if let Some(g) = &self.next_grow {
            // (Undo one doubling: never below the released segment's size, nor above now.)
            let seg = r.end.saturating_sub(r.start).max(WINE_INITIAL_GROW);
            g.set(g.get().min(seg.max(g.get() >> 1)));
        }
        crate::kernel32::vprot::released(r.start);
        log::info!(
            "heap {:#x} ({}): segment at {:#x} empty, released ({} KB)",
            self.addr,
            self.desc,
            r.start,
            r.end.saturating_sub(r.start) >> 10
        );
        pool_give(r);
    }

    /// After `trim_bins` or `drain_all_bins` returns binned blocks to the free list, release any
    /// grown segments that became empty (keeping at most one empty grown segment, matching
    /// `release_empty_segment`).
    #[cold]
    #[inline(never)]
    fn release_empty_segments(&self) {
        if self.segment_prot.is_none() {
            return;
        }
        let n = self.segments.borrow().len();
        if n <= 1 {
            return;
        }
        for k in (1..n).rev() {
            let node = {
                let segments = self.segments.borrow();
                let Some(r) = segments.get(k) else {
                    continue;
                };
                let f = self.freelist.borrow();
                Self::empty_segment_node(&f, r)
            };
            if let Some(node) = node {
                self.release_empty_segment(k, node, false);
            }
        }
    }
}

/// Per-segment start-bit metadata: one bit per 8-byte granule from the segment's first
/// header. A bit is set iff a regular block header at that address is currently live
/// or waiting in an exact-size bin (never inside a free range or in the interior of any block).
struct SegStarts {
    first: u32,
    end: u32,
    bits: Vec<u64>,
    /// Below this address the segment may have come with old bytes in it (0: it was zero).
    used_to: u32,
}

impl SegStarts {
    fn new(start: u32, size: u32) -> Self {
        let granules = size >> 3;
        let end = start.wrapping_add(granules << 3);
        let words = (granules as usize).saturating_add(63) >> 6;
        SegStarts {
            first: start,
            end,
            bits: vec![0u64; words],
            used_to: 0,
        }
    }

    #[inline(always)]
    fn bit_pos(&self, at: u32) -> Option<(usize, u64)> {
        if at < self.first || at >= self.end {
            return None;
        }
        let off = at.wrapping_sub(self.first);
        if off & (ALIGN - 1) != 0 {
            return None;
        }
        let idx = (off >> 3) as usize;
        Some((idx >> 6, 1u64.wrapping_shl((idx & 63) as u32)))
    }

    #[inline(always)]
    fn has(&self, at: u32) -> bool {
        let Some((w, mask)) = self.bit_pos(at) else {
            return false;
        };
        self.bits.get(w).is_some_and(|&word| word & mask != 0)
    }

    #[inline(always)]
    fn try_set(&mut self, at: u32) -> bool {
        let Some((w, mask)) = self.bit_pos(at) else {
            return false;
        };
        if let Some(word) = self.bits.get_mut(w) {
            *word |= mask;
        }
        true
    }

    #[inline(always)]
    fn try_clear(&mut self, at: u32) -> bool {
        let Some((w, mask)) = self.bit_pos(at) else {
            return false;
        };
        if let Some(word) = self.bits.get_mut(w) {
            *word &= !mask;
        }
        true
    }
}

/// Free blocks sorted by address (coalesced), plus bins of recently freed small and medium
/// blocks by exact size: programs free and allocate the same sizes over and over, and first-fit
/// over a fragmented list (and a linear search to free) was a few percent of a game's frame.
/// Binned blocks go back into the list when the retained-byte budget is exceeded or when an
/// allocation would otherwise fail.
#[derive(Default)]
struct FreeList {
    nodes: Nodes,
    /// Exact block size divided by ALIGN. At most BIN_MAX / ALIGN + 1
    /// entries, allocated lazily through the largest size freed so far.
    bins: Vec<Vec<u32>>,
    /// Total bytes currently held across all exact-size bins.
    binned_bytes: u32,
    /// Start-bit bitmaps, one per segment (1-to-1 with `Core::segments`).
    segs: Vec<SegStarts>,
    /// The alignment of the blocks (`Core::rounding`).
    rounding: Rounding,
    /// The headers of the live blocks allocated as large blocks (LARGE_BLOCK), which never grow
    /// in place (grow_in_place).
    large: std::collections::BTreeSet<u32>,
    /// The heap's first address, its size (all segments), and the end of the highest block
    /// handed out so far, logged as it grows (for sizing the guest memory per program: runtime
    /// GUEST_SIZE).
    base: u32,
    size: u32,
    top: u32,
    /// The first block's header (`summary`'s walk of the first segment starts there).
    first: u32,
    /// The data addresses of the busy blocks this list handed out, kept from the first
    /// HeapValidate of a pointer on (Core::is_busy_block builds it with one walk): None, and no
    /// cost, for a heap that is never validated.
    busy: Option<std::collections::BTreeSet<u32>>,
}

/// Largest block (with its header) kept in an exact-size bin: 16 KiB (2048 classes, lazily
/// allocated) covers small and medium allocations (such as 1 KiB–16 KiB buffers) in O(1).
const BIN_MAX: u32 = 16 * 1024;
/// Minimum retained-byte budget before stale bins are trimmed back to the coalesced free list.
const MIN_BIN_BUDGET: u32 = 128 * 1024;
/// Set in the size header of a block waiting in a bin, so that freeing it again is caught
/// (the sorted list catches that by address; a bin would hand the block out twice).
const BINNED: u32 = 1 << 31;
/// The finest rounding a heap uses (a 32-bit program's). Block addresses, the start bitmaps
/// and the bins are counted in it for every heap: a heap that rounds to more just leaves the
/// places between unused.
const ALIGN: u32 = 8;

/// How a heap rounds its blocks, chosen when the heap is made: their data is at multiples of
/// MEMORY_ALLOCATION_ALIGNMENT, 8 in a 32-bit program and 16 in a 64-bit one. Microsoft's
/// HeapAlloc (learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapalloc): "The
/// alignment of memory returned by HeapAlloc is MEMORY_ALLOCATION_ALIGNMENT in WinNT.h".
/// A block is its 4-byte size header,
/// just below such a multiple, then the data; block sizes are multiples too, and the header's
/// low bits hold the slack, the bytes beyond the requested size, so that HeapSize is exact.
/// Without the x64 feature there is one rounding, and no field.
#[derive(Clone, Copy)]
struct Rounding {
    /// The alignment less 1.
    #[cfg(feature = "x64")]
    mask: u32,
}

impl Default for Rounding {
    /// A 32-bit program's, which winapi's own heaps have too.
    fn default() -> Self {
        Rounding {
            #[cfg(feature = "x64")]
            mask: ALIGN - 1,
        }
    }
}

impl Rounding {
    /// The alignment less 1: the header's slack bits.
    #[inline(always)]
    fn mask(self) -> u32 {
        #[cfg(feature = "x64")]
        {
            self.mask
        }
        #[cfg(not(feature = "x64"))]
        {
            ALIGN - 1
        }
    }

    #[inline(always)]
    fn align(self) -> u32 {
        self.mask().wrapping_add(1)
    }

    /// The block's size, from its header (without BINNED).
    #[inline(always)]
    fn block_size(self, header: u32) -> u32 {
        header & !self.mask()
    }

    /// The bytes of the block past its size and header, from its header.
    #[inline(always)]
    fn spare(self, header: u32) -> u32 {
        header & self.mask()
    }

    /// The size the block with this header was allocated with.
    #[inline(always)]
    fn requested(self, header: u32) -> u32 {
        self.block_size(header)
            .saturating_sub(self.spare(header).saturating_add(4))
    }

    /// The size of the block that serves `requested` bytes (None past 32 bits).
    #[inline(always)]
    fn round_up(self, requested: u32) -> Option<u32> {
        Some(requested.checked_add(self.mask().wrapping_add(4))? & !self.mask())
    }

    /// The bytes HEAP_ZERO_MEMORY clears in a block of `requested`: up to the next multiple of
    /// sizeof(void *), half the alignment, the block's tail slack included, so no stale data
    /// shows past the size (kernel32 tests heap.c 3478-3494, issue 2258; a 64-bit program's:
    /// kernel32/testdata/heap_tail_modules.w64.wine.txt). It stops where the block ends, 4 before
    /// a multiple of the alignment: the next block's header is there.
    // Wine: dlls/ntdll/heap.c initialize_block (zeroes the block's whole rounded user size)
    fn zeroed_size(self, requested: u32) -> u32 {
        let pointer = self.mask() >> 1;
        let Some(end) = requested.checked_add(pointer).map(|n| n & !pointer) else {
            return requested;
        };
        self.round_up(requested)
            .map_or(end, |block| end.min(block.saturating_sub(4)))
    }

    /// The first place for a block's header at or after `addr`.
    #[inline(always)]
    fn first_header(self, addr: u32) -> u32 {
        addr.wrapping_add(addr.wrapping_add(4).wrapping_neg() & self.mask())
    }

    /// The space of segment `r`'s blocks, from its first header on: as a free range, what an
    /// empty segment is.
    fn segment_blocks(self, r: &std::ops::Range<u32>) -> FreeNode {
        let first = self.first_header(r.start);
        FreeNode {
            addr: first,
            size: self.block_size(r.end.saturating_sub(first)),
        }
    }

    /// Blocks from this size on (with their header) are large blocks: LARGE_BLOCK, and twice
    /// that and 0x1000 more in a 64-bit program (Microsoft's HeapCreate: a fixed heap's blocks
    /// end below 512 KB "for a 32-bit process", 1,024 KB "for a 64-bit process").
    #[inline(always)]
    fn large_block(self) -> u32 {
        (self.align() << 16).wrapping_sub(0x1000)
    }

    /// The alignment of a large block's data: 8 pointers (kernel32 tests heap.c 356).
    #[inline(always)]
    fn large_align(self) -> u32 {
        self.align() << 2
    }

    /// Where a large block's header goes, modulo twice `large_align`, for its data to be at
    /// `large_align` (not at twice that: heap.c 357).
    #[inline(always)]
    fn large_header_at(self) -> u32 {
        self.large_align().wrapping_sub(4)
    }
}

/// The bin of blocks of `size` bytes (header included, a multiple of ALIGN).
fn bin_index(size: u32) -> usize {
    (size >> ALIGN.trailing_zeros()) as usize
}

/// Blocks from this size on (with their header) are large blocks: Wine's
/// HEAP_MIN_LARGE_BLOCK_SIZE on 32-bit (dlls/ntdll/heap.c: 0x10000 * BLOCK_ALIGN - 0x1000),
/// which Windows and Wine allocate on their own with a header of 8 pointers, so their data is
/// aligned to 8 pointers and not to 16 (kernel32 tests heap.c 349-357).
/// A 64-bit program's large blocks start higher (`Rounding::large_block`); this size is also
/// where old bytes are cleared, in both widths (`comes_zeroed`).
const LARGE_BLOCK: u32 = 0x7_f000;

/// Whether a block of `requested` bytes comes zeroed: a large block, whatever HEAP_ZERO_MEMORY says.
/// Microsoft's HeapCreate: a growable heap takes a block above the limit of a fixed one ("slightly
/// less than 512 KB for a 32-bit process and slightly less than 1,024 KB for a 64-bit process") from
/// VirtualAlloc, whose memory "is automatically initialized to zero". (A 64-bit program gets zeros
/// from the 32-bit limit on. Recorded: deusex-web tools/wineprobe/kernel32_heap_large_zero.c.)
pub fn comes_zeroed(requested: u32) -> bool {
    requested >= LARGE_BLOCK - 4
}

impl FreeList {
    fn new(addr: u32, size: u32) -> Self {
        FreeList::rounded(addr, size, Rounding::default())
    }

    fn rounded(addr: u32, size: u32, rounding: Rounding) -> Self {
        let start = rounding.first_header(addr);
        let usable = rounding.block_size(size.saturating_sub(start.wrapping_sub(addr)));
        let mut nodes = Nodes::default();
        if usable > 0 {
            nodes.insert(
                nodes.lower_bound(start),
                FreeNode {
                    addr: start,
                    size: usable,
                },
            );
        }
        FreeList {
            nodes,
            bins: Default::default(),
            binned_bytes: 0,
            segs: vec![SegStarts::new(start, usable)],
            rounding,
            large: Default::default(),
            base: addr,
            size: usable,
            top: addr,
            first: start,
            busy: None,
        }
    }

    /// Another range of the heap's: free, after the blocks' alignment.
    fn add_segment(&mut self, mem: &mut Memory, addr: u32, size: u32) {
        let start = self.rounding.first_header(addr);
        let usable = self
            .rounding
            .block_size(size.saturating_sub(start.wrapping_sub(addr)));
        self.size = self.size.saturating_add(usable);
        self.segs.push(SegStarts::new(start, usable));
        if usable > 0 {
            mem.write::<u32>(start, usable);
            self.release(mem, start);
        }
    }

    #[inline(always)]
    fn live_regular_start(&self, at: u32) -> Option<(usize, u32)> {
        if let Some(seg0) = self.segs.first()
            && at >= seg0.first
            && at < seg0.end
        {
            return seg0.has(at).then_some((0, seg0.end));
        }
        for (i, seg) in self.segs.iter().enumerate().skip(1) {
            if at >= seg.first && at < seg.end {
                return seg.has(at).then_some((i, seg.end));
            }
        }
        None
    }

    #[inline(always)]
    fn set_start(&mut self, at: u32) {
        if let Some(seg0) = self.segs.first_mut()
            && seg0.try_set(at)
        {
            return;
        }
        for seg in self.segs.iter_mut().skip(1) {
            if seg.try_set(at) {
                return;
            }
        }
    }

    #[inline(always)]
    fn clear_start(&mut self, at: u32) {
        if let Some(seg0) = self.segs.first_mut()
            && seg0.try_clear(at)
        {
            return;
        }
        for seg in self.segs.iter_mut().skip(1) {
            if seg.try_clear(at) {
                return;
            }
        }
    }

    #[inline(always)]
    fn bin_budget(&self) -> u32 {
        (self.size >> 3).max(MIN_BIN_BUDGET)
    }

    #[inline(always)]
    fn note_top(&mut self, end: u32) {
        if end > self.top {
            let old = self.top;
            self.top = end;
            if (end >> 16) != (old >> 16) || old == self.base {
                self.note_top_slow(old, end);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn note_top_slow(&self, old: u32, end: u32) {
        if (end >> 24) != (old >> 24) {
            log::info!(
                "heap at {:#x}: in use up to {:#x} ({} MB reserved)",
                self.base,
                end,
                self.size >> 20
            );
        }
        runtime::note_guest_top(end);
    }

    #[inline]
    fn finish_alloc(&mut self, mem: &mut Memory, requested: u32, size: u32, addr: u32) -> u32 {
        mem.write::<u32>(addr, size | size.wrapping_sub(4).wrapping_sub(requested));
        if size >= LARGE_BLOCK && size >= self.rounding.large_block() {
            self.large.insert(addr);
        }
        if let Some(busy) = &mut self.busy {
            busy.insert(addr.wrapping_add(4));
        }
        addr.wrapping_add(4)
    }

    #[inline]
    fn alloc_fast(&mut self, mem: &mut Memory, requested: u32) -> Option<u32> {
        let size = self.rounding.round_up(requested)?;
        let addr = if size <= BIN_MAX
            && let Some(addr) = self.bins.get_mut(bin_index(size)).and_then(Vec::pop)
        {
            self.binned_bytes = self.binned_bytes.saturating_sub(size);
            addr
        } else if size < LARGE_BLOCK
            && let Some(addr) = self.nodes.carve_front(size)
        {
            self.set_start(addr);
            self.note_top(addr.wrapping_add(size));
            addr
        } else {
            return None;
        };
        Some(self.finish_alloc(mem, requested, size, addr))
    }

    /// The segment added last was mapped where memory below `used_to` may hold old bytes.
    fn last_segment_used_to(&mut self, used_to: u32) {
        if let Some(seg) = self.segs.last_mut() {
            seg.used_to = used_to;
        }
    }

    /// `fresh`: the block comes from the segment just added, where no block was yet.
    #[cold]
    #[inline(never)]
    fn alloc_slow(&mut self, mem: &mut Memory, requested: u32, fresh: bool) -> (Option<u32>, bool) {
        let Some(size) = self.rounding.round_up(requested) else {
            return (None, false);
        };
        let top = self.top;
        let (addr, drained) = self.take_node(mem, size);
        if size >= LARGE_BLOCK
            && let Some(addr) = addr
        {
            // Old bytes lie below the end of the highest block so far, and where the segment was
            // mapped over memory used before. Only large blocks have to be zero, so it is cleared
            // here, not when a segment is mapped. Clearing costs less than giving the pages back
            // to the system: a program that then writes to the block takes a page fault for each
            // (at 8 MB 0.5 ms of CPU against 3.3 ms, issue 3502).
            let used_to = self
                .segs
                .iter()
                .find(|s| (s.first..s.end).contains(&addr))
                .map_or(u32::MAX, |s| s.used_to);
            let dirty_to = if fresh { used_to } else { used_to.max(top) };
            let dirty = addr.wrapping_add(size).min(dirty_to).saturating_sub(addr);
            if dirty > 0 && !crate::guest::fill(mem, addr, dirty as usize, 0) {
                log::error!("heap: block {addr:#x}+{size:#x} isn't guest memory");
                return (None, drained);
            }
        }
        let addr = addr.map(|a| self.finish_alloc(mem, requested, size, a));
        (addr, drained)
    }

    #[inline]
    fn alloc(&mut self, mem: &mut Memory, requested: u32) -> Option<u32> {
        self.alloc_fast(mem, requested)
            .or_else(|| self.alloc_slow(mem, requested, false).0)
    }

    /// The exact bin missed. Find or coalesce a node of the requested
    /// block size and return `(Some(header), drained_bins)`.
    #[cold]
    fn take_node(&mut self, mem: &mut Memory, size: u32) -> (Option<u32>, bool) {
        // A large block's data is aligned to 8 pointers, and not to 16 (pad: the free bytes left
        // before its header); others take the first fit as it is.
        let large = self.rounding.large_block();
        let header_at = self.rounding.large_header_at();
        let period = (self.rounding.large_align() << 1).wrapping_sub(1);
        let pad = |a: u32| {
            if size >= large {
                header_at.wrapping_sub(a) & period
            } else {
                0
            }
        };
        let mut drained = false;
        let (pos, free) = loop {
            match self
                .nodes
                .first_fit(size, |f| f.size >= size.saturating_add(pad(f.addr)))
            {
                Some(found) => break found,
                None if !drained && self.binned_bytes > 0 => {
                    self.drain_all_bins(mem);
                    drained = true;
                }
                None => return (None, drained),
            }
        };
        let gap = pad(free.addr);
        // (The fit check above: gap + size <= free.size.)
        let addr = free.addr.wrapping_add(gap);
        let rest = FreeNode {
            addr: addr.wrapping_add(size),
            size: free.size.saturating_sub(gap).saturating_sub(size),
        };
        if gap > 0 {
            // The pad stays a free block (a multiple of the alignment, as blocks are) before this one, and
            // what follows the block, if anything, is one after it.
            self.nodes.set(
                pos,
                FreeNode {
                    addr: free.addr,
                    size: gap,
                },
            );
            if rest.size > 0 {
                self.nodes.insert(self.nodes.next(pos), rest);
            }
        } else if rest.size > 0 {
            self.nodes.set(pos, rest);
        } else {
            self.nodes.remove(pos);
        }
        self.set_start(addr);
        self.note_top(addr.wrapping_add(size));
        (Some(addr), drained)
    }

    fn drain_all_bins(&mut self, mem: &mut Memory) {
        self.binned_bytes = 0;
        for addrs in std::mem::take(&mut self.bins) {
            for a in addrs {
                let s = mem.read::<u32>(a) & !BINNED;
                mem.write::<u32>(a, s);
                self.release(mem, a);
            }
        }
    }

    /// Reclaim stale binned blocks back to the coalesced free list when retained bytes exceed
    /// the budget, draining larger bins first while keeping `keep_bin` hot unless it alone
    /// exceeds the target.
    #[cold]
    #[inline(never)]
    fn trim_bins(&mut self, mem: &mut Memory, keep_bin: usize) {
        let target = self.bin_budget() >> 1;
        for idx in (0..self.bins.len()).rev() {
            if self.binned_bytes <= target {
                break;
            }
            if idx == keep_bin {
                continue;
            }
            let addrs = match self.bins.get_mut(idx) {
                Some(v) if !v.is_empty() => std::mem::take(v),
                _ => continue,
            };
            let class_bytes = (idx as u32).saturating_mul(ALIGN);
            self.binned_bytes = self
                .binned_bytes
                .saturating_sub(class_bytes.saturating_mul(addrs.len() as u32));
            for a in addrs {
                let s = mem.read::<u32>(a) & !BINNED;
                mem.write::<u32>(a, s);
                self.release(mem, a);
            }
        }
        if self.binned_bytes > target
            && let Some(bin) = self.bins.get_mut(keep_bin)
        {
            let class_bytes = (keep_bin as u32).saturating_mul(ALIGN);
            let drain_count = bin.len() >> 1;
            if drain_count > 0 {
                let mut drained = Vec::with_capacity(drain_count);
                for _ in 0..drain_count {
                    let Some(a) = bin.pop() else {
                        break;
                    };
                    drained.push(a);
                }
                self.binned_bytes = self
                    .binned_bytes
                    .saturating_sub(class_bytes.saturating_mul(drained.len() as u32));
                for a in drained {
                    let s = mem.read::<u32>(a) & !BINNED;
                    mem.write::<u32>(a, s);
                    self.release(mem, a);
                }
            }
        }
        while self.bins.last().is_some_and(Vec::is_empty) {
            self.bins.pop();
        }
    }

    /// Grow the block with its header at `at` from `old_block` to `new_block` bytes (block
    /// sizes, header included) where it is, taking the start of the free space right after it;
    /// false, the block untouched, when that space isn't free or is too small.
    // provenance: wine-informed dlls/ntdll/heap.c heap_resize_in_place, heap_resize_block
    // Wine grows a block in place only into the free block that follows it (the free blocks
    // there are coalesced: this list's bins aren't, so binned neighbours are put back into the
    // list first), never a small block into a large one (HEAP_MIN_LARGE_BLOCK_SIZE). A large
    // block doesn't grow: Windows decommits a shrunk large block's pages and fails to grow it
    // back (dlls/kernel32/tests/heap.c 418-426, todo_wine: Wine's large blocks keep their size).
    fn grow_in_place(&mut self, mem: &mut Memory, at: u32, old_block: u32, new_block: u32) -> bool {
        if new_block >= self.rounding.large_block() || self.large.contains(&at) {
            return false;
        }
        let (Some(end), Some(need)) = (at.checked_add(old_block), new_block.checked_sub(old_block))
        else {
            return false;
        };
        loop {
            let mut cur = end;
            if let Some((pos, n)) = self.nodes.starting_at(end) {
                if n.size >= need {
                    // (n.size >= need, and the node lies in guest memory.)
                    if n.size == need {
                        self.nodes.remove(pos);
                    } else {
                        self.nodes.set(
                            pos,
                            FreeNode {
                                addr: n.addr.wrapping_add(need),
                                size: n.size.wrapping_sub(need),
                            },
                        );
                    }
                    let top = at.wrapping_add(new_block);
                    if top > self.top {
                        self.top = top;
                        runtime::note_guest_top(top);
                    }
                    return true;
                }
                cur = n.addr.wrapping_add(n.size);
            }
            // A binned free block right after the free space: back into the list (it coalesces
            // with what's before it) and look again. A binned block's header is its size |
            // BINNED (free), so only that size's bin is searched; the word at `cur` may be no
            // header at all (a segment's end), so the block must be found in the bin too.
            if self.bins.is_empty() {
                return false;
            }
            let header = mem.read::<u32>(cur);
            if header & BINNED == 0 {
                return false;
            }
            let s = header & !BINNED;
            // An arbitrary guest word must match the exact size, including
            // the zero low bits, before we remove any adjacent block.
            if self.rounding.spare(s) != 0 {
                return false;
            }
            let Some(bin) = self.bins.get_mut(bin_index(s)) else {
                return false;
            };
            let Some(pos) = bin.iter().position(|&a| a == cur) else {
                return false;
            };
            // (Order kept: alloc pops the most recently freed block.)
            bin.remove(pos);
            self.binned_bytes = self.binned_bytes.saturating_sub(s);
            mem.write::<u32>(cur, s);
            self.release(mem, cur);
        }
    }

    fn free(&mut self, mem: &mut Memory, addr: u32) {
        let at = addr.wrapping_sub(4);
        let header = mem.read(at);
        self.free_header(mem, at, header);
    }

    /// Free the newly split tail of a shrunk block: its start bit is currently 0, so set it if
    /// the tail enters an exact-size bin. Returns true if `trim_bins` ran.
    fn free_tail(&mut self, mem: &mut Memory, addr: u32, size: u32) -> bool {
        match self.free_header_checked(mem, addr, size) {
            Freed::Binned => {
                self.set_start(addr);
                false
            }
            Freed::Trimmed => {
                self.set_start(addr);
                true
            }
            _ => false,
        }
    }

    fn free_header(&mut self, mem: &mut Memory, addr: u32, header: u32) -> Freed {
        if header & BINNED != 0 {
            log::warn!("ignoring double free");
            return Freed::Ignored;
        }
        let size = self.rounding.block_size(header);
        self.free_header_checked(mem, addr, size)
    }

    #[inline]
    fn free_header_checked(&mut self, mem: &mut Memory, addr: u32, size: u32) -> Freed {
        if let Some(busy) = &mut self.busy {
            busy.remove(&addr.wrapping_add(4));
        }
        if !self.large.is_empty() {
            self.large.remove(&addr);
        }
        if size <= BIN_MAX && size >= ALIGN {
            mem.write::<u32>(addr, size | BINNED);
            // (size <= BIN_MAX: at most BIN_MAX / ALIGN + 1 bins.)
            let i = bin_index(size);
            let trimmed = self.binned_bytes.saturating_add(size) > self.bin_budget();
            if trimmed {
                self.trim_bins(mem, i);
            }
            if i >= self.bins.len() {
                self.bins.resize_with(i.saturating_add(1), Vec::new);
            }
            if let Some(bin) = self.bins.get_mut(i) {
                bin.push(addr);
                self.binned_bytes = self.binned_bytes.saturating_add(size);
            }
            return if trimmed {
                Freed::Trimmed
            } else {
                Freed::Binned
            };
        }
        self.release(mem, addr)
    }

    /// Return the block with its header at `addr` to the sorted list, coalescing.
    fn release(&mut self, mem: &mut Memory, addr: u32) -> Freed {
        self.clear_start(addr);
        let size = self.rounding.block_size(mem.read::<u32>(addr));
        let at = self.nodes.upper_bound(addr);
        let before = self.nodes.prev(at);
        let prev = before.and_then(|pos| self.nodes.get(pos));
        if prev.is_some_and(|prev| prev.range().contains(&addr)) {
            // address is within already free block
            log::warn!("ignoring double free");
            return Freed::Ignored;
        }
        // The block joins the free node that ends where it starts, the one that starts where it
        // ends, or both; else it is a node of its own.
        let mut free = FreeNode { addr, size };
        let mut joined = None;
        if let (Some(pos), Some(prev)) = (before, prev)
            && prev.addr + prev.size == addr
        {
            free = FreeNode {
                addr: prev.addr,
                size: prev.size.saturating_add(size),
            };
            joined = Some(pos);
        }
        match self.nodes.get(at) {
            Some(next) if addr + size == next.addr => {
                free.size = free.size.saturating_add(next.size);
                match joined {
                    Some(pos) => {
                        self.nodes.set(pos, free);
                        self.nodes.remove(at);
                    }
                    None => self.nodes.set(at, free),
                }
            }
            _ => match joined {
                Some(pos) => self.nodes.set(pos, free),
                None => self.nodes.insert(at, free),
            },
        }
        Freed::Range(free)
    }
}

/// What freeing a block did to the free list.
enum Freed {
    /// Nothing: it was free already.
    Ignored,
    /// The block waits in its size's bin: the free ranges are as they were.
    Binned,
    /// The block waits in its size's bin, and `trim_bins` returned older binned blocks to the
    /// free list (which may have emptied grown segments).
    Trimmed,
    /// The block is in this free range (joined with the free ranges around it).
    Range(FreeNode),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Heap base and size for the regression fixtures: 4 mod 8, where a block (its header)
    /// starts. A 64-byte region at 0x1004 requires guest-memory backing covering
    /// 0x1004..0x1044.
    const BASE: u32 = 0x1004;
    const HEAP_SIZE: u32 = 64;
    const BACKING: usize = 0x1048;

    /// Guest memory for a test, with the null page check disabled since the heap starts
    /// at 0x1000.
    fn make_memory() -> Memory<'static> {
        let mut m = Memory::leak_new(BACKING);
        m.null_page = false;
        m
    }

    /// Freeing a binned block again must not bin it twice, which would hand it out twice.
    #[test]
    fn double_free_of_binned_block_is_ignored() {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);
        let a = alloc(&mut free, &mut mem, 12);
        free.free(&mut mem, a);
        free.free(&mut mem, a);
        assert_eq!(alloc(&mut free, &mut mem, 12), a);
        assert_ne!(alloc(&mut free, &mut mem, 12), a);
    }

    /// Blocks are 8-byte aligned whatever the sizes asked for, and HeapSize is the size asked.
    #[test]
    fn aligned_with_exact_size() {
        let mut mem = make_memory();
        let heap = Core::new(BASE - 4, HEAP_SIZE + 4);
        for n in [5, 1, 12, 3] {
            let a = heap.alloc(&mut mem, n);
            assert_eq!(a % 8, 0, "{n}: {a:#x}");
            assert_eq!(heap.size(&mut mem, a), n);
        }
    }

    /// Small blocks are recycled by size, and go back into the list (coalescing) when an
    /// allocation would otherwise fail.
    #[test]
    fn bins_reuse_and_flush() {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);
        let a = alloc(&mut free, &mut mem, 12);
        let b = alloc(&mut free, &mut mem, 12);
        free.free(&mut mem, a);
        assert_eq!(alloc(&mut free, &mut mem, 12), a);
        free.free(&mut mem, a);
        free.free(&mut mem, b);
        // 32 bytes left in the list; the two binned 16-byte blocks must coalesce for this.
        assert_eq!(free.alloc(&mut mem, HEAP_SIZE - 4), Some(BASE + 4));
    }

    #[test]
    fn bins_keep_exact_sizes_lifo_and_stats() {
        let mut mem = Memory::leak_new(0x20000);
        let heap = Core::new(0x10000, 0x10000);
        let before = heap.stats().1;
        let small = heap.alloc(&mut mem, 0);
        let a = heap.alloc(&mut mem, BIN_MAX - 4);
        let b = heap.alloc(&mut mem, BIN_MAX - 5);
        let large = heap.alloc(&mut mem, BIN_MAX);
        for p in [a, small, b, large] {
            heap.free(&mut mem, p);
        }
        assert_eq!(heap.stats().1, before);
        assert_eq!(heap.alloc(&mut mem, BIN_MAX - 6), b);
        assert_eq!(heap.size(&mut mem, b), BIN_MAX - 6);
        assert_eq!(heap.alloc(&mut mem, 1), small);
        assert_eq!(heap.alloc(&mut mem, BIN_MAX - 4), a);
        assert_eq!(heap.stats().1, before - 2 * BIN_MAX - ALIGN);
    }

    #[test]
    fn allocations_keep_busy_and_large_indexes_across_bin_hits() {
        let mut mem = Memory::leak_new(0x110000);
        let h = Core::new(0x10000, 0x100000);
        let a = h.alloc(&mut mem, 5);
        assert!(h.is_busy_block(&mem, a));
        assert!(h.free_live(&mut mem, a));
        assert!(!h.is_busy_block(&mem, a));
        let b = h.alloc(&mut mem, 7);
        assert_eq!(b, a);
        assert_eq!(h.size(&mut mem, b), 7);
        assert!(h.is_busy_block(&mem, b));
        assert!(!h.is_large(b));
        let c = h.alloc(&mut mem, LARGE_BLOCK);
        assert!(h.is_large(c));
        assert!(h.is_busy_block(&mem, c));
        assert!(h.free_live(&mut mem, c));
        assert!(!h.is_large(c));
        assert!(h.is_busy_block(&mem, b));
    }

    #[test]
    fn created_heap_keeps_its_only_segment() {
        let mut mem = Memory::leak_new(0x110000);
        let h = Core::created("test", 0x10000, 0x100000, 0x484, true, 4);
        let initial = h.segments.borrow().clone();
        let small = h.alloc(&mut mem, 16);
        let large = h.alloc(&mut mem, LARGE_BLOCK);
        assert!(h.is_large(large));
        assert!(h.free_live(&mut mem, small));
        assert!(h.free_live(&mut mem, large));
        assert!(!h.is_large(large));
        assert!(!h.is_live(&mem, large));
        assert_eq!(*h.segments.borrow(), initial);
        assert_eq!(h.alloc(&mut mem, 16), small);
        assert_eq!(h.alloc(&mut mem, LARGE_BLOCK), large);
    }

    #[test]
    fn checked_free_keeps_validation_and_padding() {
        let mut mem = Memory::leak_new(0x20000);
        let h = Core::new(0x10000, 0x10000);
        for p in [0, 1, 0x10000, 0x20004, u32::MAX] {
            assert!(!h.free_live(&mut mem, p));
        }
        let a = h.alloc_padded(&mut mem, 5).unwrap();
        let b = h.alloc(&mut mem, 1025);
        let c = h.alloc(&mut mem, 1045);
        for p in [a, b, c] {
            assert!(h.is_live(&mem, p));
            assert!(h.free_live(&mut mem, p));
            assert!(!h.free_live(&mut mem, p));
        }
        assert!(!h.free_live(&mut mem, c)); // interior of the coalesced range
        assert_eq!(h.alloc(&mut mem, 5 + PADDING), a);
        assert_eq!(h.size(&mut mem, a), 5 + PADDING);
    }

    #[test]
    fn checked_free_rejects_invalid_group_pointers() {
        let mut mem = Memory::leak_new(0x20000);
        let mut h = Core::new(0x10000, 0x10000);
        h.lfh = Some(Default::default());
        for _ in 0..17 {
            let p = h.alloc(&mut mem, 8);
            assert!(h.free_live(&mut mem, p));
        }
        let p = h.alloc(&mut mem, 8);
        assert!(h.in_lfh_group(p));
        assert!(!h.free_live(&mut mem, p + 1));
        assert!(h.free_live(&mut mem, p));
        assert!(!h.free_live(&mut mem, p));
        assert_eq!(h.alloc(&mut mem, 8), p);
    }

    #[test]
    fn binned_neighbor_requires_an_exact_header() {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);
        let a = alloc(&mut free, &mut mem, 12);
        let b = alloc(&mut free, &mut mem, 12);
        free.free(&mut mem, b);
        mem.write(b - 4, BINNED | 17);
        assert!(!free.grow_in_place(&mut mem, a - 4, 16, 32));
        mem.write(b - 4, BINNED | 16);
        assert!(free.grow_in_place(&mut mem, a - 4, 16, 32));
        assert_ne!(alloc(&mut free, &mut mem, 12), b);
    }

    /// Snapshot of the free-list nodes as (addr, size) pairs.
    fn nodes(free: &FreeList) -> Vec<(u32, u32)> {
        free.nodes.iter().map(|n| (n.addr, n.size)).collect()
    }

    /// Check the free-list invariants:
    /// - every region has positive size and lies within the heap;
    /// - regions are sorted by ascending address, do not overlap, and adjacent
    ///   regions have been coalesced, so consecutive regions satisfy
    ///   left.addr + left.size < right.addr;
    /// - the sum of region sizes equals the total size of blocks freed so far
    ///   (including their headers).
    fn check_invariants(free: &FreeList, freed_bytes: u32) {
        for n in free.nodes.iter() {
            assert!(n.size > 0, "zero-size free region {n:?}");
            assert!(n.addr >= BASE, "region {n:?} below heap");
            assert!(
                n.addr + n.size <= BASE + HEAP_SIZE,
                "region {n:?} beyond heap"
            );
        }
        let mut prev: Option<&FreeNode> = None;
        for n in free.nodes.iter() {
            if let Some(p) = prev {
                assert!(
                    p.addr + p.size < n.addr,
                    "regions {p:?} and {n:?} not sorted/coalesced"
                );
            }
            prev = Some(n);
        }
        let sum: u32 = free.nodes.iter().map(|n| n.size).sum();
        assert_eq!(
            sum, freed_bytes,
            "freed {freed_bytes} but list sums to {sum}"
        );
    }

    fn alloc(free: &mut FreeList, mem: &mut Memory, payload: u32) -> u32 {
        free.alloc(mem, payload).unwrap()
    }

    /// Allocate A (12), B (12), C (28) and free them in `order` (0=A, 1=B,
    /// 2=C), checking invariants after every free. After all three are freed,
    /// require exactly one region covering the whole heap, then verify a
    /// 60-byte payload allocation succeeds and exhausts it.
    fn check_order(order: &[u8; 3]) {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);

        let a = alloc(&mut free, &mut mem, 12);
        let b = alloc(&mut free, &mut mem, 12);
        let c = alloc(&mut free, &mut mem, 28);
        assert_eq!((a, b, c), (BASE + 4, BASE + 20, BASE + 36));

        let mut freed_bytes = 0;
        for &which in order {
            let addr = match which {
                0 => a,
                1 => b,
                2 => c,
                _ => unreachable!(),
            };
            free.release(&mut mem, addr - 4);
            freed_bytes += match which {
                0 => 16, // 12 payload + 4 header
                1 => 16,
                2 => 32, // 28 payload + 4 header
                _ => unreachable!(),
            };
            check_invariants(&free, freed_bytes);
        }

        // All three allocations freed: one coalesced region covers the heap.
        assert_eq!(nodes(&free), [(BASE, HEAP_SIZE)]);

        // A 60-byte payload needs all 64 bytes (with the header) and must
        // succeed, leaving the list empty.
        let big = free.alloc(&mut mem, 60);
        assert_eq!(big, Some(BASE + 4));
        assert!(nodes(&free).is_empty());
    }

    /// The deterministic regression: freeing A, then C, then B. On the buggy
    /// implementation freeing C inserts it before A, breaking address order, so
    /// freeing B cannot fully coalesce and the final 60-byte allocation fails.
    #[test]
    fn regression_free_highest_address_block() {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);

        let a = alloc(&mut free, &mut mem, 12);
        let b = alloc(&mut free, &mut mem, 12);
        let c = alloc(&mut free, &mut mem, 28);
        assert_eq!((a, b, c), (BASE + 4, BASE + 20, BASE + 36));

        free.release(&mut mem, a - 4);
        assert_eq!(nodes(&free), [(BASE, 16)]);

        free.release(&mut mem, c - 4);
        assert_eq!(nodes(&free), [(BASE, 16), (BASE + 32, 32)]);

        free.release(&mut mem, b - 4);
        assert_eq!(nodes(&free), [(BASE, HEAP_SIZE)]);

        let big = free.alloc(&mut mem, 60);
        assert_eq!(big, Some(BASE + 4));
        assert!(nodes(&free).is_empty());
    }

    /// All six freeing orders of A, B, C must coalesce the heap into one
    /// region. Fresh allocator and backing memory per order.
    #[test]
    fn all_free_orders_coalesce() {
        check_order(&[0, 1, 2]); // A, B, C
        check_order(&[0, 2, 1]); // A, C, B
        check_order(&[1, 0, 2]); // B, A, C
        check_order(&[1, 2, 0]); // B, C, A
        check_order(&[2, 0, 1]); // C, A, B
        check_order(&[2, 1, 0]); // C, B, A
    }

    /// Freeing an already-free block again, while other allocations are still
    /// live, must leave the free-list state unchanged.
    #[test]
    fn repeated_free_of_same_block_is_ignored() {
        let mut mem = make_memory();
        let mut free = FreeList::new(BASE, HEAP_SIZE);

        let a = alloc(&mut free, &mut mem, 12);
        let b = alloc(&mut free, &mut mem, 12);
        let c = alloc(&mut free, &mut mem, 28);

        free.release(&mut mem, a - 4);
        let before = nodes(&free);
        free.release(&mut mem, a - 4);
        assert_eq!(nodes(&free), before);

        // B and C are still live.
        let _ = (b, c);
    }

    #[test]
    fn medium_bins_up_to_16k_reuse_reject_interior_and_trim_budget() {
        let mut mem = Memory::leak_new(0x10_0000);
        mem.null_page = false;
        let h = Core::new(0x1_0000, 0x8_0000);
        // Medium sizes above the old 1 KiB cutoff (e.g. 1041..=1046 and 16 KiB - 4) hit exact
        // LIFO bins, and interior / unaligned / double frees are rejected in O(1).
        let a = h.alloc(&mut mem, 1041);
        let b = h.alloc(&mut mem, 1044);
        let c = h.alloc(&mut mem, BIN_MAX - 4);
        assert!(!h.free_live(&mut mem, a + 1));
        assert!(!h.free_live(&mut mem, a + 8));
        assert!(!h.free_live(&mut mem, a + 1024));
        assert!(h.free_live(&mut mem, a));
        assert!(!h.free_live(&mut mem, a));
        assert!(h.free_live(&mut mem, b));
        assert!(h.free_live(&mut mem, c));
        assert_eq!(h.alloc(&mut mem, 1042), b);
        assert_eq!(h.size(&mut mem, b), 1042);
        assert_eq!(h.alloc(&mut mem, 1043), a);
        assert_eq!(h.alloc(&mut mem, BIN_MAX - 4), c);
        assert!(h.free_live(&mut mem, a));
        assert!(h.free_live(&mut mem, b));
        assert!(h.free_live(&mut mem, c));

        // Diverse medium sizes exceeding MIN_BIN_BUDGET trigger trimming so binned bytes stay
        // bounded and coalesced space remains available without growing.
        let mut ptrs = Vec::new();
        for k in 0..48u32 {
            let sz = 1024 + k * 256;
            ptrs.push(h.alloc(&mut mem, sz));
        }
        for p in ptrs {
            assert!(h.free_live(&mut mem, p));
        }
        let binned = h.freelist.borrow().binned_bytes;
        let budget = h.freelist.borrow().bin_budget();
        assert!(
            binned <= budget,
            "binned_bytes {binned} exceeded budget {budget}"
        );
        // Full coalesce succeeds when allocating nearly the whole heap.
        let big = h.alloc(&mut mem, 0x7_f000);
        assert!(h.is_live(&mem, big));
        assert!(h.free_live(&mut mem, big));
    }

    #[test]
    fn fast_carve_front_and_shrink_grow_preserve_start_bits() {
        let mut mem = Memory::leak_new(0x10_0000);
        mem.null_page = false;
        let h = Core::new(0x1_0000, 0x4_0000);
        // Sequential carve-front bump allocations (non-freeing workload).
        let mut prev = 0u32;
        for i in 0..512u32 {
            let p = h.alloc(&mut mem, 16);
            assert_eq!(p % 8, 0);
            assert_eq!(h.size(&mut mem, p), 16);
            assert!(h.is_live(&mem, p));
            assert!(!h.is_live(&mem, p + 8));
            if i > 0 {
                assert_eq!(p, prev + 24);
            }
            prev = p;
        }
        // Shrink splits a tail that goes into a bin; its start bit is set and reusable.
        let x = h.alloc(&mut mem, 120);
        h.shrink(&mut mem, x, 16);
        let tail = x + 24;
        assert!(!h.is_live(&mem, tail)); // binned, not live
        assert!(!h.free_live(&mut mem, tail));
        let reused = h.alloc(&mut mem, 96);
        assert_eq!(reused, tail);
        assert!(h.is_live(&mem, reused));
        // Grow x in place across freed binned neighbor: neighbor's start bit is cleared.
        assert!(h.free_live(&mut mem, reused));
        assert!(h.grow_in_place(&mut mem, x, 120));
        assert!(!h.is_live(&mem, reused));
        assert!(!h.free_live(&mut mem, reused));
        assert!(h.free_live(&mut mem, x));
    }

    /// The guest memory's mappings and POOL are global: the tests using them take turns.
    static GLOBAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A heap that runs out maps another segment (where the guest memory has room) and keeps
    /// handing out blocks; with no room left it fails like a full heap.
    #[test]
    fn grows_by_segments() {
        let _turn = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        POOL.lock().unwrap().clear();
        let mut mem = Memory::leak_new(0x40_0000);
        mem.null_page = false;
        let mut m = runtime::Mappings::default();
        m.set_limit(0x40_0000);
        *crate::kernel32::mappings() = m;
        crate::kernel32::mappings().alloc("low".into(), 0x1000);
        let heap = Core::create("test", 0x1000, 0x2000);
        let a = heap.alloc(&mut mem, 0x800);
        // Something else maps the memory after the first segment.
        crate::kernel32::mappings().alloc("other".into(), 0x1000);
        let b = heap.alloc(&mut mem, 0x1800);
        assert!(b > a + 0x1000, "{a:#x} {b:#x}");
        assert_eq!(heap.size(&mut mem, b), 0x1800);
        heap.free(&mut mem, b);
        assert_eq!(heap.alloc(&mut mem, 0x1800), b);
        // A block larger than the growth step gets a segment of its own size.
        let c = heap.alloc(&mut mem, 0x10000);
        assert_eq!(heap.size(&mut mem, c), 0x10000);
        // No room: None, not a panic.
        assert!(heap.try_alloc(&mut mem, 0x40_0000).is_none());
        // A big block near 4 GB: None (its range rounded to 0 bytes and was handed out).
        for size in [0xffff_f000, 0xffff_fff0, u32::MAX] {
            assert!(heap.try_alloc(&mut mem, size).is_none(), "{size:#x}");
        }
    }

    /// A big block gets a range of its own; freed, the range serves another heap's big block or
    /// segment rather than staying with its heap. HeapSize works on it as on any block, and a
    /// shrink in place gives its whole pages past the new end back.
    #[test]
    fn big_blocks_return_to_the_pool() {
        let _turn = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        POOL.lock().unwrap().clear();
        let mut mem = Memory::leak_new(0x400_0000);
        mem.null_page = false;
        let mut m = runtime::Mappings::default();
        m.set_limit(0x400_0000);
        *crate::kernel32::mappings() = m;
        crate::kernel32::mappings().alloc("low".into(), 0x1000);
        let a = Core::create("a", 0x1000, 0x1000);
        let b = Core::create("b", 0x1000, 0x2000);
        let big = a.alloc(&mut mem, BIG + 0x2100);
        assert_eq!(big % 8, 0);
        assert_eq!(a.size(&mut mem, big), BIG + 0x2100);
        assert_eq!(a.big_blocks(), (1, BIG + 0x3000));
        mem[big..][..(BIG + 0x2100) as usize].fill(0x77);
        // Shrunk by two pages and a bit: two pages go back.
        a.shrink(&mut mem, big, BIG + 0x10);
        assert_eq!(a.size(&mut mem, big), BIG + 0x10);
        assert_eq!(a.big_blocks(), (1, BIG + 0x1000));
        assert_eq!(pool_stats(), (0x2000, 1));
        assert!(
            mem[big..][..(BIG + 0x10) as usize]
                .iter()
                .all(|&x| x == 0x77)
        );
        let small = a.alloc(&mut mem, 0x100);
        assert!(!(big..big + BIG).contains(&small));
        a.free(&mut mem, big);
        // Coalesced with the two pages given back before.
        assert_eq!(pool_stats(), (BIG + 0x3000, 1));
        assert_eq!(a.big_blocks(), (0, 0));
        // Another heap's big block takes the range, cleared.
        let again = b.alloc(&mut mem, BIG);
        assert_eq!(again, big);
        assert!(mem[again..][..BIG as usize].iter().all(|&x| x == 0));
        b.free(&mut mem, again);
        // And so does a segment, when a heap must grow for small blocks.
        let (before, _) = pool_stats();
        let mut blocks = vec![];
        while pool_stats().0 == before {
            blocks.push(b.alloc(&mut mem, 0x800));
        }
        // (The big block's range started large_align bytes before its data.)
        assert!(
            blocks
                .iter()
                .any(|&x| (big - Rounding::default().large_align()..big + BIG).contains(&x))
        );
        assert_eq!(pool_stats().0, before - 0x2000);
        // Heap stats count big blocks as reserved and in use.
        let c = b.alloc(&mut mem, BIG);
        let (size, free, _) = b.stats();
        assert!(size - free >= BIG);
        b.free(&mut mem, c);
        a.free(&mut mem, small);
    }
}
