//! The free list's nodes: the heap's free ranges, sorted by address, no two adjacent (the free
//! list coalesces them).
//!
//! That order holds while the program keeps to its blocks. It can break without any header being
//! overwritten: HeapFree of a pointer into the middle of a live block is accepted when the four
//! bytes before it read as a header (a range inside the block joins the list), and once the
//! block itself is free, an allocation from it can leave its rest starting past that range.
//! Searches by address then differ from a search of one sorted array of the same nodes; the
//! list stays whole, and the first fit stays the lowest index that fits.
//!
//! They are kept in chunks of up to CHUNK nodes, each chunk with its first address and a bound
//! on its sizes beside it: finding the node at an address, the lowest node that fits a size
//! (the free list is first-fit by address), inserting and removing all touch one chunk and the
//! two small side arrays, where one sorted array of every node was searched from its start for
//! a fit and shifted on every insert and remove (thousands of nodes in a program whose blocks
//! are just over the bins' sizes).

/// A free range: `size` bytes at `addr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FreeNode {
    pub addr: u32,
    pub size: u32,
}

impl FreeNode {
    pub fn range(&self) -> std::ops::Range<u32> {
        self.addr..self.addr.saturating_add(self.size)
    }
}

/// Where a node is, or the end (past the last node). A position is good until the next `insert`
/// or `remove`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pos {
    /// The chunk (the number of chunks, at the end), and the node's index in it.
    chunk: usize,
    at: usize,
}

/// The most nodes in a chunk: a full one is split in two.
const CHUNK: usize = 64;
/// A chunk with fewer nodes (a quarter of CHUNK) joins the next one when the two fit in MERGED
/// (half of it).
const SPARSE: usize = 16;
const MERGED: usize = 32;

#[derive(Default)]
pub(super) struct Nodes {
    /// The nodes by ascending address: no chunk is empty.
    chunks: Vec<Vec<FreeNode>>,
    /// Each chunk's first node's address.
    firsts: Vec<u32>,
    /// A size no node of the chunk exceeds: raised with its nodes, brought down to the largest
    /// only when a search for a fit goes through the chunk and finds none.
    bounds: Vec<u32>,
    len: usize,
}

impl Nodes {
    pub fn len(&self) -> usize {
        self.len
    }

    /// The nodes, by ascending address.
    pub fn iter(&self) -> impl Iterator<Item = &FreeNode> {
        self.chunks.iter().flatten()
    }

    fn end(&self) -> Pos {
        Pos {
            chunk: self.chunks.len(),
            at: 0,
        }
    }

    /// The first node that isn't `before` (they come first, in address order): the end when
    /// every node is.
    #[inline]
    fn bound(&self, before: impl Fn(u32) -> bool) -> Pos {
        // The node is in the last chunk that starts `before`, or is the next chunk's first.
        let after = self.firsts.partition_point(|&a| before(a));
        if let Some(chunk) = after.checked_sub(1)
            && let Some(nodes) = self.chunks.get(chunk)
        {
            let at = nodes.partition_point(|n| before(n.addr));
            if at < nodes.len() {
                return Pos { chunk, at };
            }
        }
        Pos {
            chunk: after,
            at: 0,
        }
    }

    /// The first node at `addr` or above (the end when there is none).
    #[inline]
    pub fn lower_bound(&self, addr: u32) -> Pos {
        self.bound(|a| a < addr)
    }

    /// The first node above `addr` (the end when there is none).
    #[inline]
    pub fn upper_bound(&self, addr: u32) -> Pos {
        self.bound(|a| a <= addr)
    }

    /// The node at `pos`; None at the end.
    #[inline]
    pub fn get(&self, pos: Pos) -> Option<FreeNode> {
        self.chunks.get(pos.chunk)?.get(pos.at).copied()
    }

    /// The position before `pos`; None at the first node.
    #[inline]
    pub fn prev(&self, pos: Pos) -> Option<Pos> {
        if let Some(at) = pos.at.checked_sub(1) {
            return Some(Pos {
                chunk: pos.chunk,
                at,
            });
        }
        let chunk = pos.chunk.checked_sub(1)?;
        let at = self.chunks.get(chunk)?.len().checked_sub(1)?;
        Some(Pos { chunk, at })
    }

