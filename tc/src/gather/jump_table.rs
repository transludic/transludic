//! Scanning for jump tables.
//!
//! Code will look like
//!   jmp [addr + eax*4]
//! and this code scans the addresses found at addr to find the targets of the jmp.

use std::collections::HashMap;

use super::{Traverse, ranges};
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

/// Per-jump proven index bound (ranges.rs; in 64-bit code from the jump's own block).
/// Stored per dispatch instruction `ip` rather than per table so a bounded jump and an
/// unbounded jump sharing a table never interfere in either discovery order (H192).
#[derive(Clone, Copy)]
pub(super) struct BoundedJump {
    /// The first index: below 0 for `sub ecx, 4; jb ...; jmp [ecx*4 + table]`.
    pub(super) first: i32,
    pub(super) len: usize,
    /// `Some(base)` for 64-bit relative offset tables; `None` for 32-bit absolute tables.
    pub(super) rel_base: Option<u32>,
}

/// Slots read during discovery for one jump/call table, kept separately by direction so
/// adjacent back-to-back tables can be trimmed once every table in the module is known.
#[derive(Default)]
pub(super) struct ScannedTable {
    /// Forward `(slot_addr, target)` entries (`slot_addr >= table`), ascending by `slot_addr`.
    pub(super) forward: Vec<(u32, u32)>,
    /// Backward `(slot_addr, target)` entries (`slot_addr < table`), descending by `slot_addr`.
    pub(super) backward: Vec<(u32, u32)>,
    /// Total forward slots scanned (including leading/trailing non-code slots under `known_len`).
    pub(super) forward_read: usize,
    /// Total backward slots scanned.
    pub(super) backward_read: usize,
}

impl<'a> Traverse<'a> {
    /// Whether `table` (and every scanned range read from it) lies wholly in non-writable
    /// mapped sections of a Windows module. Writable sections (e.g. `.data`) can be modified
    /// at run time, so a jump table there must not be trusted as a complete list of
    /// indirect-jump targets (H90).
    pub(super) fn is_readonly_table(&self, table: u32) -> bool {
        self.is_readonly_span(table, None)
    }

    /// Like `is_readonly_table`, also requiring `[table, table + slots * 4)` to stay out of
    /// writable sections (including leading/trailing non-code slots).
    pub(super) fn is_readonly_range(&self, table: u32, slots: usize) -> bool {
        let end = table.saturating_add((slots as u32).saturating_mul(4));
        self.is_readonly_span(table, (slots > 0).then_some(table..end))
    }

