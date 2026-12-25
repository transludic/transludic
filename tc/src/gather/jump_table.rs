//! Scanning for jump tables.
//!
//! Code will look like
//!   jmp [addr + eax*4]
//! and this code scans the addresses found at addr to find the targets of the jmp.

use std::collections::{HashMap, HashSet};

use super::Traverse;
use crate::Module;

/// How much of a jump/call table has been scanned so far (H123).
#[derive(Clone, Copy, Default)]
pub(super) struct SeenTable {
    /// Whether an unbounded scan has already run on this table.
    pub(super) unbounded: bool,
    /// Number of forward slots actually read and checked so far (for `known_len = Some(k)`,
    /// `k` slots up to EOF; for an unbounded scan, the number of valid slots read before
    /// stopping at the first non-code slot).
    pub(super) slots_read: usize,
}

/// Slots read during discovery for one jump/call table, kept separately by direction so
/// adjacent back-to-back tables can be trimmed once every table in the module is known.
#[derive(Default)]
pub(super) struct ScannedTable {
    /// Forward `(slot_addr, target)` entries (`slot_addr >= table`), ascending by `slot_addr`.
    pub(super) forward: Vec<(u32, u32)>,
    /// Backward `(slot_addr, target)` entries (`slot_addr < table`), descending by `slot_addr`.
    pub(super) backward: Vec<(u32, u32)>,
    /// Same-block `known_len` that bounded the forward scan, if any.
    pub(super) known_len: Option<usize>,
}

impl<'a> Traverse<'a> {
    /// Whether `table` (and every scanned range read from it) lies wholly in non-writable
    /// mapped sections of a Windows module. Writable sections (e.g. `.data`) can be modified
    /// at run time, so a jump table there must not be trusted as a complete list of
    /// indirect-jump targets (H90).
    pub(super) fn is_readonly_table(&self, table: u32) -> bool {
        let Module::Windows(m) = self.module else {
            return false;
        };
        if m.writable.iter().any(|r| r.contains(&table)) {
            return false;
        }
        if let Some(ranges) = self.table_ranges.get(&table) {
            for range in ranges {
                if m.writable
                    .iter()
                    .any(|w| w.start < range.end && range.start < w.end)
                {
                    return false;
                }
            }
        }
        self.mem.mappings.vec().iter().any(|map| {
            map.section
                && map.addr != 0
                && (map.addr..map.addr.saturating_add(map.size)).contains(&table)
        })
    }
    /// Whether a table's entry `target`, an address in the code, is code. As looks_like_code,
    /// but that takes a leading zero byte for padding, and 00 /r is an instruction too, `add
    /// r/m8, r8`, which a switch case can start with (deusex-web issue 2979). A target whose
    /// first byte is zero is a case when that instruction is followed by one that doesn't
    /// start with a zero byte and the bytes pass looks_like_code's other tests. Two zero
    /// bytes (add [eax], al, and what padding and zeroed data look like) start one only when
    /// the table's length is known, so that the entry is known to be one.
    fn is_case(&self, target: u32, known_len: bool) -> bool {
        if self.looks_like_code(target) {
            return true;
        }
        let data = self.mem.slice_all(target);
        if data.first() != Some(&0) || (data.get(1) == Some(&0) && !known_len) {
            return false;
        }
        let first = iced_x86::Decoder::with_ip(
            self.module.bitness(),
            &data[..data.len().min(16)],
            target as u64,
            iced_x86::DecoderOptions::NONE,
        )
        .decode();
        first.code() == iced_x86::Code::Add_rm8_r8
            && data.get(first.len()).is_some_and(|&b| b != 0)
            && self.decodes_like_code(target)
    }

    /// A table of known length: say which of its entries were not code (`skipped`: index and
    /// value). One that is an address in the module's code may be a case, which is then left
    /// to the interpreter: info. The others are no case (slot 0 of a table the code indexes
    /// from 1, as MSVC's memcpy does, or a table the program fills as it runs): debug.
    fn log_skipped(&self, table: u32, skipped: &[(usize, u32)]) {
        let (in_code, other): (Vec<_>, Vec<_>) = skipped
            .iter()
            .partition(|(_, target)| self.module.is_code(*target));
        let list = |entries: &[&(usize, u32)]| {
            let some: Vec<String> = entries
                .iter()
                .take(8)
                .map(|(n, target)| format!("{n}: {target:08x}"))
                .collect();
            some.join(", ")
        };
        if !in_code.is_empty() {
            log::info!(
                "jump table at {table:08x}: {} entries in the code are not code, skipped ({})",
                in_code.len(),
                list(&in_code)
            );
        }
        if !other.is_empty() {
            log::debug!(
                "jump table at {table:08x}: {} entries are not code addresses, skipped ({})",
                other.len(),
                list(&other)
            );
        }
    }