    /// The position after the node at `pos`.
    #[inline]
    pub fn next(&self, pos: Pos) -> Pos {
        let Some(nodes) = self.chunks.get(pos.chunk) else {
            return self.end();
        };
        let at = pos.at.saturating_add(1);
        if at < nodes.len() {
            Pos {
                chunk: pos.chunk,
                at,
            }
        } else {
            Pos {
                chunk: pos.chunk.saturating_add(1),
                at: 0,
            }
        }
    }

    /// The node that starts at `addr`.
    #[inline]
    pub fn starting_at(&self, addr: u32) -> Option<(Pos, FreeNode)> {
        let pos = self.lower_bound(addr);
        self.get(pos).filter(|n| n.addr == addr).map(|n| (pos, n))
    }

    /// The node `addr` is inside of.
    #[inline]
    pub fn containing(&self, addr: u32) -> Option<FreeNode> {
        // The last node at or below `addr`: in the last chunk that starts at or below it. (Every
        // HeapFree asks, mostly of a list of one chunk.)
        let chunk = match self.firsts.as_slice() {
            [_] => 0,
            firsts => firsts.partition_point(|&a| a <= addr).checked_sub(1)?,
        };
        let nodes = self.chunks.get(chunk)?;
        let at = nodes.partition_point(|n| n.addr <= addr).checked_sub(1)?;
        nodes.get(at).copied().filter(|n| n.range().contains(&addr))
    }

    /// Fast path: carve `size` bytes from the front of the lowest-address free node when it
    /// fits. Exact equivalent of `first_fit(size, |_| true)` when no alignment pad is needed:
    /// shrinking node 0 never raises chunk 0's size bound.
    #[inline(always)]
    pub fn carve_front(&mut self, size: u32) -> Option<u32> {
        let chunk = self.chunks.first_mut()?;
        let node = chunk.first_mut()?;
        if node.size < size {
            return None;
        }
        let addr = node.addr;
        if node.size > size {
            node.addr = addr.wrapping_add(size);
            node.size = node.size.wrapping_sub(size);
            if let Some(first) = self.firsts.first_mut() {
                *first = node.addr;
            }
            return Some(addr);
        }
        self.remove(Pos { chunk: 0, at: 0 });
        Some(addr)
    }

    /// The lowest node `fits` accepts, of those `size` bytes or larger.
    #[inline]
    pub fn first_fit(
        &mut self,
        size: u32,
        fits: impl Fn(&FreeNode) -> bool,
    ) -> Option<(Pos, FreeNode)> {
        // One chunk (a heap with few free ranges, which most are): no bound to consult.
        if let [nodes] = self.chunks.as_slice() {
            let at = nodes.iter().position(|n| n.size >= size && fits(n))?;
            return Some((Pos { chunk: 0, at }, *nodes.get(at)?));
        }
        let mut chunk = 0usize;
        loop {
            // The next chunk that may hold a node this large.
            let skip = self.bounds.get(chunk..)?.iter().position(|&b| b >= size)?;
            chunk = chunk.saturating_add(skip);
            let nodes = self.chunks.get(chunk)?;
            if let Some(at) = nodes.iter().position(|n| n.size >= size && fits(n)) {
                return Some((Pos { chunk, at }, *nodes.get(at)?));
            }
            // None: every node was looked at, so the bound can be exact.
            let largest = nodes.iter().map(|n| n.size).max().unwrap_or(0);
            if let Some(bound) = self.bounds.get_mut(chunk) {
                *bound = largest;
            }
            chunk = chunk.saturating_add(1);
        }
    }

    /// Replace the node at `pos` (its neighbours' order kept: the caller's to see to).
    #[inline]
    pub fn set(&mut self, pos: Pos, node: FreeNode) {
        let Some(n) = self
            .chunks
            .get_mut(pos.chunk)
            .and_then(|nodes| nodes.get_mut(pos.at))
        else {
            return;
        };
        *n = node;
        self.note(pos, node);
    }

    /// Keep the chunk's first address and size bound right for `node`, now at `pos`.
    #[inline]
    fn note(&mut self, pos: Pos, node: FreeNode) {
        if pos.at == 0
            && let Some(first) = self.firsts.get_mut(pos.chunk)
        {
            *first = node.addr;
        }
        if let Some(bound) = self.bounds.get_mut(pos.chunk)
            && node.size > *bound
        {
            *bound = node.size;
        }
    }