    fn is_readonly_span(&self, table: u32, extra: Option<std::ops::Range<u32>>) -> bool {
        let Module::Windows(m) = self.module else {
            return false;
        };
        if m.writable.iter().any(|r| r.contains(&table)) {
            return false;
        }
        let overlaps_writable = |range: &std::ops::Range<u32>| {
            m.writable
                .iter()
                .any(|w| w.start < range.end && range.start < w.end)
        };
        if let Some(range) = extra
            && overlaps_writable(&range)
        {
            return false;
        }
        if let Some(ranges) = self.table_ranges.get(&table) {
            for range in ranges {
                if overlaps_writable(range) {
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
        let (backward, backward_read) = if known_len.is_none() {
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
        self.record_scanned_table(table, forward, backward, forward_read, backward_read);
        found
    }

    /// Valid `(slot_addr, target)` pairs in the `count` slots of `table` from `first` on
    /// (for a proven same-block or verified cross-block bound, H103).
    pub(super) fn bounded_slots(&self, table: u32, first: i32, count: usize) -> Vec<(u32, u32)> {
        let code = self.module.code_memory();
        let mut out = Vec::new();
        let mut addr = table.wrapping_add_signed(4 * first);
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

    /// Valid forward targets in the first `count` slots of a 64-bit relative offset table.
    pub(super) fn bounded_rel_forward_targets(
        &self,
        table: u32,
        base: u32,
        count: usize,
    ) -> Vec<u32> {
        let code = self.module.code_memory();
        let mut out = Vec::new();
        let mut addr = table;
        for _ in 0..count {
            if addr as usize + 4 > self.mem.bytes.len() {
                break;
            }
            let target = base.wrapping_add(self.mem.read::<u32>(addr));
            if code.contains(&target) && self.is_case(target, true) {
                out.push(target);
            }
            let Some(next) = addr.checked_add(4) else {
                break;
            };
            addr = next;
        }
        out
    }

    /// Valid targets for a jump with proven bound `bj`.
    pub(super) fn bounded_targets_for(&self, table: u32, bj: BoundedJump) -> Vec<u32> {
        match bj.rel_base {
            Some(base) => self.bounded_rel_forward_targets(table, base, bj.len),
            None => (self.bounded_slots(table, bj.first, bj.len).into_iter())
                .map(|(_, target)| target)
                .collect(),
        }
    }

    /// Whether `targets` are all the cases the jump at `jmp` has: its bound is proven and every
    /// entry is one of them, or no address of code. A table without a bound ends for the scan at
    /// the first word that doesn't look like a case, and that may be one.
    pub(super) fn reads_whole_table(&self, jmp: u32, table: u32, targets: &[u32]) -> bool {
        let Some(&bj) = self.bounded_table_len.get(&jmp) else {
            return false;
        };
        let Some(base) = bj.rel_base else {
            let index = (bj.first, bj.first + bj.len as i32 - 1);
            return ranges::reads_only(self.module, self.mem, table, index, targets);
        };
        (0..bj.len as u32).all(|n| {
            let at = table.wrapping_add(4 * n);
            at as usize + 4 <= self.mem.bytes.len() && {
                let target = base.wrapping_add(self.mem.read::<u32>(at));
                targets.contains(&target) || !self.module.code_memory().contains(&target)
            }
        })
    }

    /// Read consecutive code pointers from `table`, stepping by `direction`
    /// entries. Without a known length, stops at the first value that isn't
    /// plausible code; with one, reads exactly that many and skips the rest.
    /// Returns `(valid_slots, slots_read)`, where each slot is `(slot_addr, target)`.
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
        self.record_scanned_table(table, forward, Vec::new(), read, 0);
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
        forward_read: usize,
        backward_read: usize,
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
        entry.forward_read = entry.forward_read.max(forward_read);
        entry.backward_read = entry.backward_read.max(backward_read);
        let merged_fwd = entry.forward.clone();
        let merged_bwd = entry.backward.clone();
        let fwd_read = entry.forward_read;
        let bwd_read = entry.backward_read;
        self.apply_table_slots(table, &merged_fwd, &merged_bwd);
        self.update_table_ranges(table, fwd_read, bwd_read);
        // Mark valid table slots as data so prologue scanning doesn't look inside them.
        if let (Some(&(first, _)), Some(&(last, _))) = (merged_fwd.first(), merged_fwd.last()) {
            self.data_ranges.push(first..last.saturating_add(4));
        }
        if let (Some(&(first, _)), Some(&(last, _))) = (merged_bwd.first(), merged_bwd.last()) {
            self.data_ranges.push(last..first.saturating_add(4));
        }
    }

    /// Record the full scanned byte spans of `table` (including leading and trailing non-code
    /// slots read under a known length) so `is_readonly_table` checks every read slot against
    /// writable sections.
    pub(super) fn update_table_ranges(
        &mut self,
        table: u32,
        forward_read: usize,
        backward_read: usize,
    ) {
        let mut ranges = Vec::new();
        if forward_read > 0 {
            let end = table.saturating_add((forward_read as u32).saturating_mul(4));
            if end > table {
                ranges.push(table..end);
            }
        }
        if backward_read > 0 {
            let start = table.saturating_sub((backward_read as u32).saturating_mul(4));
            if start < table {
                ranges.push(start..table);
            }
        }
        if ranges.is_empty() {
            self.table_ranges.remove(&table);
        } else {
            self.table_ranges.insert(table, ranges);
        }
    }

    /// Populate `table_targets[table]` from `forward` (ascending by slot address) and
    /// `backward` (descending by slot address).
    fn apply_table_slots(&mut self, table: u32, forward: &[(u32, u32)], backward: &[(u32, u32)]) {
        let mut targets = Vec::with_capacity(forward.len() + backward.len());
        targets.extend(forward.iter().map(|&(_, target)| target));
        targets.extend(backward.iter().map(|&(_, target)| target));
        if targets.is_empty() {
            self.table_targets.remove(&table);
        } else {
            self.table_targets.insert(table, targets);
        }
    }

    /// Trim entries where back-to-back unbounded jump tables are suspected to bleed into each
    /// other, while NEVER claiming completeness for any jump whose target list was cut without
    /// a proven bound (H181-H183, H190, H192, H193).
    ///
    /// Runs once after all discovery, block splitting, and cross-block bound resolution:
    /// - Jumps with a proven bound (`bounded_table_len`) always use their exact `0..bound`
    ///   forward slots and stay complete; they are never trimmed.
    /// - For unbounded scans, forward slots stopping at another forward table (`other != table`,
    ///   so a table with a leading non-code slot never trims itself, H183) and backward slots
    ///   entering another forward table's range are split off as suspected bleed:
    ///   1. The trimmed probable targets stay in `table_targets[table]` for fast intra-function
    ///      dispatch (preventing cross-switch phantom loops and x87 depth mismatches).
    ///   2. The table is marked in `trimmed_tables`, so every unbounded jump using it is marked
    ///      in `incomplete_jumps` (preserving flags, registers, and x87 on the fallback exit to
    ///      the runtime dispatcher, never treating it as unreachable `table_default`). Any real
    ///      target split off (e.g. overlapping interior tables H181, biased bases H181, negative
    ///      indices H182) is already discovered and dispatched cleanly at run time without
    ///      polluting another function's `taken` set.
    pub(super) fn trim_adjacent_tables(&mut self) {
        self.trimmed_tables.clear();
        if self.scanned_tables.len() < 2 {
            return;
        }
        // Per-table maximum proven forward bound (from per-jump `bounded_table_len`).
        let mut bounded_tables: HashMap<u32, usize> = HashMap::new();
        for (&jmp, &table) in &self.jump_table_of {
            if let Some(&bj) = self.bounded_table_len.get(&jmp)
                && let len = (bj.first as i64 + bj.len as i64).max(0) as usize
                && len > 0
            {
                bounded_tables
                    .entry(table)
                    .and_modify(|m| *m = (*m).max(len))
                    .or_insert(len);
            }
        }
        let is_forward_table = |table: u32, st: &ScannedTable| {
            st.forward.len() >= 2 || (bounded_tables.contains_key(&table) && !st.forward.is_empty())
        };
        // Map each forward table's first valid slot -> owning table base(s), so a table with a
        // leading non-code slot (first valid slot > table base) never trims against itself.
        let mut forward_starts: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&table, st) in &self.scanned_tables {
            if is_forward_table(table, st) {
                forward_starts
                    .entry(st.forward[0].0)
                    .or_default()
                    .push(table);
            }
        }

        // Step 1: truncate unbounded forward scans at the first slot > table that begins another
        // forward table (`other != table`), and collect each forward table's forward byte range.
        let mut trimmed_forwards: HashMap<u32, (Vec<(u32, u32)>, Vec<u32>)> =
            HashMap::with_capacity(self.scanned_tables.len());
        let mut forward_ranges: Vec<(u32, std::ops::Range<u32>)> = Vec::new();
        let mut trimmed_fwd = 0usize;
        for (&table, st) in &self.scanned_tables {
            let mut out = Vec::with_capacity(st.forward.len());
            let mut dropped = Vec::new();
            for (idx, &(slot, target)) in st.forward.iter().enumerate() {
                if slot > table
                    && forward_starts
                        .get(&slot)
                        .is_some_and(|owners| owners.iter().any(|&o| o != table))
                {
                    dropped.extend(st.forward[idx..].iter().map(|&(_, t)| t));
                    trimmed_fwd += st.forward.len() - idx;
                    break;
                }
                out.push((slot, target));
            }
            if let Some(&max_bound) = bounded_tables.get(&table) {
                let end = table.saturating_add((max_bound as u32).saturating_mul(4));
                if end > table {
                    forward_ranges.push((table, table..end));
                }
            } else if is_forward_table(table, st)
                && let (Some(&(first, _)), Some(&(last, _))) = (out.first(), out.last())
            {
                forward_ranges.push((table, first..last.saturating_add(4)));
            }
            trimmed_forwards.insert(table, (out, dropped));
        }

        // Step 2: for every forward table, truncate backward entries before entering any
        // other forward table's forward range. Purely backward-indexed tables (e.g. MSVC
        // `memcpy` `jmp [ecx*4 + table_end]` with no forward table at `table_end`) keep all
        // of their backward entries.
        let mut trimmed_bwd = 0usize;
        let tables: Vec<u32> = self.scanned_tables.keys().copied().collect();
        for table in tables {
            let (fwd, fwd_dropped) = trimmed_forwards.remove(&table).unwrap_or_default();
            let (bwd, bwd_dropped) = {
                let st = &self.scanned_tables[&table];
                if is_forward_table(table, st) {
                    let mut out = Vec::with_capacity(st.backward.len());
                    let mut dropped = Vec::new();
                    for (idx, &(slot, target)) in st.backward.iter().enumerate() {
                        if forward_ranges
                            .iter()
                            .any(|(other, r)| *other != table && r.contains(&slot))
                        {
                            dropped.extend(st.backward[idx..].iter().map(|&(_, t)| t));
                            trimmed_bwd += st.backward.len() - idx;
                            break;
                        }
                        out.push((slot, target));
                    }
                    (out, dropped)
                } else {
                    (st.backward.clone(), Vec::new())
                }
            };
            self.apply_table_slots(table, &fwd, &bwd);
            if !fwd_dropped.is_empty() || !bwd_dropped.is_empty() {
                let mut dropped = fwd_dropped;
                dropped.extend(bwd_dropped);
                self.trimmed_tables.insert(table, dropped);
            }
        }

        if trimmed_fwd > 0 || trimmed_bwd > 0 {
            log::debug!(
                "jump tables: split {trimmed_fwd} forward and {trimmed_bwd} backward suspected \
                 bleed entries across {} adjacent tables (marked incomplete for sound dispatch)",
                self.trimmed_tables.len()
            );
        }
    }
}