    /// Queue the targets of a switch jump table, returning how many it had.
    ///
    /// `known_len` comes from a bounds check before the dispatch, when there
    /// was one. Knowing the length matters: without it we have to stop at the
    /// first entry that doesn't look like code, and compilers happily place a
    /// table whose first slot is unreachable padding.
    pub fn scan_jump_table(&mut self, table: u32, known_len: Option<usize>) -> usize {
        let seen = self.seen_tables.get(&table).copied().unwrap_or_default();
        let covered = match known_len {
            None => seen.unbounded,
            Some(k) => k <= seen.slots_read,
        };
        if covered {
            return 0;
        }
        self.note_table_start(table);
        // Entries usually run forward from the displacement, but MSVC also
        // emits tables indexed by a negative register — `sub ecx, 4; jb ...;
        // jmp [ecx*4 + table]` reaches table[-4..-1] — so look both ways when
        // no same-block unsigned bound proves the index is non-negative.
        let (forward, forward_read) = self.scan_jump_table_from(table, 1, known_len);
        let (backward, _) = if known_len.is_none() {
            self.scan_jump_table_from(table, -1, None)
        } else {
            (Vec::new(), 0)
        };
        let entry = self.seen_tables.entry(table).or_default();
        if known_len.is_none() {
            entry.unbounded = true;
        }
        entry.slots_read = entry.slots_read.max(forward_read);
        let found = forward.len() + backward.len();
        self.record_scanned_table(table, forward, backward, known_len);
        found
    }

    /// Valid forward `(slot_addr, target)` pairs in the first `count` slots of `table`
    /// (for a cross-block bound verified after all incoming branches are known, H103).
    pub(super) fn bounded_forward_slots(&self, table: u32, count: usize) -> Vec<(u32, u32)> {
        let code = self.module.code_memory();
        let mut out = Vec::new();
        let mut addr = table;
        for _ in 0..count {
            if addr as usize + 4 > self.mem.bytes.len() {
                break;
            }
            let target = self.mem.read::<u32>(addr);
            if code.contains(&target) && self.is_case(target, true) {
                out.push((addr, target));
            }
            let Some(next) = addr.checked_add(4) else {
                break;
            };
            addr = next;
        }
        out
    }

    /// Valid forward targets in the first `count` slots of `table` (for a cross-block bound
    /// verified after all incoming branches are known, H103).
    pub(super) fn bounded_forward_targets(&self, table: u32, count: usize) -> Vec<u32> {
        self.bounded_forward_slots(table, count)
            .into_iter()
            .map(|(_, target)| target)
            .collect()
    }

    /// Read consecutive code pointers from `table`, stepping by `direction`
    /// entries. Without a known length, stops at the first value that isn't
    /// plausible code; with one, reads exactly that many and skips the rest.
    /// Returns `(valid_targets_found, slots_read)`.
    fn scan_jump_table_from(
        &mut self,
        table: u32,
        direction: i32,
        known_len: Option<usize>,
    ) -> (Vec<(u32, u32)>, usize) {
        let code = self.module.code_memory();
        let limit = known_len.unwrap_or(2048);
        let mut addr = table;
        let mut count = 0;
        let mut slots = Vec::new();
        let mut skipped = Vec::new();
        while count < limit {
            if direction < 0 {
                let Some(prev) = addr.checked_sub(4) else {
                    break;
                };
                addr = prev;
            }
            if addr as usize + 4 > self.mem.bytes.len() {
                break;
            }
            let target = self.mem.read::<u32>(addr);
            let valid = code.contains(&target) && self.is_case(target, known_len.is_some());
            if !valid && known_len.is_none() {
                break;
            }
            if !valid {
                skipped.push((count, target));
            }
            if valid {
                slots.push((addr, target));
                if direction > 0 {
                    self.mark_entry_edge(target);
                    self.queue.enqueue(self.module.local_addr(target));
                } else {
                    // Backwards we may be reading the code that precedes a
                    // normal table, so treat these as candidates: they get
                    // dropped if they'd land inside a block we already know.
                    self.mark_entry_edge(target);
                    self.queue.add_candidate(target);
                }
            }
            if direction > 0 {
                addr += 4;
            }
            count += 1;
        }
        // Forward only: the look backward reads whatever precedes a table that starts at
        // `table`, mostly code.
        if direction > 0 {
            self.log_skipped(table, &skipped);
        }
        (slots, count)
    }

