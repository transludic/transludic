//! Code addresses that something other than the code's own direct control flow names.
//!
//! Discovery reaches a block in one of two ways. Direct control flow: a branch or call with
//! its target in the instruction, falling through, or a switch through a jump table gather
//! recognised (the jump is then a branch to that table's labels). Or the address is written
//! down somewhere as a value: an export, a relocated word, an immediate in an instruction, a
//! word found by scanning memory, an address on the command line. Only the second kind can
//! reach run-time dispatch from outside the function the block is in (an indirect call or
//! jump, a callback Windows makes, an exception handler, a return address the program
//! pushed), so these are the blocks that have to stay enterable by address; function-mode
//! codegen's kept-entry list starts from this set (codegen/kept.rs).
//!
//! Everything is recorded where discovery finds it and judged once at the end, when every
//! jump table is known: a word in a recognised jump table is a label of that switch, not a
//! name.
//!
//! What counts as written down in a 32-bit Windows module (deusex-web issue 3445). With
//! relocations: the relocated words, nothing else in the image, but for a block that starts at an
//! operand's value (`value`): it counts, relocated or not. Without: such an operand, and
//! any four bytes of data, or of code nobody decoded, at any alignment, but not of the resources,
//! which hold offsets, or of the names of C++ types (`type_names`), whose end reads as an address
//! around 0x404000 ("a@@" and its zero: 0x404061).
//! Four bytes across the fields of decoded instructions are no address the program uses, unless what
//! was decoded is a table of pointers taken for code. **Known limit:** those don't count, as there are
//! far more of the first kind, and each costs a second body. The log names the aligned ones
//! (`log_words_in_code`); a program that goes there has to be stopped at run time (issue 3445).
//!
//! An address in the middle of a block ends the block there (`split_at_named`), if an instruction
//! starts at it. Only a whole operand, a relocated word or an aligned one of data does that: numbers and
//! letters read as addresses at every other place, and a split costs speed where a loop runs over it.
//! An unaligned pointer to the middle of a block (in packed data) therefore gets no block, and an
//! address inside an instruction gets none either: neither has a row in the code map. Going there
//! stops the program, or runs the interpreter where there is one, which may find a register never set:
//! the run time has to catch these too (issue 3445).
//!
//! The cases of a table that is completely known are the switch's own, unless something else names
//! the table, or a jump may read on into it from the table next to it (`note_used_tables`). Where two
//! such jumps' tables are neighbours, neither is completely known, and neither's cases are opened for
//! the other: that, too, is for the run time to catch.
//!
//! Erring towards "taken" only costs speed. Missing one can give a wrong value: IR mode goes by
//! this set for what a call through a pointer hands over and gets back (codegen/tcir_facts.rs). A
//! block entered by an address this set lacks may find a register it reads never set, and one it
//! returns, or its callee does, dropped. That the interpreter runs such a block when nothing else
//! does doesn't help: its caller is compiled. Never seen: an address only made at run time (a table
//! of offsets, such as the landing pads of MinGW's C++).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;

use iced_x86::{FlowControl, Instruction, Mnemonic, OpKind};

use super::{EntryPoint, Traverse};
use crate::{BlockType, Instr, Module, WindowsModule};

#[derive(Default)]
pub(super) struct Taken {
    /// Addresses named outright: scan hits promoted to functions, words of tables of code
    /// pointers, the units of an unrolled loop a computed jump enters. Immediates are read from
    /// the blocks at the end (`value`).
    named: Vec<u32>,
    /// (address of a word, the code address it holds): what a memory scan found, and the
    /// operand of an indirect jump through memory. Relocated words come from the module.
    stored: Vec<(u32, u32)>,
}

impl Taken {
    pub fn name(&mut self, addr: u32) {
        self.named.push(addr);
    }

    pub fn store(&mut self, at: u32, addr: u32) {
        self.stored.push((at, addr));
    }
}

/// The 4-byte values of `image` within `range`, each with its place, at any alignment.
pub(crate) fn words_in(image: &[u8], range: Range<u32>) -> impl Iterator<Item = (u32, u32)> {
    let words = image.windows(4).enumerate();
    words.filter_map(move |(at, w)| {
        let v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        range.contains(&v).then_some((at as u32, v))
    })
}

