//! Lookup of translated code by guest address, in tables that are written when the program is
//! translated.
//!
//! `Context::funcs` (every translated block address and the function containing it) and
//! `Context::blocks` (builtins, or every block in block mode) have up to a few hundred thousand
//! rows. tc writes them sorted, as constants (tc tables.rs, which refuses rows out of order), so
//! a start does no work that grows with the program: it points at them.
//!
//! The address space is cut into granules of 256 bytes. A row is one word, its address's low
//! byte and the number of its function; `starts` has the first row of each granule. So a lookup
//! reads two neighbouring words of `starts`, then bisects the few rows of one granule (about 20
//! for code), and "is there code on this page" compares two words. Only `fns`, one pointer per
//! function, needs relocating: the rest is read-only data, the same for every load address.

/// The bits of an address inside its granule.
pub const GRANULE_BITS: u32 = 8;
const LOW: u32 = (1 << GRANULE_BITS) - 1;
/// Rows this many granules apart are in different tables (tc splits them): the granules between
/// would take more than a table does.
pub const MAX_GAP: u32 = 256;

/// The rows of one stretch of the address space (a module's code, the program's builtins).
pub struct CodeTable<F: 'static> {
    /// The first row's granule (address >> GRANULE_BITS).
    pub first: u32,
    /// For each granule from `first` to the last row's, the index of its first row; then the
    /// number of rows.
    pub starts: &'static [u32],
    /// By address: function number << GRANULE_BITS | the address's low byte.
    pub rows: &'static [u32],
    /// The functions, by number.
    pub fns: &'static [F],
}

impl<F> Clone for CodeTable<F> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<F> Copy for CodeTable<F> {}

impl<F: Copy> CodeTable<F> {
    /// The rows of granules `lo..=hi`, clipped to the table.
    fn count(&self, lo: u32, hi: u32) -> u32 {
        let last = (self.starts.len() - 1) as u32;
        let lo = lo.saturating_sub(self.first).min(last);
        let hi = (hi + 1).saturating_sub(self.first).min(last);
        self.starts[hi as usize] - self.starts[lo as usize]
    }

    #[inline]
    fn find(&self, addr: u32) -> Option<F> {
        let g = (addr >> GRANULE_BITS).wrapping_sub(self.first) as usize;
        let [lo, hi] = *self.starts.get(g..)?.first_chunk::<2>()?;
        let rows = &self.rows[lo as usize..hi as usize];
        let i = rows.partition_point(|r| r & LOW < addr & LOW);
        let row = *rows.get(i)?;
        (row & LOW == addr & LOW).then(|| self.fns[(row >> GRANULE_BITS) as usize])
    }

    fn iter(self) -> impl Iterator<Item = (u32, F)> {
        (0..self.starts.len() - 1).flat_map(move |g| {
            let base = (self.first + g as u32) << GRANULE_BITS;
            self.rows[self.starts[g] as usize..self.starts[g + 1] as usize]
                .iter()
                .map(move |r| (base | r & LOW, self.fns[(r >> GRANULE_BITS) as usize]))
        })
    }
}

/// The code tables of a program, in address order; no two share a granule.
pub struct CodeMap<F: 'static>(pub &'static [CodeTable<F>]);

impl<F> Clone for CodeMap<F> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<F> Copy for CodeMap<F> {}
impl<F> Default for CodeMap<F> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<F> CodeMap<F> {
    pub const EMPTY: CodeMap<F> = CodeMap(&[]);

    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// Which map this is: two of the same tables have the same one.
    pub fn id(self) -> usize {
        self.0.as_ptr() as usize
    }
}

impl<F: Copy> CodeMap<F> {
    /// What the row of exactly `addr` has.
    #[inline]
    pub fn find(self, addr: u32) -> Option<F> {
        // (A program of one module has one table.)
        let table = match self.0 {
            [one] => one,
            many => {
                let after = many.partition_point(|t| t.first <= addr >> GRANULE_BITS);
                &many[after.checked_sub(1)?]
            }
        };
        table.find(addr)
    }