    /// Queue the targets of an x64 switch table of 32-bit offsets from `base` (see
    /// block::TableLoad), returning how many it had. `case_state` carries the switch block's
    /// known register addresses without its index bounds (H122).
    pub fn scan_rel_jump_table(
        &mut self,
        table: u32,
        base: u32,
        known_len: Option<usize>,
        case_state: &super::block::EdgeState,
    ) -> usize {
        let seen = self.seen_tables.get(&table).copied().unwrap_or_default();
        let covered = match known_len {
            None => seen.unbounded,
            Some(k) => k <= seen.slots_read,
        };
        if covered {
            if let Some(targets) = self.table_targets.get(&table).cloned() {
                for target in targets {
                    self.merge_edge_state64(target, case_state);
                }
            }
            return 0;
        }
        let code = self.module.code_memory();
        let limit = known_len.unwrap_or(2048);
        let mut addr = table;
        let mut read = 0;
        let mut forward = Vec::new();
        let mut skipped = Vec::new();
        for n in 0..limit {
            if addr as usize + 4 > self.mem.bytes.len() {
                break;
            }
            // Sign doesn't matter: the sum is taken modulo 2^32 either way.
            let target = base.wrapping_add(self.mem.read::<u32>(addr));
            let valid = code.contains(&target) && self.is_case(target, known_len.is_some());
            if !valid && known_len.is_none() {
                break;
            }
            if !valid {
                skipped.push((n, target));
            }
            if valid {
                forward.push((addr, target));
                self.merge_edge_state64(target, case_state);
                self.queue.enqueue(self.module.local_addr(target));
            }
            addr += 4;
            read += 1;
        }
        let entry = self.seen_tables.entry(table).or_default();
        if known_len.is_none() {
            entry.unbounded = true;
        }
        entry.slots_read = entry.slots_read.max(read);
        self.log_skipped(table, &skipped);
        let found = forward.len();
        self.record_scanned_table(table, forward, Vec::new(), known_len);
        found
    }

    /// Record a freshly scanned table's slots into `scanned_tables`, `table_targets`,
    /// `table_ranges`, and `data_ranges`. Merges with any earlier scan of the same table
    /// (e.g., an unbounded scan that stopped at a hole followed by a `known_len` rescan, H123).
    fn record_scanned_table(
        &mut self,
        table: u32,
        forward: Vec<(u32, u32)>,
        backward: Vec<(u32, u32)>,
        known_len: Option<usize>,
    ) {
        let entry = self.scanned_tables.entry(table).or_default();
        if !forward.is_empty() {
            entry.forward.extend(forward);
            entry.forward.sort_unstable_by_key(|&(slot, _)| slot);
            entry.forward.dedup_by_key(|(slot, _)| *slot);
        }
        if !backward.is_empty() {
            entry.backward.extend(backward);
            entry
                .backward
                .sort_unstable_by_key(|&(slot, _)| std::cmp::Reverse(slot));
            entry.backward.dedup_by_key(|(slot, _)| *slot);
        }
        entry.known_len = match (entry.known_len, known_len) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        let merged_fwd = entry.forward.clone();
        let merged_bwd = entry.backward.clone();
        self.apply_table_slots(table, &merged_fwd, &merged_bwd);
        if let Some(ranges) = self.table_ranges.get(&table) {
            // Mark the table as data so prologue scanning doesn't look inside it.
            self.data_ranges.extend(ranges.iter().cloned());
        }
    }

