// provenance-default: wine-informed dlls/ntdll/heap.c (bins, groups, bin_try_enable, RtlSetHeapInformation)

//! The low-fragmentation heap (LFH) front end of HeapCreate's growable heaps, as Wine's: each
//! size's allocations and frees are counted, and once a size is in heavy use (Wine's
//! bin_try_enable rules) its blocks come from groups of GROUP_SLOTS equal blocks, each group one
//! block of the heap's free list; the heap then reports HeapCompatibilityInformation 2. HeapWalk
//! lists a group's blocks one by one, as Windows does (Wine lists the group as one block: a
//! todo_wine in kernel32 tests heap.c 977-996).
//!
//! A group's blocks are laid out as the free list's (a 4-byte header, then the aligned data): the
//! group's data is aligned too, block i's data at data + alignment + i * slot, its header just
//! before. The headers hold
//! the slot size; the size each block was allocated with is kept in the group (HeapSize).

use std::collections::{BTreeMap, BTreeSet};

use runtime::Memory;

use crate::fxhash::FxHashMap;

use super::{BINNED, Core, Rounding};

/// Blocks in a group (Wine: GROUP_BLOCK_COUNT, the bits of free_bits less GROUP_FLAG_FREE).
pub(super) const GROUP_SLOTS: u32 = 31;
const ALL_FREE: u32 = (1 << GROUP_SLOTS) - 1;
/// Windows' LFH serves blocks under 16 KB (Wine's bins go to 32 KB): bigger ones come from the
/// free list.
const LFH_MAX_BLOCK: u32 = 0x4000;
/// Wine's bins: BLOCK_SIZE_BIN_COUNT (0x80 bins of up to BIN_SIZE_MAX bytes, and one past it).
const BIN_COUNT: usize = 0x81;

pub(super) struct Group {
    /// Each block's size with its header (a multiple of the heap's alignment).
    pub slot: u32,
    /// Bit i set: block i is free.
    pub free: u32,
    /// The size each live block was allocated with.
    pub sizes: [u32; GROUP_SLOTS as usize],
}

/// The bit of block `i` in a group's free bits (0 past the group).
pub(super) fn bit(i: u32) -> u32 {
    1u32.checked_shl(i).unwrap_or(0) & ALL_FREE
}

impl Group {
    /// The group's bytes from its data address (`backend_alloc`'s block).
    fn bytes(&self, rounding: Rounding) -> u32 {
        group_bytes(self.slot, rounding)
    }

    /// Block i's data address in the group at `g`.
    fn block(&self, g: u32, i: u32, rounding: Rounding) -> u32 {
        g.wrapping_add(rounding.align())
            .wrapping_add(i.wrapping_mul(self.slot))
    }
}

/// The bytes a group of `slot`-byte blocks takes from its data address.
fn group_bytes(slot: u32, rounding: Rounding) -> u32 {
    GROUP_SLOTS
        .saturating_mul(slot)
        .saturating_add(header_offset(rounding))
}

/// Where the first block's header is in a group's data: just below the first aligned block.
fn header_offset(rounding: Rounding) -> u32 {
    rounding.align().wrapping_sub(4)
}

#[derive(Default, Clone, Copy)]
struct Bin {
    alloc: u32,
    freed: u32,
    enabled: bool,
}

#[derive(Default)]
pub(super) struct Lfh {
    bins: Vec<Bin>,
    /// The groups by their data address.
    pub groups: BTreeMap<u32, Group>,
    /// By slot size, the groups with a free block.
    /// Slot sizes are aligned and bounded by LFH_MAX_BLOCK. Keep the
    /// ordered set for each size so the same group is selected on reuse.
    open: FxHashMap<u32, BTreeSet<u32>>,
}

