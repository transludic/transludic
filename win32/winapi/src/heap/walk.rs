// provenance-default: wine-informed dlls/ntdll/heap.c heap_walk, heap_walk_blocks; dlls/kernelbase/memory.c HeapWalk

//! HeapWalk: the heap's entries in Windows' order, one per call, the position being the entry
//! the caller passes back. Each segment is a region entry, then its blocks (busy ones, and each
//! run of adjacent free and binned blocks as one free entry, as Windows' coalesced free blocks),
//! then its uncommitted tail; big blocks come last. An LFH group's blocks are listed one by one
//! (Windows; Wine lists the group as one busy block, todo_wine in kernel32 tests heap.c 977-996).
//!
//! Commit: a segment whose last block is a free one reaching its end is committed up to the page
//! past that block's first 44 bytes (a fresh heap: its first page, 0x400 * sizeof(void *) as
//! heap.c 573 expects of Windows), the rest is the uncommitted range; the last free block's size
//! stops 32 bytes short of it (Wine's heap_walk_blocks; heap.c 595-598).

use runtime::Memory;

use super::lfh::GROUP_SLOTS;
use super::{BINNED, Heap, SLACK};

/// PROCESS_HEAP_REGION, PROCESS_HEAP_UNCOMMITTED_RANGE, PROCESS_HEAP_ENTRY_BUSY.
pub const REGION: u16 = 0x1;
pub const UNCOMMITTED: u16 = 0x2;
pub const BUSY: u16 = 0x4;
/// A free block's overhead as Windows reports it: 4 * sizeof(void *) (heap.c 591).
const FREE_OVERHEAD: u32 = 16;
/// A free LFH block's overhead: 2 * sizeof(void *) (heap.c 996).
const LFH_FREE_OVERHEAD: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NO_MORE_ITEMS: u32 = 259;

/// One PROCESS_HEAP_ENTRY: lpData, cbData, cbOverhead, iRegionIndex, wFlags and, for a region,
/// Region (dwCommittedSize, dwUnCommittedSize, lpFirstBlock, lpLastBlock).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkEntry {
    pub data: u32,
    pub size: u32,
    pub overhead: u8,
    pub region_index: u8,
    pub flags: u16,
    pub region: Option<[u32; 4]>,
}

impl WalkEntry {
    fn new(data: u32, size: u32, overhead: u32, region_index: u8, flags: u16) -> Self {
        WalkEntry {
            data,
            size,
            overhead: u8::try_from(overhead).unwrap_or(u8::MAX),
            region_index,
            flags,
            region: None,
        }
    }
}

/// A segment as the walk sees it.
struct Seg {
    start: u32,
    end: u32,
    /// Its first block's header.
    first: u32,
    /// The end of its blocks (the free list's span of it).
    blocks_end: u32,
    /// The end of its committed part.
    commit: u32,
}

impl Heap {
    fn walk_seg(&self, k: usize) -> Option<Seg> {
        let r = self.segments.borrow().get(k)?.clone();
        let f = self.freelist.borrow();
        let first = if r.contains(&f.first) {
            f.first
        } else {
            r.start.wrapping_add(4u32.wrapping_sub(r.start) & SLACK)
        };
        let blocks_end = first.wrapping_add(r.end.saturating_sub(first) & !SLACK);
        // The free node that ends the segment's blocks, if one does.
        let i = f.nodes.partition_point(|n| n.addr < blocks_end);
        let tail = i
            .checked_sub(1)
            .and_then(|j| f.nodes.get(j))
            .filter(|n| n.addr >= first && n.addr.saturating_add(n.size) == blocks_end);
        let commit = match tail {
            Some(n) => {
                runtime::round_to_page(n.addr.saturating_add(4 + 2 * FREE_OVERHEAD + 8)).min(r.end)
            }
            None => r.end,
        };
        Some(Seg {
            start: r.start,
            end: r.end,
            first,
            blocks_end,
            commit,
        })
    }

    fn walk_seg_index(&self, pred: impl Fn(&std::ops::Range<u32>) -> bool) -> Option<usize> {
        self.segments.borrow().iter().position(pred)
    }

    /// The free run's step at the header `h`: a free list node's size, or a binned block's;
    /// None for a block in use.
    fn walk_free_step(&self, mem: &Memory, h: u32) -> Option<u32> {
        let f = self.freelist.borrow();
        let i = f.nodes.partition_point(|n| n.addr < h);
        if let Some(n) = f.nodes.get(i).filter(|n| n.addr == h) {
            return Some(n.size);
        }
        let header = mem.read::<u32>(h);
        (header & BINNED != 0).then_some(header & !BINNED & !SLACK)
    }

    /// The end of the run of free and binned blocks starting at `h`.
    fn walk_run_end(&self, mem: &Memory, seg: &Seg, mut h: u32) -> u32 {
        while h < seg.blocks_end {
            match self.walk_free_step(mem, h) {
                Some(step) if step >= 8 => h = h.saturating_add(step),
                _ => break,
            }
        }
        h
    }