    /// Populate `table_targets[table]` and `table_ranges[table]` from `forward` (ascending by
    /// slot address) and `backward` (descending by slot address).
    fn apply_table_slots(&mut self, table: u32, forward: &[(u32, u32)], backward: &[(u32, u32)]) {
        let mut targets = Vec::with_capacity(forward.len() + backward.len());
        targets.extend(forward.iter().map(|&(_, target)| target));
        targets.extend(backward.iter().map(|&(_, target)| target));
        if targets.is_empty() {
            self.table_targets.remove(&table);
        } else {
            self.table_targets.insert(table, targets);
        }

        let mut ranges = Vec::new();
        if let (Some(&(first, _)), Some(&(last, _))) = (forward.first(), forward.last()) {
            ranges.push(first..last.saturating_add(4));
        }
        if let (Some(&(first, _)), Some(&(last, _))) = (backward.first(), backward.last()) {
            ranges.push(last..first.saturating_add(4));
        }
        if ranges.is_empty() {
            self.table_ranges.remove(&table);
        } else {
            self.table_ranges.insert(table, ranges);
        }
    }

    /// Trim entries where back-to-back jump tables bled into each other.
    ///
    /// Compilers (notably VC 7.1) frequently emit switch tables immediately back-to-back
    /// without padding. When a table is scanned unbounded (`known_len = None`), its forward
    /// scan runs straight into the following table and the following table's backward scan
    /// runs straight into the preceding table, inventing bogus CFG edges across switches.
    ///
    /// Once all tables in the module are discovered (independent of discovery order):
    /// 1. Unbounded forward scans stop at the start of any other forward table.
    /// 2. Forward tables stop scanning backward before entering any other forward table's
    ///    trimmed forward range. Purely backward-indexed tables (e.g. MSVC `memcpy`
    ///    `jmp [ecx*4 + table_end]` with no forward table at `table_end`) keep all of their
    ///    backward entries.
    pub(super) fn trim_adjacent_tables(&mut self) {
        if self.scanned_tables.len() < 2 {
            return;
        }
        let is_forward_table = |st: &ScannedTable| {
            st.forward.len() >= 2 || (st.known_len.is_some() && !st.forward.is_empty())
        };
        let forward_starts: HashSet<u32> = self
            .scanned_tables
            .values()
            .filter(|st| is_forward_table(st))
            .map(|st| st.forward[0].0)
            .collect();

        // Step 1: truncate unbounded forward scans at the first slot that begins another
        // forward table, and collect each forward table's trimmed forward byte range.
        let mut trimmed_forwards: HashMap<u32, Vec<(u32, u32)>> =
            HashMap::with_capacity(self.scanned_tables.len());
        let mut forward_ranges: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
        let mut trimmed_fwd = 0usize;
        for (&table, st) in &self.scanned_tables {
            let fwd = if st.known_len.is_none() {
                let mut out = Vec::with_capacity(st.forward.len());
                for &(slot, target) in &st.forward {
                    if slot > table && forward_starts.contains(&slot) {
                        trimmed_fwd += st.forward.len() - out.len();
                        break;
                    }
                    out.push((slot, target));
                }
                out
            } else {
                st.forward.clone()
            };
            if is_forward_table(st)
                && let (Some(&(first, _)), Some(&(last, _))) = (fwd.first(), fwd.last())
            {
                forward_ranges.push((table, first..last.saturating_add(4)));
            }
            trimmed_forwards.insert(table, fwd);
        }

        // Step 2: for every forward table, truncate backward entries before entering any
        // other forward table's trimmed forward range.
        let mut trimmed_bwd = 0usize;
        let tables: Vec<u32> = self.scanned_tables.keys().copied().collect();
        for table in tables {
            let fwd = trimmed_forwards.remove(&table).unwrap_or_default();
            let bwd = {
                let st = &self.scanned_tables[&table];
                if is_forward_table(st) {
                    let mut out = Vec::with_capacity(st.backward.len());
                    for &(slot, target) in &st.backward {
                        if forward_ranges
                            .iter()
                            .any(|(other, r)| *other != table && r.contains(&slot))
                        {
                            trimmed_bwd += st.backward.len() - out.len();
                            break;
                        }
                        out.push((slot, target));
                    }
                    out
                } else {
                    st.backward.clone()
                }
            };
            self.apply_table_slots(table, &fwd, &bwd);
        }

        if trimmed_fwd > 0 || trimmed_bwd > 0 {
            log::debug!(
                "jump tables: trimmed {trimmed_fwd} forward and {trimmed_bwd} backward bleed \
                 entries across adjacent tables"
            );
        }
    }
}