/// Wine's bin for a request of `size` bytes: BLOCK_SIZE_BIN of heap_get_block_size's block
/// (the size, at least 8, with the 8-byte header, 8-aligned).
// Wine: dlls/ntdll/heap.c BIN_SIZE_MIN_*, BIN_SIZE_STEP_*, BLOCK_SIZE_BIN, heap_get_block_size
fn wine_bin(size: u32) -> usize {
    let block = u64::from(size.max(8)).saturating_add(15) & !7;
    if block > 0x8000 {
        return 0x80;
    }
    let mut min = 0x4000u64;
    for n in (1..8usize).rev() {
        if block > min {
            let i = block
                .saturating_sub(min.saturating_add(1))
                .checked_div(min >> 4)
                .unwrap_or(0) as usize;
            return (n << 4).saturating_add(i);
        }
        min >>= 1;
    }
    (block.saturating_sub(1) >> 4) as usize
}

/// Wine's BLOCK_BIN_SIZE: the largest block of `bin`.
fn wine_bin_size(bin: usize) -> u64 {
    if bin >= 0x80 {
        return u64::MAX;
    }
    let (n, i) = (bin >> 4, (bin & 0xf) as u64);
    let (min, step) = if n == 0 {
        (0, 16)
    } else {
        let min = 0x100u64 << (n.saturating_sub(1) & 7);
        (min, min >> 4)
    };
    min.saturating_add(i.saturating_add(1).saturating_mul(step))
}

impl Core {
    /// HeapCreate's flags that matter after: HEAP_NO_SERIALIZE (no LFH, and HeapSetInformation
    /// can't turn it on). A growable heap without it gets the LFH front end (Wine: RtlCreateHeap
    /// allocates heap->bins for HEAP_GROWABLE heaps), as the reported Windows version has it:
    /// Vista and later turn it on by allocation pattern; 2000/XP only once HeapSetInformation
    /// sets HeapCompatibilityInformation 2 (MS docs, HeapSetInformation: "Windows XP and Windows
    /// Server 2003: the LFH is enabled only if it is set"); 9x has none.
    pub fn with_create_flags(mut self, no_serialize: bool) -> Self {
        const VER_PLATFORM_WIN32_NT: u32 = 2;
        let v = crate::kernel32::osversion::rtl_version();
        let nt = v.platform == VER_PLATFORM_WIN32_NT;
        self.no_serialize = no_serialize;
        self.lfh_opt_in = v.major < 6;
        self.lfh = (self.growable() && !no_serialize && nt).then(Default::default);
        self
    }

    /// Whether `addr` is a block of an LFH group (tests).
    #[cfg(test)]
    pub fn in_lfh_group(&self, addr: u32) -> bool {
        self.lfh_find(addr).is_some_and(|(_, i)| i.is_some())
    }

    /// HeapQueryInformation(HeapCompatibilityInformation).
    pub fn compat_info(&self) -> u32 {
        self.compat.get()
    }

    /// HeapSetInformation(HeapCompatibilityInformation): Err(Win32 error) as Wine's
    /// RtlSetHeapInformation: HEAP_NO_SERIALIZE heaps refuse (ERROR_INVALID_PARAMETER), values
    /// other than 0 and 2 fail, and once set it can't change (ERROR_GEN_FAILURE). Setting 2
    /// doesn't start the LFH: that waits for the allocations (heap.c 939-957).
    // Wine: dlls/ntdll/heap.c RtlSetHeapInformation (STATUS_INVALID_PARAMETER, STATUS_UNSUCCESSFUL)
    pub fn set_compat_info(&self, value: u32) -> Result<(), u32> {
        if self.no_serialize {
            return Err(87); // ERROR_INVALID_PARAMETER
        }
        if (value != 0 && value != 2) || self.compat.get() != 0 {
            return Err(31); // ERROR_GEN_FAILURE
        }
        self.compat.set(value);
        Ok(())
    }