    /// Whether the 4 KiB page of `addr` has a row.
    pub fn on_page(self, addr: u32) -> bool {
        const PAGE: u32 = 1 << (12 - GRANULE_BITS);
        let lo = addr >> GRANULE_BITS & !(PAGE - 1);
        self.0.iter().any(|t| t.count(lo, lo + PAGE - 1) != 0)
    }

    /// Every row, by address.
    pub fn iter(self) -> impl Iterator<Item = (u32, F)> {
        self.0.iter().flat_map(|t| t.iter())
    }

    /// The tables of `maps` as one map (a program's modules). It copies the tables' headers,
    /// not their rows. Panics if two overlap.
    pub fn join(maps: impl IntoIterator<Item = CodeMap<F>>) -> CodeMap<F> {
        let mut maps = maps.into_iter().filter(|m| !m.0.is_empty());
        let Some(one) = maps.next() else {
            return CodeMap::EMPTY;
        };
        let mut all = one.0.to_vec();
        all.extend(maps.flat_map(|m| m.0));
        if all.len() == one.0.len() {
            return one;
        }
        all.sort_by_key(|t| t.first);
        for w in all.windows(2) {
            let end = w[0].first as usize + w[0].starts.len() - 1;
            assert!(
                end <= w[1].first as usize,
                "code tables overlap at {:#x}",
                u64::from(w[1].first) << GRANULE_BITS
            );
        }
        CodeMap(Box::leak(all.into_boxed_slice()))
    }

    /// A map made while the program runs, for the tests and for a program that is loaded
    /// instead of translated (pe-interp). A repeated address keeps its first row.
    pub fn made(rows: &[(u32, F)]) -> CodeMap<F> {
        let mut rows = rows.to_vec();
        rows.sort_by_key(|r| r.0);
        rows.dedup_by_key(|r| r.0);
        let mut tables = Vec::new();
        for part in rows.chunk_by(|a, b| (b.0 >> GRANULE_BITS) - (a.0 >> GRANULE_BITS) <= MAX_GAP) {
            let first = part[0].0 >> GRANULE_BITS;
            let mut starts = Vec::new();
            for (i, r) in part.iter().enumerate() {
                starts.resize(((r.0 >> GRANULE_BITS) - first + 1) as usize, i as u32);
            }
            // (resize filled the granules without rows with the next row's index.)
            starts.push(part.len() as u32);
            let words = part.iter().enumerate();
            tables.push(CodeTable {
                first,
                starts: starts.leak(),
                rows: words
                    .map(|(i, r)| (i as u32) << GRANULE_BITS | r.0 & LOW)
                    .collect::<Vec<_>>()
                    .leak(),
                fns: part.iter().map(|r| r.1).collect::<Vec<_>>().leak(),
            });
        }
        CodeMap(tables.leak())
    }
}

/// A `CodeTable` constant from constant rows `[(address, function); N]`, computed by the
/// compiler: `code_table!(ContFn, ROWS)`. Rows out of order, or too far apart for one table,
/// don't compile.
#[macro_export]
macro_rules! code_table {
    ($f:ty, $rows:expr) => {{
        // (Names of their own: `$rows` may be a constant called ROWS.)
        const TABLE_LEN: usize = $rows.len();
        const TABLE_ROWS: [(u32, $f); TABLE_LEN] = $rows;
        const G: usize = $crate::codemap::granules(&TABLE_ROWS) + 1;
        static STARTS: [u32; G] = $crate::codemap::starts(&TABLE_ROWS);
        static WORDS: [u32; TABLE_LEN] = $crate::codemap::words(&TABLE_ROWS);
        static FNS: [$f; TABLE_LEN] = {
            let mut fns = [TABLE_ROWS[0].1; TABLE_LEN];
            let mut i = 0;
            while i < TABLE_LEN {
                fns[i] = TABLE_ROWS[i].1;
                i += 1;
            }
            fns
        };
        $crate::CodeTable {
            first: TABLE_ROWS[0].0 >> $crate::codemap::GRANULE_BITS,
            starts: &STARTS,
            rows: &WORDS,
            fns: &FNS,
        }
    }};
}