    /// Insert `node` before `pos`.
    pub fn insert(&mut self, pos: Pos, node: FreeNode) {
        // At the end: after the last chunk's last node.
        let pos = match self.chunks.get(pos.chunk) {
            Some(_) => pos,
            None => match self.chunks.last() {
                Some(last) => Pos {
                    chunk: self.chunks.len().saturating_sub(1),
                    at: last.len(),
                },
                None => {
                    let mut nodes = Vec::with_capacity(CHUNK.saturating_add(1));
                    nodes.push(node);
                    self.chunks.push(nodes);
                    self.firsts.push(node.addr);
                    self.bounds.push(node.size);
                    self.len = self.len.saturating_add(1);
                    return;
                }
            },
        };
        let Some(nodes) = self.chunks.get_mut(pos.chunk) else {
            return;
        };
        nodes.insert(pos.at.min(nodes.len()), node);
        let full = nodes.len() > CHUNK;
        self.len = self.len.saturating_add(1);
        self.note(pos, node);
        if full {
            self.split(pos.chunk);
        }
    }

    /// Move the upper half of a full chunk into a new chunk after it.
    fn split(&mut self, chunk: usize) {
        let (Some(nodes), Some(bound)) =
            (self.chunks.get_mut(chunk), self.bounds.get(chunk).copied())
        else {
            return;
        };
        let keep = nodes.len().div_ceil(2);
        let Some(first) = nodes.get(keep).map(|n| n.addr) else {
            return;
        };
        let mut upper = Vec::with_capacity(CHUNK.saturating_add(1));
        upper.extend_from_slice(nodes.get(keep..).unwrap_or_default());
        nodes.truncate(keep);
        let after = chunk.saturating_add(1);
        self.firsts.insert(after, first);
        // (The chunk's bound holds for each half.)
        self.bounds.insert(after, bound);
        self.chunks.insert(after, upper);
    }