    /// Count an allocation (or free) of `size` bytes outside the groups, and start the LFH for
    /// its bin when that bin is in heavy use.
    // Wine: dlls/ntdll/heap.c RtlAllocateHeap, RtlFreeHeap (count_alloc, count_freed),
    // bin_try_enable
    pub(super) fn lfh_count(&self, size: u32, alloc: bool) {
        let Some(lfh) = &self.lfh else {
            return;
        };
        let mut lfh = lfh.borrow_mut();
        if lfh.bins.is_empty() {
            lfh.bins = vec![Bin::default(); BIN_COUNT];
        }
        let b = wine_bin(size);
        let Some(bin) = lfh.bins.get_mut(b) else {
            return;
        };
        if !alloc {
            bin.freed = bin.freed.wrapping_add(1);
            return;
        }
        bin.alloc = bin.alloc.wrapping_add(1);
        // Count requests before an XP heap opts in, but defer the threshold
        // checks until HeapSetInformation can actually enable a bin.
        if bin.enabled || (self.lfh_opt_in && self.compat.get() != 2) {
            return;
        }
        let used = u64::from(bin.alloc.wrapping_sub(bin.freed));
        let enable = (b == 0 && bin.alloc > 0x10)
            || (b < 0x30 && bin.alloc > 0x800)
            || (b < 0x30 && used > 0x10)
            || used > 0x40_0000u64.checked_div(wine_bin_size(b)).unwrap_or(0);
        if enable {
            bin.enabled = true;
            if self.compat.get() == 0 {
                self.compat.set(2);
            }
        }
    }

    /// A block of `size` bytes from a group, when the LFH serves its bin; None otherwise (or when
    /// no group could be made).
    pub(super) fn lfh_alloc(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        let lfh = self.lfh.as_ref()?;
        let slot = self.rounding.round_up(size)?;
        if slot > LFH_MAX_BLOCK {
            return None;
        }
        let open = {
            let l = lfh.borrow();
            if !l.bins.get(wine_bin(size)).is_some_and(|b| b.enabled) {
                return None;
            }
            l.open.get(&slot).and_then(|s| s.first().copied())
        };
        let g = match open {
            Some(g) => g,
            None => {
                let g = self.backend_alloc(mem, group_bytes(slot, self.rounding))?;
                let first = g.wrapping_add(header_offset(self.rounding));
                for i in 0..GROUP_SLOTS {
                    mem.write::<u32>(first.wrapping_add(i.wrapping_mul(slot)), slot);
                }
                let mut l = lfh.borrow_mut();
                l.groups.insert(
                    g,
                    Group {
                        slot,
                        free: ALL_FREE,
                        sizes: [0; GROUP_SLOTS as usize],
                    },
                );
                l.open.entry(slot).or_default().insert(g);
                g
            }
        };
        let mut l = lfh.borrow_mut();
        let group = l.groups.get_mut(&g)?;
        let i = group.free.trailing_zeros();
        group.free &= !bit(i);
        if let Some(s) = group.sizes.get_mut(i as usize) {
            *s = size;
        }
        let full = group.free == 0;
        let addr = group.block(g, i, self.rounding);
        if full && let Some(s) = l.open.get_mut(&slot) {
            s.remove(&g);
        }
        Some(addr)
    }

    /// The group holding `addr` and the index of the block whose data `addr` is (None when it
    /// is inside the group but not a block's data address).
    pub(super) fn lfh_find(&self, addr: u32) -> Option<(u32, Option<u32>)> {
        // Enabling the first bin sets compatibility 2. It can never go back
        // to 0, so 0 also rules out every group.
        if self.compat.get() != 2 {
            return None;
        }
        let l = self.lfh.as_ref()?.borrow();
        let (&g, group) = l.groups.range(..=addr).next_back()?;
        if addr >= g.saturating_add(group.bytes(self.rounding)) {
            return None;
        }
        let off = addr.wrapping_sub(g);
        let rel = off.checked_sub(self.rounding.align());
        let i = rel
            .filter(|&r| r.checked_rem(group.slot) == Some(0))
            .and_then(|r| r.checked_div(group.slot));
        Some((g, i))
    }

    /// Whether `addr` is a live LFH block; None when it isn't in a group.
    pub(super) fn lfh_is_live(&self, addr: u32) -> Option<bool> {
        let (g, i) = self.lfh_find(addr)?;
        let l = self.lfh.as_ref()?.borrow();
        Some(i.is_some_and(|i| l.groups.get(&g).is_some_and(|gr| gr.free & bit(i) == 0)))
    }

