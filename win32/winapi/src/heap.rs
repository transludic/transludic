//! Heap memory allocator. Used for win32 API HeapCreate() etc. implementation
//! and also for win32-visible allocations created by other calls (like in
//! DirectDraw).

use std::cell::RefCell;

use runtime::Memory;

/// A heap: blocks carved from segments of guest memory. It starts with one segment and, when
/// a block doesn't fit, maps another (at least `grow` bytes) wherever the guest memory has
/// room, so its reservation follows what the program uses rather than a guess made up front
/// (the guest memory's size, runtime GUEST_SIZE, must cover every heap's reservation).
#[derive(Default)]
pub struct Heap {
    /// The first segment's address, which is also the heap's handle.
    pub addr: u32,
    desc: String,
    grow: u32,
    segments: RefCell<Vec<std::ops::Range<u32>>>,
    freelist: RefCell<FreeList>,
}

impl Heap {
    /// A heap of one fixed range (no growth).
    pub fn new(addr: u32, size: u32) -> Self {
        Heap {
            addr,
            desc: String::new(),
            grow: 0,
            segments: RefCell::new(vec![addr..addr + size]),
            freelist: RefCell::new(FreeList::new(addr, size)),
        }
    }

    /// A heap mapped as `desc` with a first segment of `size` bytes, which grows by segments of
    /// at least `grow` bytes.
    pub fn create(desc: &str, size: u32, grow: u32) -> Self {
        let size = runtime::round_to_page(size.max(0x1000));
        let addr = crate::kernel32::mappings().alloc_heap(desc.into(), size);
        Heap {
            grow,
            desc: desc.into(),
            ..Heap::new(addr, size)
        }
    }

    pub fn alloc(&self, mem: &mut Memory, size: u32) -> u32 {
        self.try_alloc(mem, size).unwrap_or_else(|| {
            panic!(
                "heap {:#x} ({}) out of memory for {size:#x} bytes",
                self.addr, self.desc
            )
        })
    }

    /// `alloc`, or None when the heap is full and can't grow (malloc's NULL).
    pub fn try_alloc(&self, mem: &mut Memory, size: u32) -> Option<u32> {
        if let Some(addr) = self.freelist.borrow_mut().alloc(mem, size) {
            return Some(addr);
        }
        if self.grow == 0 {
            return None;
        }
        // A segment holding the block with its header and alignment, whatever the free list's
        // leftovers: blocks don't span segments unless they happen to be adjacent.
        let need = size.checked_add(4 + 2 * ALIGN)?;
        let seg = runtime::round_to_page(need.max(self.grow));
        let addr = {
            let mut mappings = crate::kernel32::mappings();
            if !mappings.has_room(seg) {
                log::warn!(
                    "heap {:#x} ({}): no guest memory left for a {} KB segment",
                    self.addr,
                    self.desc,
                    seg >> 10
                );
                return None;
            }
            mappings.alloc_heap(self.desc.clone(), seg)
        };
        log::info!(
            "heap {:#x} ({}): grew by {} KB at {addr:#x}",
            self.addr,
            self.desc,
            seg >> 10
        );
        self.segments.borrow_mut().push(addr..addr + seg);
        let mut freelist = self.freelist.borrow_mut();
        freelist.add_segment(mem, addr, seg);
        freelist.alloc(mem, size)
    }

    /// The size the block at `addr` was allocated with.
    #[allow(unused)]
    pub fn size(&self, mem: &mut Memory, addr: u32) -> u32 {
        let header = mem.read::<u32>(addr - 4) & !BINNED;
        (header & !SLACK) - 4 - (header & SLACK)
    }

