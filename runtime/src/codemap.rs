//! Constant-time lookup of translated code by guest address.
//!
//! `Context::funcs` (every translated block address and the function containing it) and
//! `Context::blocks` (builtins, or every block in block mode) are sorted tables of up to a few
//! hundred thousand entries. A binary search over one is ~18 dependent loads, most of them
//! cache misses: Deus Ex pays it on every dispatch-cache miss (~1% of a frame) and on every
//! call into a builtin. This is a hash table from address to table index, built once per table
//! (all threads share the tables), so a lookup is one or two cache misses.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Index {
    /// Table index + 1 for each slot, 0 for an empty slot; open addressing, linear probing.
    slots: Box<[u32]>,
    shift: u32,
}

impl Index {
    fn new(addrs: impl ExactSizeIterator<Item = u32>) -> Index {
        // Half full at most: probes stay short.
        let bits = (2 * addrs.len().max(1))
            .next_power_of_two()
            .trailing_zeros()
            .max(4);
        let mut slots = vec![0u32; 1 << bits].into_boxed_slice();
        let mask = slots.len() - 1;
        let shift = 32 - bits;
        for (i, a) in addrs.enumerate() {
            let mut s = Self::hash(a, shift);
            while slots[s] != 0 {
                s = (s + 1) & mask;
            }
            slots[s] = i as u32 + 1;
        }
        Index { slots, shift }
    }

    /// Fibonacci hashing: function entries are mostly 16-byte aligned and builtins numbered
    /// consecutively, so every bit of the address has to count.
    #[inline(always)]
    fn hash(addr: u32, shift: u32) -> usize {
        (addr.wrapping_mul(0x9E37_79B1) >> shift) as usize
    }

    /// Index of `addr` in the table the index was built from (`key(i)` gives entry i's address).
    #[inline]
    pub fn find(&self, addr: u32, key: impl Fn(usize) -> u32) -> Option<usize> {
        let mask = self.slots.len() - 1;
        let mut s = Self::hash(addr, self.shift);
        loop {
            let i = self.slots[s];
            if i == 0 {
                return None;
            }
            if key(i as usize - 1) == addr {
                return Some(i as usize - 1);
            }
            s = (s + 1) & mask;
        }
    }
}

/// Short programs can make only a handful of indirect calls. Use the sorted
/// table until enough lookups warrant reading every entry to build the index.
/// The dispatch cache handles the common hits before consulting this cell.
pub struct Lookup {
    ready: OnceLock<(usize, usize, Index)>,
    probes: AtomicUsize,
}

impl Lookup {
    pub const fn new() -> Self {
        Self {
            ready: OnceLock::new(),
            probes: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn index_of<T>(&self, table: &'static [(u32, T)]) -> Option<&Index> {
        let (ptr, len, index) = match self.ready.get() {
            Some(built) => built,
            None => self.start(table)?,
        };
        (*len == table.len() && *ptr == table.as_ptr() as usize).then_some(index)
    }

    #[cold]
    fn start<T>(&self, table: &'static [(u32, T)]) -> Option<&(usize, usize, Index)> {
        // Binary search reads roughly a dozen keys per probe in typical
        // programs. Bound the warmup for large game images. This counter
        // controls cost only. The OnceLock publishes the finished index.
        let threshold = (table.len() / 16).min(256);
        if self.probes.fetch_add(1, Ordering::Relaxed) < threshold {
            return None;
        }
        Some(self.ready.get_or_init(|| {
            (
                table.as_ptr() as usize,
                table.len(),
                Index::new(table.iter().map(|(a, _)| *a)),
            )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_warms_up_and_distinguishes_a_prefix() {
        let table = Box::leak(
            (0..512)
                .map(|k| (k * 16, k))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let cell = Lookup::new();
        assert!(cell.index_of(table).is_none());
        for _ in 0..512 {
            let _ = cell.index_of(table);
        }
        let index = cell.index_of(table).unwrap();
        for (i, &(addr, _)) in table.iter().enumerate() {
            assert_eq!(index.find(addr, |k| table[k].0), Some(i));
            assert_eq!(index.find(addr + 1, |k| table[k].0), None);
        }
        assert!(cell.index_of(&table[..128]).is_none());
        assert!(cell.index_of(&[] as &[(u32, u32)]).is_none());
    }
}
