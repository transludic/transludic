//! Scanning for jump tables.
//!
//! Code will look like
//!   jmp [addr + eax*4]
//! and this code scans the addresses found at addr to find the targets of the jmp.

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
        // jmp [ecx*4 + table]` reaches table[-4..-1] — so look both ways.
        let (forward, forward_read) = self.scan_jump_table_from(table, 1, known_len);
        let (backward, _) = self.scan_jump_table_from(table, -1, known_len);
        let entry = self.seen_tables.entry(table).or_default();
        if known_len.is_none() {
            entry.unbounded = true;
        }
        entry.slots_read = entry.slots_read.max(forward_read);
        forward + backward
    }

    /// Valid forward targets in the first `count` slots of `table` (for a cross-block bound
    /// verified after all incoming branches are known, H103).
    pub(super) fn bounded_forward_targets(&self, table: u32, count: usize) -> Vec<u32> {
        let code = self.module.code_memory();
        let mut out = Vec::new();
        let mut addr = table;
        for _ in 0..count {
            if addr as usize + 4 > self.mem.bytes.len() {
                break;
            }
            let target = self.mem.read::<u32>(addr);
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

    /// Read consecutive code pointers from `table`, stepping by `direction`
    /// entries. Without a known length, stops at the first value that isn't
    /// plausible code; with one, reads exactly that many and skips the rest.
    /// Returns `(valid_targets_found, slots_read)`.
    fn scan_jump_table_from(
        &mut self,
        table: u32,
        direction: i32,
        known_len: Option<usize>,
    ) -> (usize, usize) {
        let code = self.module.code_memory();
        let limit = known_len.unwrap_or(2048);
        let mut addr = table;
        let mut count = 0;
        let mut found = 0;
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
                self.table_targets.entry(table).or_default().push(target);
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
                found += 1;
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
        if found > 0 {
            // Mark the table as data so prologue scanning doesn't look inside it.
            let range = if direction > 0 {
                table..addr
            } else {
                addr..table
            };
            self.table_ranges
                .entry(table)
                .or_default()
                .push(range.clone());
            self.data_ranges.push(range);
        }
        (found, count)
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
        let (mut addr, mut found, mut read) = (table, 0, 0);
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
                self.table_targets.entry(table).or_default().push(target);
                self.merge_edge_state64(target, case_state);
                self.queue.enqueue(self.module.local_addr(target));
                found += 1;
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
        if found > 0 {
            let range = table..addr;
            self.table_ranges
                .entry(table)
                .or_default()
                .push(range.clone());
            self.data_ranges.push(range);
        }
        found
    }
}