    /// Bytes reserved (all segments), free (the free list and the bins), and the end of the
    /// highest block handed out (THESEUS_MEMSTAT, memstat.rs).
    pub fn stats(&self) -> (u32, u32, u32) {
        let f = self.freelist.borrow();
        let free = f.nodes.iter().map(|n| n.size).sum::<u32>()
            + f.bins.iter().map(|(s, v)| s * v.len() as u32).sum::<u32>();
        (f.size, free, f.top)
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

    /// What the heap was created as (for diagnostics).
    pub fn desc(&self) -> &str {
        &self.desc
    }

    /// Shrink the block at `addr` to `size` bytes where it is (HeapReAlloc's
    /// HEAP_REALLOC_IN_PLACE_ONLY, msvcrt's _expand): `size` must not exceed the block's
    /// current size. The header is rewritten so `size()` reports the new size, and the
    /// whole 8-byte units no longer needed go back to the free list.
    pub fn shrink(&self, mem: &mut Memory, addr: u32, size: u32) {
        let at = addr - 4;
        let old_block = mem.read::<u32>(at) & !BINNED & !SLACK;
        let new_block = (size + 4 + SLACK) & !SLACK;
        assert!(
            new_block <= old_block,
            "shrink to {size:#x} grows the block"
        );
        mem.write::<u32>(at, new_block | (new_block - 4 - size));
        if new_block < old_block {
            let tail = at + new_block;
            mem.write::<u32>(tail, old_block - new_block);
            self.freelist.borrow_mut().free(mem, tail + 4);
        }
    }

    pub fn free(&self, mem: &mut Memory, addr: u32) {
        let at = addr.wrapping_sub(4);
        if !self.segments.borrow().iter().any(|r| r.contains(&at)) {
            log::error!("free of addr not on heap");
            return;
        }
        self.freelist.borrow_mut().free(mem, addr);
    }
}

/// Free blocks sorted by address (coalesced), plus bins of recently freed small blocks by exact
/// size: programs free and allocate the same sizes over and over, and first-fit over a
/// fragmented list (and a linear search to free) was a few percent of a game's frame. Binned
/// blocks go back into the list when an allocation would otherwise fail.
#[derive(Default)]
struct FreeList {
    nodes: Vec<FreeNode>,
    bins: std::collections::HashMap<u32, Vec<u32>>,
    /// The heap's first address, its size (all segments), and the end of the highest block
    /// handed out so far, logged as it grows (for sizing the guest memory per program: runtime
    /// GUEST_SIZE).
    base: u32,
    size: u32,
    top: u32,
}

/// Largest block (with its header) kept in a bin.
const BIN_MAX: u32 = 1024;
/// Set in the size header of a block waiting in a bin, so that freeing it again is caught
/// (the sorted list catches that by address; a bin would hand the block out twice).
const BINNED: u32 = 1 << 31;
/// Blocks are 8-byte aligned, as 32-bit Windows heaps guarantee (before, the data of most
/// objects a program allocated sat at odd addresses): a block is its 4-byte size header, at
/// 4 mod 8, then the data, and block sizes are multiples of 8. The header's low bits hold the slack, the bytes beyond the
/// requested size, so that HeapSize is exact.
const ALIGN: u32 = 8;
const SLACK: u32 = ALIGN - 1;

impl FreeList {
    fn new(addr: u32, size: u32) -> Self {
        let start = addr + (4u32.wrapping_sub(addr) & SLACK);
        let size = (size - (start - addr)) & !SLACK;
        FreeList {
            nodes: vec![FreeNode { addr: start, size }],
            bins: Default::default(),
            base: addr,
            size,
            top: addr,
        }
    }

    /// Another range of the heap's: free, after the blocks' alignment.
    fn add_segment(&mut self, mem: &mut Memory, addr: u32, size: u32) {
        let start = addr + (4u32.wrapping_sub(addr) & SLACK);
        let size = (size - (start - addr)) & !SLACK;
        self.size += size;
        mem.write::<u32>(start, size);
        self.release(mem, start);
    }

