//! The free list's nodes: the heap's free ranges, sorted by address, no two adjacent (the free
//! list coalesces them).

/// A free range: `size` bytes at `addr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FreeNode {
    pub addr: u32,
    pub size: u32,
}

impl FreeNode {
    pub fn range(&self) -> std::ops::Range<u32> {
        self.addr..self.addr + self.size
    }
}

/// Where a node is, or the end (past the last node). A position is good until the next `insert`
/// or `remove`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pos(usize);

#[derive(Default)]
pub(super) struct Nodes {
    nodes: Vec<FreeNode>,
}

impl Nodes {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The nodes, by ascending address.
    pub fn iter(&self) -> impl Iterator<Item = &FreeNode> {
        self.nodes.iter()
    }

    /// The first node at `addr` or above (the end when there is none).
    pub fn lower_bound(&self, addr: u32) -> Pos {
        Pos(self.nodes.partition_point(|n| n.addr < addr))
    }

    /// The first node above `addr` (the end when there is none).
    pub fn upper_bound(&self, addr: u32) -> Pos {
        Pos(self.nodes.partition_point(|n| n.addr <= addr))
    }

    /// The node at `pos`; None at the end.
    pub fn get(&self, pos: Pos) -> Option<FreeNode> {
        self.nodes.get(pos.0).copied()
    }

    /// The position before `pos`; None at the first node.
    pub fn prev(&self, pos: Pos) -> Option<Pos> {
        pos.0.checked_sub(1).map(Pos)
    }

    /// The position after the node at `pos`.
    pub fn next(&self, pos: Pos) -> Pos {
        Pos(pos.0.saturating_add(1).min(self.nodes.len()))
    }

    /// The node that starts at `addr`.
    pub fn starting_at(&self, addr: u32) -> Option<(Pos, FreeNode)> {
        let pos = self.lower_bound(addr);
        self.get(pos).filter(|n| n.addr == addr).map(|n| (pos, n))
    }

    /// The node `addr` is inside of.
    pub fn containing(&self, addr: u32) -> Option<FreeNode> {
        let pos = self.prev(self.upper_bound(addr))?;
        self.get(pos).filter(|n| n.range().contains(&addr))
    }

    /// The lowest node `fits` accepts, of those `size` bytes or larger.
    pub fn first_fit(
        &self,
        size: u32,
        fits: impl Fn(&FreeNode) -> bool,
    ) -> Option<(Pos, FreeNode)> {
        let i = self.nodes.iter().position(|n| n.size >= size && fits(n))?;
        self.nodes.get(i).map(|n| (Pos(i), *n))
    }

    /// Replace the node at `pos` (its neighbours' order kept: the caller's to see to).
    pub fn set(&mut self, pos: Pos, node: FreeNode) {
        if let Some(n) = self.nodes.get_mut(pos.0) {
            *n = node;
        }
    }

    /// Insert `node` before `pos`.
    pub fn insert(&mut self, pos: Pos, node: FreeNode) {
        self.nodes.insert(pos.0.min(self.nodes.len()), node);
    }

    /// Remove the node at `pos`.
    pub fn remove(&mut self, pos: Pos) {
        if pos.0 < self.nodes.len() {
            self.nodes.remove(pos.0);
        }
    }
}