/// For `code_table!`: how many granules sorted `rows` span.
pub const fn granules<F>(rows: &[(u32, F)]) -> usize {
    let mut i = 1;
    while i < rows.len() {
        assert!(rows[i - 1].0 < rows[i].0, "code rows out of order");
        let gap = (rows[i].0 >> GRANULE_BITS) - (rows[i - 1].0 >> GRANULE_BITS);
        assert!(gap <= MAX_GAP, "code rows too far apart for one table");
        i += 1;
    }
    ((rows[rows.len() - 1].0 >> GRANULE_BITS) - (rows[0].0 >> GRANULE_BITS)) as usize + 1
}

/// For `code_table!`: CodeTable::starts.
pub const fn starts<F, const G: usize>(rows: &[(u32, F)]) -> [u32; G] {
    let mut starts = [0; G];
    let (mut g, mut i) = (0, 0);
    while g < G {
        while i < rows.len()
            && ((rows[i].0 >> GRANULE_BITS) - (rows[0].0 >> GRANULE_BITS)) < g as u32
        {
            i += 1;
        }
        starts[g] = i as u32;
        g += 1;
    }
    starts
}

/// For `code_table!`: CodeTable::rows, function i for row i.
pub const fn words<F, const N: usize>(rows: &[(u32, F)]) -> [u32; N] {
    let mut words = [0; N];
    let mut i = 0;
    while i < N {
        words[i] = (i as u32) << GRANULE_BITS | rows[i].0 & LOW;
        i += 1;
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    /// First and last row, rows at both ends of a granule, empty granules, and addresses with
    /// no row before, between, in and after them.
    fn check(map: CodeMap<u32>, rows: &[(u32, u32)]) {
        assert_eq!(map.iter().collect::<Vec<_>>(), rows);
        for &(addr, f) in rows {
            assert_eq!(map.find(addr), Some(f), "{addr:#x}");
            for near in [addr.wrapping_sub(1), addr.wrapping_add(1), addr ^ 0x100] {
                let there = rows.iter().find(|r| r.0 == near).map(|r| r.1);
                assert_eq!(map.find(near), there, "{near:#x}");
            }
        }
        for addr in [0, 0xfff, 0x7fff_ffff, u32::MAX - 1, u32::MAX] {
            let there = rows.iter().find(|r| r.0 == addr).map(|r| r.1);
            assert_eq!(map.find(addr), there, "{addr:#x}");
        }
        for page in 0..0x20 {
            let there = rows.iter().any(|r| r.0 >> 12 == page);
            assert_eq!(map.on_page(page << 12 | 0x123), there, "page {page:#x}");
        }
    }

    const ROWS: [(u32, u32); 6] = [
        (0x1010, 7),
        (0x10ff, 8),
        (0x1100, 9),
        (0x3000, 10),
        (0x3001, 11),
        (0x11fff, 12),
    ];

    #[test]
    fn finds_first_last_and_missing() {
        check(CodeMap::made(&ROWS), &ROWS);
        static TABLE: [CodeTable<u32>; 1] = [code_table!(u32, ROWS)];
        check(CodeMap(&TABLE), &ROWS);
        check(CodeMap::EMPTY, &[]);
        check(
            CodeMap::made(&[(0x3000, 1), (0x3000, 2), (0, 3)]),
            &[(0, 3), (0x3000, 1)],
        );
    }

    /// Two modules, given in the other order, with a row at the top of the address space.
    #[test]
    fn two_modules() {
        let high = CodeMap::made(&[(0x1000_0000, 1), (0x1000_0005, 2), (u32::MAX - 1, 3)]);
        assert_eq!(high.0.len(), 2, "a far row has a table of its own");
        let low = CodeMap::made(&ROWS);
        let both = CodeMap::join([high, CodeMap::EMPTY, low]);
        let mut rows = ROWS.to_vec();
        rows.extend([(0x1000_0000, 1), (0x1000_0005, 2), (u32::MAX - 1, 3)]);
        check(both, &rows);
        assert_eq!(CodeMap::join([low, CodeMap::EMPTY]).id(), low.id());
    }

    #[test]
    #[should_panic(expected = "overlap")]
    fn overlapping_modules() {
        CodeMap::join([
            CodeMap::made(&[(0x1000, 1), (0x3000, 1)]),
            CodeMap::made(&[(0x2000, 2)]),
        ]);
    }
}
