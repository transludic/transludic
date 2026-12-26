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
//! Erring towards "taken" only costs speed. Missing one can give a wrong value: IR mode goes by
//! this set for what a call through a pointer hands over and gets back (codegen/tcir_facts.rs,
//! deusex-web issue 3445). A block entered by an address this set lacks may find a register it
//! reads never set, and one it returns, or its callee does, dropped. That the interpreter runs
//! such a block when nothing else does doesn't help: its caller is compiled.

use std::collections::HashSet;
use std::ops::Range;

use iced_x86::{Instruction, Mnemonic, OpKind};

use super::{EntryPoint, Traverse};
use crate::{BlockType, Module};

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
        // Words of a table reached by a `call`, or by an incomplete indirect `jmp` (H85/H90,
        // where the jump is not in `jump_table_of` and dispatches at run time), stay enterable
        // even when the table itself lives in a code section (and is in `data_ranges`).
        for table in (self.called_tables.iter()).chain(self.incomplete_jmp_tables.values()) {
            if let Some(targets) = self.table_targets.get(table) {
                out.extend(targets.iter().copied());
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