    fn walk_region(&self, k: usize) -> Option<WalkEntry> {
        let s = self.walk_seg(k)?;
        let mut e = WalkEntry::new(s.start, s.first.wrapping_sub(s.start), 0, 0, REGION);
        e.region = Some([
            s.commit.wrapping_sub(s.start),
            s.end.wrapping_sub(s.commit),
            s.first,
            s.end,
        ]);
        Some(e)
    }

    /// What follows segment `k`: the next segment's region, else the first big block.
    fn walk_after_segment(&self, mem: &Memory, k: usize) -> Result<WalkEntry, u32> {
        if let Some(e) = self.walk_region(k.saturating_add(1)) {
            return Ok(e);
        }
        let first = self.big.borrow().keys().next().copied();
        first
            .map(|a| self.walk_big(mem, a))
            .ok_or(ERROR_NO_MORE_ITEMS)
    }

    fn walk_big(&self, mem: &Memory, a: u32) -> WalkEntry {
        let header = mem.read::<u32>(a.wrapping_sub(4));
        let size = (header & !SLACK).saturating_sub((header & SLACK).saturating_add(4));
        WalkEntry::new(a, size, 0, 64, BUSY)
    }

    /// The entry for the block (or run) with its header at `h` in segment `k`, or what follows
    /// the segment's blocks when `h` is past them.
    fn walk_from(&self, mem: &Memory, k: usize, h: u32) -> Result<WalkEntry, u32> {
        let s = self.walk_seg(k).ok_or(ERROR_INVALID_PARAMETER)?;
        if h >= s.commit || h.saturating_add(8) > s.blocks_end {
            if s.commit < s.end {
                return Ok(WalkEntry::new(
                    s.commit,
                    s.end.saturating_sub(s.commit),
                    0,
                    0,
                    UNCOMMITTED,
                ));
            }
            return self.walk_after_segment(mem, k);
        }
        if self.walk_free_step(mem, h).is_some() {
            let end = self.walk_run_end(mem, &s, h);
            let data = h.wrapping_add(4);
            let size = if end > s.commit.saturating_sub(2 * FREE_OVERHEAD) {
                s.commit
                    .saturating_sub(2 * FREE_OVERHEAD)
                    .saturating_sub(data)
            } else {
                end.wrapping_sub(data)
            };
            return Ok(WalkEntry::new(data, size, FREE_OVERHEAD, 0, 0));
        }
        let data = h.wrapping_add(4);
        if self.lfh_group(data).is_some() {
            return self.walk_group(mem, k, data, 0);
        }
        let block = mem.read::<u32>(h) & !SLACK;
        if self.freelist.borrow().large.contains(&h) {
            // A large block: Windows' are regions of their own, reported with iRegionIndex 64
            // and no overhead (heap.c 720-723).
            return Ok(WalkEntry::new(
                data,
                self.size_of_block(mem, data),
                0,
                64,
                BUSY,
            ));
        }
        let size = self.size_of_block(mem, data);
        Ok(WalkEntry::new(
            data,
            size,
            block.saturating_sub(size),
            0,
            BUSY,
        ))
    }

    fn size_of_block(&self, mem: &Memory, addr: u32) -> u32 {
        let header = mem.read::<u32>(addr.wrapping_sub(4)) & !BINNED;
        let size = (header & !SLACK).saturating_sub((header & SLACK).saturating_add(4));
        size.saturating_sub(self.padding(addr))
    }

    /// The entry for LFH block `i` (or the first after it) of the group at `g`, or what
    /// follows the group.
    fn walk_group(&self, mem: &Memory, k: usize, g: u32, i: u32) -> Result<WalkEntry, u32> {
        let (slot, free, sizes) = self.lfh_group(g).ok_or(ERROR_INVALID_PARAMETER)?;
        if i >= GROUP_SLOTS {
            // The group is a block of the free list's: its header just before g.
            let block = mem.read::<u32>(g.wrapping_sub(4)) & !SLACK;
            return self.walk_from(mem, k, g.wrapping_sub(4).saturating_add(block.max(8)));
        }
        let data = g.wrapping_add(8).wrapping_add(i.wrapping_mul(slot));
        if free & super::lfh::bit(i) != 0 {
            return Ok(WalkEntry::new(
                data,
                slot.saturating_sub(LFH_FREE_OVERHEAD),
                LFH_FREE_OVERHEAD,
                0,
                0,
            ));
        }
        let size = sizes.get(i as usize).copied().unwrap_or(0);
        Ok(WalkEntry::new(
            data,
            size,
            slot.saturating_sub(size),
            0,
            BUSY,
        ))
    }