    /// The size the LFH block at `addr` was allocated with; None when it isn't one.
    pub(super) fn lfh_size(&self, addr: u32) -> Option<u32> {
        let (g, i) = self.lfh_find(addr)?;
        let l = self.lfh.as_ref()?.borrow();
        l.groups.get(&g)?.sizes.get(i? as usize).copied()
    }

    /// Resize the LFH block at `addr` to `size` bytes where it is: Some(true) when the size fits
    /// its slot, Some(false) when it doesn't (the block is left as it was), None when `addr`
    /// isn't an LFH block.
    pub(super) fn lfh_resize(&self, addr: u32, size: u32) -> Option<bool> {
        let (g, i) = self.lfh_find(addr)?;
        let i = i?;
        let mut l = self.lfh.as_ref()?.borrow_mut();
        let group = l.groups.get_mut(&g)?;
        if size.checked_add(4).is_none_or(|n| n > group.slot) {
            return Some(false);
        }
        if let Some(s) = group.sizes.get_mut(i as usize) {
            *s = size;
        }
        Some(true)
    }

    /// Free the LFH block at `addr`: true when `addr` is in a group (freed if it was a live
    /// block). A group left with no live block stays for the next allocations unless the slot
    /// size has another such group, as Wine keeps a fully freed group in its bin (one per CPU
    /// affinity there; here one per size), and is given back to the free list otherwise.
    // Wine: dlls/ntdll/heap.c heap_free_block_lfh, heap_release_bin_group, group_release
    pub(super) fn lfh_free(&self, mem: &mut Memory, addr: u32) -> bool {
        let Some((g, i)) = self.lfh_find(addr) else {
            return false;
        };
        let Some(lfh) = &self.lfh else {
            return false;
        };
        let release = {
            let mut l = lfh.borrow_mut();
            let Lfh { groups, open, .. } = &mut *l;
            let Some(group) = groups.get_mut(&g) else {
                return false;
            };
            let Some(i) = i.filter(|&i| group.free & bit(i) == 0) else {
                log::warn!(
                    "heap {:#x}: free of {addr:#x}, not a live LFH block",
                    self.addr
                );
                return true;
            };
            group.free |= bit(i);
            if let Some(s) = group.sizes.get_mut(i as usize) {
                *s = 0;
            }
            let (slot, empty) = (group.slot, group.free == ALL_FREE);
            let open = open.entry(slot).or_default();
            open.insert(g);
            let other_empty = empty
                && open
                    .iter()
                    .any(|&o| o != g && groups.get(&o).is_some_and(|x| x.free == ALL_FREE));
            if other_empty {
                open.remove(&g);
                groups.remove(&g);
            }
            other_empty.then_some(slot)
        };
        if let Some(slot) = release {
            // The group's block headers read as freed: a stale HeapFree (or HeapSize...) of one
            // of its blocks then fails as a double free does, rather than freeing a block inside
            // the freed group (overlapping blocks, issue 1813).
            let first = g.wrapping_add(header_offset(self.rounding));
            for i in 0..GROUP_SLOTS {
                mem.write::<u32>(first.wrapping_add(i.wrapping_mul(slot)), BINNED);
            }
            let header = mem.read(g.wrapping_sub(4));
            self.backend_free(mem, g, header, None);
        }
        true
    }

    /// `live` (data addresses of the free list's live blocks) with each LFH group replaced by
    /// its live blocks.
    pub(super) fn lfh_expand_live(&self, live: Vec<u32>) -> Vec<u32> {
        let Some(lfh) = &self.lfh else {
            return live;
        };
        let l = lfh.borrow();
        if l.groups.is_empty() {
            return live;
        }
        let mut out = Vec::with_capacity(live.len());
        for a in live {
            match l.groups.get(&a) {
                Some(group) => out.extend(
                    (0..GROUP_SLOTS)
                        .filter(|&i| group.free & bit(i) == 0)
                        .map(|i| group.block(a, i, self.rounding)),
                ),
                None => out.push(a),
            }
        }
        out
    }