    fn alloc(&mut self, mem: &mut Memory, requested: u32) -> Option<u32> {
        let size = requested.checked_add(4 + SLACK)? & !SLACK;
        let header = size | (size - 4 - requested);
        if let Some(addr) = self.bins.get_mut(&size).and_then(|b| b.pop()) {
            mem.write::<u32>(addr, header);
            return Some(addr + 4);
        }
        let i = match self.nodes.iter().position(|f| f.size >= size) {
            Some(i) => i,
            None if !self.bins.is_empty() => {
                for (_, addrs) in std::mem::take(&mut self.bins) {
                    for a in addrs {
                        let s = mem.read::<u32>(a) & !BINNED;
                        mem.write::<u32>(a, s);
                        self.release(mem, a);
                    }
                }
                return self.alloc(mem, requested);
            }
            None => return None,
        };
        let free = &mut self.nodes[i];
        let addr = free.addr;
        free.size -= size;
        free.addr += size;
        if free.size == 0 {
            self.nodes.remove(i);
        }
        let end = addr + size;
        if end > self.top {
            if (end >> 24) != (self.top >> 24) {
                log::info!(
                    "heap at {:#x}: in use up to {:#x} ({} MB reserved)",
                    self.base,
                    end,
                    self.size >> 20
                );
            }
            self.top = end;
            runtime::note_guest_top(end);
        }
        mem.write::<u32>(addr, header);
        Some(addr + 4)
    }

    fn free(&mut self, mem: &mut Memory, addr: u32) {
        let addr = addr - 4;
        let header = mem.read::<u32>(addr);
        if header & BINNED != 0 {
            log::warn!("ignoring double free");
            return;
        }
        let size = header & !SLACK;
        if size <= BIN_MAX {
            mem.write::<u32>(addr, size | BINNED);
            self.bins.entry(size).or_default().push(addr);
            return;
        }
        self.release(mem, addr);
    }

    /// Return the block with its header at `addr` to the sorted list, coalescing.
    fn release(&mut self, mem: &mut Memory, addr: u32) {
        let size = mem.read::<u32>(addr) & !SLACK;
        let insert_index = self.nodes.partition_point(|n| n.addr <= addr);
        if insert_index > 0 && self.nodes[insert_index - 1].range().contains(&addr) {
            // address is within already free block
            log::warn!("ignoring double free");
            return;
        }

        let mut joined = false;
        if insert_index > 0 {
            // Check if merging with earlier block.
            let prev_i = insert_index - 1;
            let prev = &mut self.nodes[prev_i];
            if prev.addr + prev.size == addr {
                prev.size += size;
                joined = true;
            }
        }

        if insert_index < self.nodes.len() {
            // Check if merging with later block.
            let next = &mut self.nodes[insert_index];
            if addr + size == next.addr {
                if joined {
                    let next_size = next.size;
                    let prev = &mut self.nodes[insert_index - 1];
                    prev.size += next_size;
                    self.nodes.remove(insert_index);
                } else {
                    next.addr -= size;
                    next.size += size;
                    joined = true;
                }
            }
        }

        if !joined {
            let free = FreeNode { addr, size };
            self.nodes.insert(insert_index, free);
        }
    }
}

/// Entry in the FreeList.
#[derive(Debug)]
struct FreeNode {
    addr: u32,
    size: u32,
}

impl FreeNode {
    fn range(&self) -> std::ops::Range<u32> {
        self.addr..self.addr + self.size
    }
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
        let heap = Heap::new(BASE - 4, HEAP_SIZE + 4);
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
        for n in &free.nodes {
            assert!(n.size > 0, "zero-size free region {n:?}");
            assert!(n.addr >= BASE, "region {n:?} below heap");
            assert!(
                n.addr + n.size <= BASE + HEAP_SIZE,
                "region {n:?} beyond heap"
            );
        }
        let mut prev: Option<&FreeNode> = None;
        for n in &free.nodes {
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

    /// A heap that runs out maps another segment (where the guest memory has room) and keeps
    /// handing out blocks; with no room left it fails like a full heap. The guest memory's
    /// mappings are global, so this is the only test using them.
    #[test]
    fn grows_by_segments() {
        let mut mem = Memory::leak_new(0x40_0000);
        mem.null_page = false;
        let mut m = runtime::Mappings::default();
        m.set_limit(0x40_0000);
        *crate::kernel32::mappings() = m;
        crate::kernel32::mappings().alloc("low".into(), 0x1000);
        let heap = Heap::create("test", 0x1000, 0x2000);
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
    }
}