    /// Whether `addr` is the data address of a busy block of this heap: HeapValidate's check of
    /// one pointer. A freed block, an address inside a block and one of another heap are not. A
    /// big or LFH block is looked up in its own table; a block of the free list's in the busy
    /// index the free list keeps (built here once, with one walk of the heap, the first time a
    /// pointer of this heap is validated; then kept by alloc and free), so a debug CRT validating
    /// every free costs a lookup each, not a walk.
    // Wine: dlls/ntdll/heap.c heap_validate_ptr (find_subheap, then validate_used_block: the one
    // block's own header, never a walk of the heap)
    pub fn is_busy_block(&self, mem: &Memory, addr: u32) -> bool {
        if self.big.borrow().contains_key(&addr) {
            return true;
        }
        if let Some(live) = self.lfh_is_live(addr) {
            return live;
        }
        if !self.owns(addr) || !self.is_live(mem, addr) {
            return false;
        }
        if self.freelist.borrow().busy.is_none() {
            let index = self.busy_index(mem);
            self.freelist.borrow_mut().busy = Some(index);
        }
        self.freelist
            .borrow()
            .busy
            .as_ref()
            .is_some_and(|b| b.contains(&addr))
    }

    /// The data addresses of every busy block of the free list's (HeapWalk's BUSY entries that
    /// are neither big nor LFH blocks).
    fn busy_index(&self, mem: &Memory) -> std::collections::BTreeSet<u32> {
        let mut index = std::collections::BTreeSet::new();
        // Bounded by the entries the heap's bytes can hold (each is at least 8 bytes, a few more
        // per segment for its region entries): a corrupt header mustn't spin.
        let bytes: u64 = self
            .segments
            .borrow()
            .iter()
            .map(|r| u64::from(r.end.saturating_sub(r.start)))
            .chain(
                self.big
                    .borrow()
                    .values()
                    .map(|r| u64::from(r.end.saturating_sub(r.start))),
            )
            .fold(0u64, u64::saturating_add);
        let regions = (self.segments.borrow().len() as u64).saturating_add(1);
        let cap = (bytes >> 3).saturating_add(regions.saturating_mul(4));
        let mut entry = self.walk(mem, 0, 0);
        for _ in 0..cap {
            let Ok(e) = entry else {
                break;
            };
            if e.flags & BUSY != 0
                && !self.big.borrow().contains_key(&e.data)
                && self.lfh_is_live(e.data).is_none()
            {
                index.insert(e.data);
            }
            entry = self.walk(mem, e.data, e.flags);
        }
        index
    }

    /// HeapWalk: the entry after the one at `data` with `flags` (data 0: the first), or
    /// Err(Win32 error): ERROR_NO_MORE_ITEMS past the last, ERROR_INVALID_PARAMETER for a
    /// position that isn't an entry of this heap.
    // Wine: dlls/ntdll/heap.c heap_walk (STATUS_NO_MORE_ENTRIES, STATUS_INVALID_PARAMETER)
    pub fn walk(&self, mem: &Memory, data: u32, flags: u16) -> Result<WalkEntry, u32> {
        if data == 0 {
            return self.walk_region(0).ok_or(ERROR_NO_MORE_ITEMS);
        }
        if flags & REGION != 0 {
            let k = self
                .walk_seg_index(|r| r.start == data)
                .ok_or(ERROR_INVALID_PARAMETER)?;
            let s = self.walk_seg(k).ok_or(ERROR_INVALID_PARAMETER)?;
            return self.walk_from(mem, k, s.first);
        }
        if self.big.borrow().contains_key(&data) {
            let next = self
                .big
                .borrow()
                .range(data.saturating_add(1)..)
                .next()
                .map(|(&a, _)| a);
            return next
                .map(|a| self.walk_big(mem, a))
                .ok_or(ERROR_NO_MORE_ITEMS);
        }
        if flags & UNCOMMITTED != 0 {
            let k = self
                .walk_seg_index(|r| r.contains(&data))
                .ok_or(ERROR_INVALID_PARAMETER)?;
            return self.walk_after_segment(mem, k);
        }
        let h = data.wrapping_sub(4);
        let k = self
            .walk_seg_index(|r| r.contains(&h))
            .ok_or(ERROR_INVALID_PARAMETER)?;
        if let Some((g, i)) = self.lfh_find(data) {
            let i = i.ok_or(ERROR_INVALID_PARAMETER)?;
            return self.walk_group(mem, k, g, i.saturating_add(1));
        }
        let s = self.walk_seg(k).ok_or(ERROR_INVALID_PARAMETER)?;
        let next = match self.walk_free_step(mem, h) {
            Some(_) => self.walk_run_end(mem, &s, h),
            None => {
                let block = mem.read::<u32>(h) & !SLACK;
                if block < 8 {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                h.saturating_add(block)
            }
        };
        self.walk_from(mem, k, next)
    }
}
