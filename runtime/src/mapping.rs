#[derive(Default, Clone)]
pub struct Mapping {
    pub desc: String,
    pub addr: u32,
    pub size: u32,
    // If true, created from a file section (not dynamically created)
    pub section: bool,
}

impl Mapping {
    pub fn range(&self) -> std::ops::Range<u32> {
        self.addr..self.addr + self.size
    }
    pub fn contains(&self, addr: u32) -> bool {
        self.range().contains(&addr)
    }
}

impl std::fmt::Debug for Mapping {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:08x} {} ({:#x} bytes)",
            self.addr, self.desc, self.size
        )
    }
}

#[derive(Debug, Default)]
pub struct Mappings {
    mappings: Vec<Mapping>,
    /// The guest memory's size, if set: no mapping may reach past it. Guest memory accesses
    /// aren't bounds checked (memory.rs), so on wasm one past the end would land in the host's
    /// own memory.
    limit: u32,
    /// The end of the highest mapping ever made: guest memory above it has never been handed
    /// out, so it still holds the zeros it started with.
    high: u32,
}

/// The lowest address a mapping placed anywhere gets (once something, the null page, is mapped):
/// Windows keeps the first 64 KB unallocated, so a "pointer" below it is an ordinal or a
/// resource ID (IS_INTRESOURCE) and never a real string.
pub const LOWEST_AUTO: u32 = 0x1_0000;

pub fn round_to_page(size: u32) -> u32 {
    (size + 0x1000 - 1) & !(0x1000 - 1)
}

impl Mappings {
    pub const fn new() -> Self {
        Mappings {
            mappings: Vec::new(),
            limit: 0,
            high: 0,
        }
    }

    /// Mappings within the first `limit` bytes only (the guest memory's size).
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit.min(u32::MAX as usize) as u32;
    }

    pub fn reserve(&mut self, mut mapping: Mapping) -> u32 {
        let index = self.insert_index(&mut mapping);
        let addr = mapping.addr;
        crate::note_guest_top(addr + mapping.size);
        self.high = self.high.max(addr + mapping.size);
        self.mappings.insert(index, mapping);
        return addr;
    }

    pub fn alloc(&mut self, desc: String, size: u32) -> u32 {
        let addr = self.alloc_heap(desc, size);
        crate::note_guest_top(addr + round_to_page(size));
        addr
    }

    /// As alloc, for a heap: its blocks count as in use (GUEST_TOP) as they're handed out
    /// (heap.rs), not the whole reservation.
    pub fn alloc_heap(&mut self, desc: String, size: u32) -> u32 {
        let size = round_to_page(size);
        let mut new_mapping = Mapping {
            desc,
            addr: 0,
            section: false,
            size,
        };

        let index = self.insert_index(&mut new_mapping);
        let addr = new_mapping.addr;
        self.high = self.high.max(addr + size);
        log::debug!("mapping {new_mapping:x?}");
        self.mappings.insert(index, new_mapping);
        return addr;
    }

    /// Guest memory from here up has never been mapped, so it is still zero (a mapping made
    /// there needn't clear it).
    pub fn never_mapped_from(&self) -> u32 {
        self.high
    }

    /// Reserve the `size` bytes at `addr` exactly (VirtualAlloc given an address), if they are
    /// free and inside the guest memory; false otherwise. With `guest-fold` the mapping is
    /// recorded where the range folds to (memory.rs fold), so no other mapping can fold onto it;
    /// addresses past the guest's size are fine as long as their fold is free.
    pub fn reserve_at(&mut self, desc: String, addr: u32, size: u32) -> bool {
        let size = round_to_page(size);
        let at = crate::fold(addr);
        if size == 0 || !crate::folds_contiguous(addr, size) {
            return false;
        }
        if self.limit != 0 && at as u64 + size as u64 > self.limit as u64 {
            return false;
        }
        if self
            .mappings
            .iter()
            .any(|m| m.addr < at + size && at < m.addr + m.size)
        {
            return false;
        }
        self.reserve(Mapping {
            desc,
            addr: at,
            size,
            section: false,
        });
        true
    }

    /// The mapping holding guest address `addr` (folded, with `guest-fold`).
    pub fn find(&self, addr: u32) -> Option<&Mapping> {
        let addr = crate::fold(addr);
        self.mappings.iter().find(|m| m.contains(addr))
    }

    /// Unmap the mapping at `addr` (folded, with `guest-fold`) described as `desc`; false if
    /// there's none.
    pub fn remove(&mut self, addr: u32, desc: &str) -> bool {
        let addr = crate::fold(addr);
        match self
            .mappings
            .iter()
            .position(|m| m.addr == addr && m.desc == desc)
        {
            Some(i) => {
                self.mappings.remove(i);
                true
            }
            None => false,
        }
    }

    /// Whether a mapping of `size` bytes fits (alloc would panic otherwise).
    pub fn has_room(&self, size: u32) -> bool {
        self.limit == 0 || self.largest_free().is_some_and(|(_, free)| free >= size)
    }

    /// The largest free range alloc can use, as (address, size), or None if nothing is free.
    /// alloc places nothing below LOWEST_AUTO, so neither does this (issue 907).
    pub fn largest_free(&self) -> Option<(u32, u32)> {
        let mut best: Option<(u32, u32)> = None;
        let mut prev_end = 0;
        let ends = self
            .mappings
            .iter()
            .map(|m| (m.addr, m.addr + m.size))
            .chain(std::iter::once((self.limit, self.limit)));
        for (start, end) in ends {
            let from = prev_end.max(LOWEST_AUTO);
            if start > from && best.is_none_or(|b| start - from > b.1) {
                best = Some((from, start - from));
            }
            prev_end = prev_end.max(end);
        }
        best
    }

    /// Choose the index into self.mappings to add this mapping, potentially assigning it an address.
    fn insert_index(&self, new_mapping: &mut Mapping) -> usize {
        let mut prev_end = 0;
        for (i, mapping) in self.mappings.iter().enumerate() {
            let space = mapping.addr - prev_end;
            if new_mapping.addr != 0 {
                if mapping.addr >= new_mapping.addr + new_mapping.size {
                    if space < new_mapping.size {
                        panic!("no space for {new_mapping:#x?}");
                    }
                    return i;
                }
            } else {
                // Placed anywhere: from LOWEST_AUTO up, as Windows hands out nothing in the
                // first 64 KB (a pointer there is an ordinal or a resource ID, IS_INTRESOURCE).
                let start = prev_end.max(LOWEST_AUTO);
                if mapping
                    .addr
                    .checked_sub(start)
                    .is_some_and(|space| space >= new_mapping.size)
                {
                    new_mapping.addr = start;
                    return i;
                }
            }
            prev_end = mapping.addr + mapping.size;
        }
        if new_mapping.addr != 0 {
            assert!(new_mapping.addr >= prev_end);
        } else if self.mappings.is_empty() {
            new_mapping.addr = prev_end;
        } else {
            new_mapping.addr = prev_end.max(LOWEST_AUTO);
        }
        if self.limit != 0 && new_mapping.addr as u64 + new_mapping.size as u64 > self.limit as u64
        {
            panic!(
                "out of guest memory: no room for {new_mapping:x?} below {:#x} (the guest memory's size, runtime GUEST_SIZE)",
                self.limit
            );
        }
        self.mappings.len()
    }

    pub fn dump(&self) {
        println!("{:#x?}", self.mappings);
    }

    pub fn vec(&self) -> &Vec<Mapping> {
        &self.mappings
    }

    pub fn from(mappings: Vec<Mapping>) -> Self {
        let high = mappings.iter().map(|m| m.addr + m.size).max().unwrap_or(0);
        Self {
            mappings,
            limit: 0,
            high,
        }
    }
}