    /// Remove the node at `pos`.
    pub fn remove(&mut self, pos: Pos) {
        let Some(nodes) = self.chunks.get_mut(pos.chunk) else {
            return;
        };
        if pos.at >= nodes.len() {
            return;
        }
        nodes.remove(pos.at);
        self.len = self.len.saturating_sub(1);
        let left = nodes.len();
        match nodes.first() {
            None => {
                self.chunks.remove(pos.chunk);
                self.firsts.remove(pos.chunk);
                self.bounds.remove(pos.chunk);
                return;
            }
            Some(first) if pos.at == 0 => {
                let addr = first.addr;
                if let Some(first) = self.firsts.get_mut(pos.chunk) {
                    *first = addr;
                }
            }
            Some(_) => {}
        }
        // A chunk left sparse joins the one after it, so that a list that shrank doesn't stay
        // spread over chunks of a node or two.
        let after = pos.chunk.saturating_add(1);
        if left < SPARSE
            && self
                .chunks
                .get(after)
                .is_some_and(|next| left.saturating_add(next.len()) <= MERGED)
        {
            let next = self.chunks.remove(after);
            self.firsts.remove(after);
            let bound = self.bounds.remove(after);
            if let Some(nodes) = self.chunks.get_mut(pos.chunk) {
                nodes.extend(next);
            }
            if let Some(b) = self.bounds.get_mut(pos.chunk) {
                *b = (*b).max(bound);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small generator (xorshift): the tests need the same sequence every run.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn below(&mut self, n: u32) -> u32 {
            self.next().checked_rem(n).unwrap_or(0)
        }
    }

    /// The first fit, found at the position it is reported at.
    fn fit(nodes: &mut Nodes, size: u32, fits: impl Fn(&FreeNode) -> bool) -> Option<FreeNode> {
        let (pos, node) = nodes.first_fit(size, fits)?;
        assert_eq!(nodes.get(pos), Some(node));
        Some(node)
    }

    /// The nodes and every question about them answer as a plain sorted array does.
    fn check(nodes: &mut Nodes, model: &[FreeNode], rng: &mut Rng) {
        assert_eq!(nodes.len(), model.len());
        assert!(nodes.iter().eq(model.iter()));
        assert!(
            nodes
                .chunks
                .iter()
                .all(|c| !c.is_empty() && c.len() <= CHUNK)
        );
        assert_eq!(nodes.chunks.len(), nodes.firsts.len());
        assert_eq!(nodes.chunks.len(), nodes.bounds.len());
        for ((chunk, first), bound) in nodes.chunks.iter().zip(&nodes.firsts).zip(&nodes.bounds) {
            assert_eq!(chunk.first().map(|n| n.addr), Some(*first));
            assert!(chunk.iter().all(|n| n.size <= *bound));
        }
        // Walking forward and back visits every node in order.
        let mut pos = nodes.lower_bound(0);
        let mut back = Vec::new();
        for n in model {
            assert_eq!(nodes.get(pos), Some(*n));
            back.push(pos);
            pos = nodes.next(pos);
        }
        assert_eq!(nodes.get(pos), None);
        assert_eq!(pos, nodes.end());
        while let Some(p) = nodes.prev(pos) {
            assert_eq!(back.pop(), Some(p));
            pos = p;
        }
        assert!(back.is_empty());
        for _ in 0..8 {
            // Addresses at, inside, just past and between nodes.
            let addr = match model.get(rng.below(model.len() as u32 + 1) as usize) {
                Some(n) => n.addr + rng.below(n.size + 9),
                None => rng.next(),
            };
            let lower = model.partition_point(|n| n.addr < addr);
            let upper = model.partition_point(|n| n.addr <= addr);
            assert_eq!(
                nodes.get(nodes.lower_bound(addr)),
                model.get(lower).copied()
            );
            assert_eq!(
                nodes.get(nodes.upper_bound(addr)),
                model.get(upper).copied()
            );
            let starting = nodes.starting_at(addr);
            assert_eq!(
                starting.map(|(_, n)| n),
                model.get(lower).copied().filter(|n| n.addr == addr)
            );
            assert!(starting.is_none_or(|(pos, n)| nodes.get(pos) == Some(n)));
            assert_eq!(
                nodes.containing(addr),
                model.iter().copied().find(|n| n.range().contains(&addr))
            );
            // A fit by size alone, and one that refuses some addresses (as a large block's
            // alignment pad does).
            let size = 8 << rng.below(12);
            let odd = |n: &FreeNode| n.addr & 8 != 0;
            assert_eq!(
                fit(nodes, size, |_| true),
                model.iter().copied().find(|n| n.size >= size)
            );
            assert_eq!(
                fit(nodes, size, odd),
                model.iter().copied().find(|n| n.size >= size && odd(n))
            );
        }
    }

    /// Random inserts, removals and changes, growing to thousands of nodes and shrinking back
    /// to none (chunks split, empty and join), against a sorted array.
    #[test]
    fn matches_a_sorted_array() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut nodes = Nodes::default();
        let mut model: Vec<FreeNode> = Vec::new();
        check(&mut nodes, &model, &mut rng);
        for round in 0..6u32 {
            // (Even rounds grow the list, odd ones shrink it: to few nodes, then to none.)
            let (steps, grow) = if round % 2 == 0 {
                (6000, 70)
            } else {
                (9000, 10)
            };
            for step in 0..steps {
                let i = rng.below(model.len() as u32 + 1) as usize;
                let op = rng.below(100);
                if op < grow || model.is_empty() {
                    // A node in the gap before node i (or after the last), not touching either.
                    let low = i
                        .checked_sub(1)
                        .map_or(8, |j| model[j].addr + model[j].size + 8);
                    let high = model
                        .get(i)
                        .map_or(low.saturating_add(0x1_0000), |n| n.addr);
                    if high.saturating_sub(low) < 24 {
                        continue;
                    }
                    let addr = low + (rng.below(high - low - 16) & !7);
                    let size = (8 + rng.below((high - addr - 8).min(0x4000))) & !7;
                    let node = FreeNode { addr, size };
                    // (By either bound: no node starts at `addr`.)
                    let pos = if op % 2 == 0 {
                        nodes.lower_bound(addr)
                    } else {
                        nodes.upper_bound(addr)
                    };
                    nodes.insert(pos, node);
                    model.insert(i, node);
                } else if let Some(&old) = model.get(i) {
                    let (pos, found) = nodes.starting_at(old.addr).unwrap();
                    assert_eq!(found, old);
                    if op % 3 == 0 || (round % 2 == 1 && op % 3 == 2) {
                        nodes.remove(pos);
                        model.remove(i);
                    } else {
                        // Shrunk from either end, or grown into the gap after it.
                        let room = model.get(i + 1).map_or(0x1000, |n| n.addr - old.addr - 8);
                        let node = match op % 3 {
                            1 if old.size > 8 => FreeNode {
                                addr: old.addr + 8,
                                size: old.size - 8,
                            },
                            _ => FreeNode {
                                addr: old.addr,
                                size: (8 + rng.below(room)) & !7,
                            },
                        };
                        nodes.set(pos, node);
                        model[i] = node;
                    }
                }
                if step % 97 == 0 {
                    check(&mut nodes, &model, &mut rng);
                }
            }
            check(&mut nodes, &model, &mut rng);
            if round % 2 == 1 {
                while let Some(n) = model.pop() {
                    let (pos, _) = nodes.starting_at(n.addr).unwrap();
                    nodes.remove(pos);
                }
                check(&mut nodes, &model, &mut rng);
            }
        }
    }

    /// A program that overwrites a block's header, or frees a pointer into the middle of a live
    /// block, can put ranges into the list that overlap or are out of address order. Searches by
    /// address are then anyone's guess (as they were in one sorted array), but the list itself
    /// stays whole: the same sequence an array holds after the same inserts, changes and removals
    /// at the same places, every chunk in its limits, and the first fit still exact.
    #[test]
    fn out_of_order_nodes_stay_a_list() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut nodes = Nodes::default();
        let mut model: Vec<FreeNode> = Vec::new();
        for step in 0..60_000u32 {
            let node = FreeNode {
                addr: rng.below(0x4000) * 8,
                size: 8 << rng.below(14),
            };
            // Wherever a search by address lands: the array index it stands for.
            let pos = match rng.below(3) {
                0 => nodes.lower_bound(node.addr),
                1 => nodes.upper_bound(node.addr),
                _ => nodes
                    .prev(nodes.upper_bound(node.addr))
                    .unwrap_or(nodes.end()),
            };
            let i = nodes.chunks[..pos.chunk]
                .iter()
                .map(Vec::len)
                .sum::<usize>()
                + pos.at;
            assert_eq!(nodes.get(pos), model.get(i).copied());
            let grow = if (step / 10_000) % 2 == 0 { 50 } else { 20 };
            match rng.below(100) {
                op if op < grow => {
                    nodes.insert(pos, node);
                    model.insert(i.min(model.len()), node);
                }
                op if op < 70 => {
                    nodes.set(pos, node);
                    if let Some(n) = model.get_mut(i) {
                        *n = node;
                    }
                }
                _ => {
                    nodes.remove(pos);
                    if i < model.len() {
                        model.remove(i);
                    }
                }
            }
            assert_eq!(nodes.len(), model.len());
            if step % 61 == 0 {
                assert!(nodes.iter().eq(model.iter()));
                assert!(
                    nodes
                        .chunks
                        .iter()
                        .all(|c| !c.is_empty() && c.len() <= CHUNK)
                );
                for ((chunk, first), bound) in
                    nodes.chunks.iter().zip(&nodes.firsts).zip(&nodes.bounds)
                {
                    assert_eq!(chunk.first().map(|n| n.addr), Some(*first));
                    assert!(chunk.iter().all(|n| n.size <= *bound));
                }
                let size = 8 << rng.below(15);
                assert_eq!(
                    fit(&mut nodes, size, |_| true),
                    model.iter().copied().find(|n| n.size >= size)
                );
            }
        }
        assert!(model.len() > 1000, "{}", model.len());
    }

    /// Positions at the end: nothing there to get, change or remove, and an insert appends.
    #[test]
    fn the_end_position() {
        let mut nodes = Nodes::default();
        let end = nodes.lower_bound(0);
        assert_eq!(nodes.get(end), None);
        assert_eq!(nodes.prev(end), None);
        assert_eq!(nodes.next(end), end);
        nodes.remove(end);
        nodes.set(end, FreeNode { addr: 8, size: 8 });
        assert_eq!(nodes.len(), 0);
        for i in 0..200u32 {
            let end = nodes.upper_bound(u32::MAX);
            nodes.insert(
                end,
                FreeNode {
                    addr: 16 + i * 32,
                    size: 8,
                },
            );
        }
        assert_eq!(nodes.len(), 200);
        assert!(
            nodes
                .iter()
                .map(|n| n.addr)
                .eq((0..200).map(|i| 16 + i * 32))
        );
        assert_eq!(nodes.first_fit(16, |_| true), None);
        let (pos, n) = nodes.first_fit(8, |n| n.addr > 3000).unwrap();
        assert_eq!(n.addr, 3024);
        assert_eq!(nodes.get(nodes.next(pos)).map(|n| n.addr), Some(3056));
    }
}