/// The names of types that MSVC's C++ keeps for `typeid` and `catch` in `image` within `data`, each up
/// to its zero, and that included: ".?A", the kind (V a class, U a struct, T a union, W an enum) and
/// the type, which ends in "@@".
fn type_names(image: &[u8], data: &Range<u32>) -> Vec<Range<u32>> {
    let Some(bytes) = image.get(data.start as usize..data.end as usize) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at + 4 < bytes.len() {
        let text = &bytes[at..];
        let is = text.starts_with(b".?A") && matches!(text[3], b'V' | b'U' | b'T' | b'W');
        let name = text[4..].iter().take_while(|c| c.is_ascii_graphic());
        let len = if is { 4 + name.count() } else { 0 };
        if is && text[4..len].ends_with(b"@@") && text.get(len) == Some(&0) {
            let start = data.start + at as u32;
            out.push(start..start + len as u32 + 1);
        }
        at += len.max(1);
    }
    out
}

/// The code address `i` makes a value of: any 32-bit immediate, whichever instruction carries
/// it, or the displacement of a `lea`.
fn value(i: &Instruction, code: &Range<u32>) -> Option<u32> {
    let v = if i.mnemonic() == Mnemonic::Lea {
        i.memory_displacement32()
    } else if (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Immediate32) {
        i.immediate32()
    } else {
        return None;
    };
    code.contains(&v).then_some(v)
}