#[cfg(test)]
mod lowest_auto_tests {
    use super::*;

    /// Past the null page and a fixed mapping in the first 64 KB, a mapping placed anywhere
    /// starts at LOWEST_AUTO, not in the gap below it; a fixed one there still goes where asked.
    #[test]
    fn nothing_placed_in_the_first_64k() {
        let mut m = Mappings::new();
        let fixed = |desc: &str, addr, size| Mapping {
            desc: desc.into(),
            addr,
            size,
            section: false,
        };
        m.reserve(fixed("null page", 0, 0x1000));
        m.reserve(fixed("vtables", 0x1000, 0x1000));
        m.reserve(fixed("image", 0x40_0000, 0x1000));
        assert_eq!(m.alloc("a".into(), 0x1000), LOWEST_AUTO);
        assert_eq!(m.alloc("b".into(), 0x1000), LOWEST_AUTO + 0x1000);
        m.reserve(fixed("low", 0x8000, 0x1000));
        // Too big for the space below the image: past it.
        assert_eq!(m.alloc("c".into(), 0x40_0000), 0x40_1000);
    }

    /// has_room counts only the space alloc uses, from LOWEST_AUTO up (issue 907): with
    /// 60 KB free below 64 KB and 4 KB above, a 8 KB mapping has no room.
    #[test]
    fn has_room_ignores_the_first_64k() {
        let mut m = Mappings::new();
        m.set_limit(0x1_2000);
        m.reserve(Mapping {
            desc: "null page".into(),
            addr: 0,
            size: 0x1000,
            section: false,
        });
        m.reserve(Mapping {
            desc: "image".into(),
            addr: LOWEST_AUTO,
            size: 0x1000,
            section: false,
        });
        assert!(!m.has_room(0x2000));
        assert!(m.has_room(0x1000));
        assert_eq!(m.alloc("a".into(), 0x1000), LOWEST_AUTO + 0x1000);
    }
}