    /// The group whose data starts at `g` (a block of the free list's): its slot size, free
    /// bits and sizes, for HeapWalk.
    pub(super) fn lfh_group(&self, g: u32) -> Option<(u32, u32, [u32; GROUP_SLOTS as usize])> {
        let l = self.lfh.as_ref()?.borrow();
        let group = l.groups.get(&g)?;
        Some((group.slot, group.free, group.sizes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_survive_lfh_opt_in() {
        let mut mem = Memory::leak_new(0x20000);
        let mut h = Core::new(0x10000, 0x10000);
        h.lfh = Some(Default::default());
        h.lfh_opt_in = true;
        // The first bin enables after 16 requests, but never before opt-in.
        for _ in 0..24 {
            let p = h.alloc(&mut mem, 8);
            assert_eq!(h.compat_info(), 0);
            assert!(h.is_live(&mem, p));
            h.free(&mut mem, p);
        }
        h.set_compat_info(2).unwrap();
        let a = h.alloc(&mut mem, 8);
        let b = h.alloc(&mut mem, 8);
        assert!(!h.in_lfh_group(a));
        assert!(h.in_lfh_group(b));
        assert!(h.is_live(&mem, b));
        h.free(&mut mem, b);
        assert!(!h.is_live(&mem, b));
        assert!(h.set_compat_info(0).is_err());
    }

    #[test]
    fn first_enabled_bin_activates_groups_automatically() {
        let mut mem = Memory::leak_new(0x20000);
        let mut h = Core::new(0x10000, 0x10000);
        h.lfh = Some(Default::default());
        for _ in 0..16 {
            let p = h.alloc(&mut mem, 8);
            h.free(&mut mem, p);
            assert_eq!(h.compat_info(), 0);
        }
        let first = h.alloc(&mut mem, 8);
        assert_eq!(h.compat_info(), 2);
        assert!(!h.in_lfh_group(first));
        assert!(h.in_lfh_group(h.alloc(&mut mem, 8)));
    }

    #[test]
    fn open_groups_are_ordered_and_separated_by_slot_size() {
        let mut mem = Memory::leak_new(0x20000);
        let mut h = Core::new(0x10000, 0x10000);
        h.lfh = Some(Default::default());
        let mut first = Vec::new();
        for size in [8, 24] {
            // 17 live backend allocations enable this bin. Fill one
            // group, then leave two groups with free slots.
            for _ in 0..17 {
                h.alloc(&mut mem, size);
            }
            let a = h.alloc(&mut mem, size);
            assert!(h.in_lfh_group(a));
            let mut last = a;
            for _ in 1..=GROUP_SLOTS {
                last = h.alloc(&mut mem, size);
            }
            // (The second group's: opened after the first one's, it still comes second.)
            assert_ne!(h.lfh_find(a).map(|f| f.0), h.lfh_find(last).map(|f| f.0));
            h.free(&mut mem, a);
            h.free(&mut mem, last);
            first.push((size, a));
        }
        for (size, a) in first {
            assert_eq!(h.alloc(&mut mem, size), a);
        }
    }

    /// Wine's BLOCK_SIZE_BIN C_ASSERTs (dlls/ntdll/heap.c 239-246), on block sizes: a request
    /// of n bytes is the block max(n, 8) + 8.
    #[test]
    fn wine_bins() {
        assert_eq!(wine_bin(0), 0); // block 0x10
        assert_eq!(wine_bin(9), 1); // block 0x18 (0x11 and up)
        assert_eq!(wine_bin(0x8000 - 8), 0x7f); // BIN_SIZE_MAX
        assert_eq!(wine_bin(0x8000 - 7), 0x80);
        assert_eq!(wine_bin_size(0), 0x10);
        assert_eq!(wine_bin_size(0x7f), 0x8000);
    }
}