impl<'a> Traverse<'a> {
    /// The module, if IR mode's callers through pointers go by what is taken: 32-bit Windows code.
    fn pointers_matter(&self) -> Option<&'a WindowsModule> {
        match self.module {
            Module::Windows(m) if m.bits == 32 && !m.flat_dos => Some(m),
            _ => None,
        }
    }

    /// Whether the image says which of its words are addresses.
    fn relocated(m: &WindowsModule) -> bool {
        !m.reloc_code.is_empty() || !m.reloc_data.is_empty()
    }

    /// From the first block to the end of the last.
    fn block_span(&self) -> Range<u32> {
        let first = self.blocks.keys().next().map_or(0, |&a| a);
        let end = self.decoded().last().map_or(0, |&(_, end)| end);
        first..end.max(first)
    }

    /// The decoded instructions' bytes, by start; the second is the end of that run or of the one
    /// before it that reaches further (blocks may overlap).
    fn decoded(&self) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (&start, b) in &self.blocks {
            if let BlockType::Instrs(is) = &b.ty
                && let Some(i) = is.last()
            {
                let before = out.last().map_or(0, |&(_, end)| end);
                out.push((start, before.max(i.next_ip().to_addr())));
            }
        }
        out
    }

    /// The jumps through a table that is completely known: all of a jump's targets are cases found.
    /// By the jump: the table, and the bytes the jump reads of it.
    fn complete_tables(&self) -> BTreeMap<u32, (u32, Range<u32>)> {
        let whole = |(&jmp, &t): (&u32, &u32)| {
            let b = *self.bounded_table_len.get(&jmp)?;
            let mut cases = self.bounded_targets_for(t, b);
            cases.retain(|a| self.blocks.contains_key(a));
            let lo = t.wrapping_add_signed(4 * b.first);
            self.reads_whole_table(jmp, t, &cases)
                .then_some((jmp, (t, lo..lo.saturating_add(4 * b.len as u32))))
        };
        self.jump_table_of.iter().filter_map(whole).collect()
    }

    /// Whether `i` is a jump through a table (not a call), its cases all known or not.
    fn switch_jump(&self, i: &Instr) -> bool {
        let at = i.ip.to_addr();
        i.iced.flow_control() == FlowControl::IndirectBranch
            && (self.jump_table_of.contains_key(&at)
                || self.incomplete_jmp_tables.contains_key(&at))
    }

    /// The addresses in `range` that the image has written down, with their places, but for the
    /// words of jump tables (see the module comment) and the operands of those tables' own jumps. A
    /// table in a data section is known by its jump alone (`data_ranges` has the ones between code).
    fn words(&self, m: &WindowsModule, range: Range<u32>) -> Vec<(u32, u32)> {
        self.words_of(m, range, false)
    }

    /// `words`, or if `code` those that don't count: across the fields of decoded instructions, in a
    /// module without relocations.
    fn words_of(&self, m: &WindowsModule, range: Range<u32>, code: bool) -> Vec<(u32, u32)> {
        let complete = self.complete_tables();
        // A switch's jump is code beyond doubt, and its operand no other use of the table.
        let jumps: Vec<Range<u32>> = (self.blocks.values())
            .filter_map(|b| match &b.ty {
                BlockType::Instrs(is) => is.last(),
                _ => None,
            })
            .filter(|i| self.switch_jump(i))
            .map(|i| i.ip.to_addr()..i.next_ip().to_addr())
            .collect();
        let tables = complete.values().map(|(_, r)| r).chain(&self.data_ranges);
        let label = |at: u32| tables.clone().chain(&jumps).any(|r| r.contains(&at));
        if Self::relocated(m) {
            let words = m.reloc_code.iter().chain(&m.reloc_data).copied();
            return words
                .filter(|&(at, v)| !code && range.contains(&v) && !label(at))
                .collect();
        }
        let resources = m.resources.clone().unwrap_or(0..0);
        let decoded = self.decoded();
        let in_code = |at: u32| {
            let n = decoded.partition_point(|&(start, _)| start < at + 4);
            n > 0 && decoded[n - 1].1 > at
        };
        let names: Vec<Range<u32>> = (m.initialized_data.iter())
            .flat_map(|data| type_names(&self.mem.bytes, data))
            .collect();
        words_in(&self.mem.bytes, range)
            .filter(|&(at, _)| in_code(at) == code && !label(at))
            .filter(|(at, _)| !resources.contains(at) && !names.iter().any(|n| n.contains(at)))
            .collect()
    }

    /// The aligned words across the fields of decoded instructions that hold the address of an
    /// instruction which nothing opens, with that address: where a table of pointers was taken for
    /// code, its entries (the known limit in the module comment). `taken`: sorted.
    pub(super) fn words_in_code(&self, taken: &[u32]) -> Vec<(u32, u32)> {
        let Some(m) = self.pointers_matter() else {
            return Vec::new();
        };
        let mut out = self.words_of(m, self.block_span(), true);
        out.retain(|&(at, v)| {
            at % 4 == 0
                && taken.binary_search(&v).is_err()
                && (self.blocks.contains_key(&v) || self.inside_a_block(v))
        });
        out
    }

    /// One line on `words_in_code`: each word and what it points at, or how many.
    pub(super) fn log_words_in_code(&self, taken: &[u32]) {
        let words = self.words_in_code(taken);
        let list = match &words[..] {
            [] => return,
            few @ ([_] | [_, _] | [_, _, _] | [_, _, _, _]) => (few.iter())
                .map(|(at, v)| format!("{at:08x} -> {v:08x}"))
                .collect::<Vec<_>>()
                .join(", "),
            many => format!("{} words, the first at {:08x}", many.len(), many[0].0),
        };
        log::info!(
            "taken: bytes of instructions that read as the address of one, and don't count: {list}"
        );
    }

    /// Splits each block at the addresses in it that are written down, as a jump there would, so
    /// that they have a way in (deusex-web issue 3445): by operands, relocated words and aligned ones.
    pub(super) fn split_at_named(&mut self) {
        let Some(m) = self.pointers_matter() else {
            return;
        };
        let mut asked = HashSet::new();
        loop {
            let span = self.block_span();
            let words = self.words(m, span.clone());
            let mut named: BTreeSet<u32> = (words.into_iter())
                .filter(|(at, _)| Self::relocated(m) || at % 4 == 0)
                .map(|(_, v)| v)
                .collect();
            if !Self::relocated(m) {
                for b in self.blocks.values() {
                    if let BlockType::Instrs(is) = &b.ty {
                        named.extend(is.iter().filter_map(|i| value(&i.iced, &span)));
                    }
                }
            }
            // One in a jump table names the table, even where a pass still has it for code.
            let in_table = |a: u32| self.data_ranges.iter().any(|r| r.contains(&a));
            named.retain(|&a| self.inside_a_block(a) && !in_table(a) && asked.insert(a));
            if named.is_empty() {
                break;
            }
            for a in named {
                log::debug!("taken: {a:08x} is written down: a way into the middle of a block");
                self.mark_entry_edge(a);
                self.queue.enqueue(self.module.local_addr(a));
            }
            self.drain();
        }
    }

    /// The tables whose cases other code may go to: an instruction or a word in the image names the
    /// table or an address inside it. Whether there are more than were known.
    ///
    /// A switch's own jump doesn't count: the cases found are its known targets. (C libraries'
    /// memcpy has two tables that overlap.) One with a case nobody may have found uses the complete
    /// tables that its own lies in, the ones that follow without a gap, and the ones in front but for
    /// the jumps in `forward`, which are known to read nothing there: its own table may go on in them.
    pub(super) fn note_used_tables(&mut self, forward: &HashSet<u32>) -> bool {
        let Some(m) = self.pointers_matter() else {
            return false;
        };
        // Each table and the bytes of its entries.
        let mut tables: BTreeMap<u32, Vec<Range<u32>>> = BTreeMap::new();
        let read = |jmp: &u32, t: u32| {
            self.bounded_table_len.get(jmp).map(|b| {
                let lo = t.wrapping_add_signed(4 * b.first);
                lo..lo.saturating_add(4 * b.len as u32)
            })
        };
        for (jmp, &t) in &self.jump_table_of {
            let read = match read(jmp, t) {
                Some(r) => vec![r],
                None => self.table_ranges.get(&t).cloned().unwrap_or_default(),
            };
            tables.entry(t).or_default().extend(read);
        }
        let ranges = || tables.values().flatten();
        let (Some(&first), Some(&last)) = (tables.keys().next(), tables.keys().next_back()) else {
            return false;
        };
        let lo = ranges()
            .map(|r| r.start)
            .min()
            .map_or(first, |a| a.min(first));
        let hi = ranges().map(|r| r.end).max().map_or(last, |a| a.max(last));
        let hull = lo..hi.saturating_add(1);
        let named = |v: u32| {
            let of = move |(t, r): &(&u32, &Vec<Range<u32>>)| {
                **t == v || r.iter().any(|r| r.contains(&v))
            };
            tables.iter().filter(of).map(|(&t, _)| t)
        };
        let complete = self.complete_tables();
        let mut used = HashSet::new();
        for (_, v) in self.words(m, hull.clone()) {
            used.extend(named(v));
        }
        for b in self.blocks.values() {
            let BlockType::Instrs(is) = &b.ty else {
                continue;
            };
            for i in is {
                for n in 0..i.iced.op_count() {
                    let v = match i.iced.op_kind(n) {
                        OpKind::Immediate32 => i.iced.immediate32(),
                        OpKind::Memory => i.iced.memory_displacement32(),
                        _ => continue,
                    };
                    if hull.contains(&v) && !self.switch_jump(i) {
                        used.extend(named(v));
                    }
                }
            }
        }
        for (t, _) in complete.values().filter(|(t, _)| used.contains(t)) {
            log::debug!("taken: other code names the table {t:08x}");
        }
        for (&jmp, &t) in self.jump_table_of.iter().chain(&self.incomplete_jmp_tables) {
            if complete.contains_key(&jmp) {
                continue;
            }
            let scanned = self.table_ranges.get(&t).into_iter().flatten();
            let mut hi = scanned.clone().map(|r| r.end).fold(t, u32::max);
            let mut lo = match forward.contains(&jmp) {
                true => t,
                false => scanned.map(|r| r.start).fold(t, u32::min),
            };
            let mut left: Vec<&(u32, Range<u32>)> = complete.values().collect();
            loop {
                let next = left.iter().position(|(_, r)| {
                    r.end > t && r.start <= hi
                        || !forward.contains(&jmp) && r.start < t && r.end >= lo
                });
                let Some(next) = next else {
                    break;
                };
                let (other, r) = left.swap_remove(next);
                log::debug!(
                    "taken: jump at {jmp:08x}: its table {t:08x} may go on into {other:08x}"
                );
                used.insert(*other);
                (lo, hi) = (lo.min(r.start), hi.max(r.end));
            }
        }
        let before = self.used_tables.len();
        self.used_tables.extend(used);
        self.used_tables.len() > before
    }

    /// The blocks whose address is taken (see the module comment), sorted.
    pub(super) fn taken(&self) -> Vec<u32> {
        // Words of recognised jump tables (jump_table.rs marks each table it read as data).
        let label = |at: u32| self.data_ranges.iter().any(|r| r.contains(&at));
        let mut out: HashSet<u32> = self.taken.named.iter().copied().collect();
        let relocated: &[(u32, u32)] = match self.module {
            Module::Windows(m) => {
                out.extend(m.exports.iter().copied());
                out.extend(m.func_starts.iter().copied());
                &m.reloc_code
            }
            Module::DOS(_) => &[],
        };
        // Read from the code that was found, whether discovery goes by immediates
        // (--scan-immediates) or not. Segmented and 64-bit modules keep every block.
        if !self.module.segment_addressed() {
            let code = self.module.code_memory();
            for b in self.blocks.values() {
                let BlockType::Instrs(ins) = &b.ty else {
                    continue;
                };
                out.extend(ins.iter().filter_map(|i| value(&i.iced, &code)));
            }
        }
        // Written down in the image, whether discovery goes by it (--scan-memory) or not.
        if let Some(m) = self.pointers_matter() {
            let blocks = self.block_span();
            out.extend(self.words(m, blocks).into_iter().map(|(_, v)| v));
        } else {
            // Without either, a code address written into data goes unseen: its block is then no
            // entry, and isn't counted as one that a pointer reaches (see above).
            if relocated.is_empty()
                && !self.gather.scan_memory
                && matches!(self.module, Module::Windows(_))
            {
                log::warn!(
                    "taken: the module has no relocations and its memory isn't scanned \
                     (--scan-memory): code addresses stored as data are not seen"
                );
            }
            let stored = relocated.iter().chain(&self.taken.stored);
            out.extend(stored.filter(|&&(at, _)| !label(at)).map(|&(_, v)| v));
        }
        // Words of a table reached by a `call`, or by an incomplete indirect `jmp` (H85/H90,
        // where the jump is not in `jump_table_of` and dispatches at run time), stay enterable
        // even when the table itself lives in a code section (and is in `data_ranges`).
        // So do those of a table that something else uses.
        let called = (self.called_tables.iter()).chain(self.incomplete_jmp_tables.values());
        for table in called.chain(&self.used_tables) {
            if let Some(targets) = self.table_targets.get(table) {
                out.extend(targets.iter().copied());
            }
        }
        // `table_targets` has lost the cases behind the start of another table.
        for (jmp, (t, _)) in self.complete_tables() {
            if self.used_tables.contains(&t) {
                out.extend(self.bounded_targets_for(t, self.bounded_table_len[&jmp]));
            }
        }
        // What the caller listed. A relocated word's value is in these lists too (main.rs
        // passes the ones stored in data as entry points and the ones stored in code as
        // candidates); where the word is decides for it, above.
        let by_word: HashSet<u32> = relocated.iter().map(|&(_, v)| v).collect();
        out.insert(self.module.entry_point().to_addr());
        for e in &self.gather.entry_points {
            match e {
                EntryPoint::Single(ip) => {
                    let a = ip.to_addr();
                    if !by_word.contains(&a) {
                        out.insert(a);
                    }
                }
                // Decoded end to end: nothing says how its blocks are reached.
                EntryPoint::Range(r) => {
                    let range = r.start.to_addr()..r.end.to_addr();
                    out.extend(self.blocks.range(range).map(|(&a, _)| a));
                }
            }
        }
        let listed = self.gather.candidates.iter().copied();
        out.extend(listed.filter(|a| !by_word.contains(a)));
        let mut out: Vec<u32> = out
            .into_iter()
            .filter(
                |a| matches!(self.blocks.get(a), Some(b) if matches!(b.ty, BlockType::Instrs(_))),
            )
            .collect();
        out.sort_unstable();
        log::info!(
            "taken: {} of {} blocks have their address taken ({} relocated words, {} labels of \
             recognised jump tables among them)",
            out.len(),
            self.blocks.len(),
            relocated.len(),
            relocated.iter().filter(|&&(at, _)| label(at)).count()
        );
        out
    }
}
