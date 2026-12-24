//! Code that runs into a jump table ends there.
//!
//! Compilers put a switch's table of case addresses in the code section, often right after a
//! call that never returns (`call _exit`) and its padding. Nothing says the call doesn't
//! return, so the decode goes on over the padding and into the table, whose bytes decode as
//! instructions no program runs. So the table's start ends the code before it:
//! - a block whose next instruction would start there ends without it (it falls through to an
//!   address that has no block, which the runtime's dispatch gives to the interpreter: what
//!   ran before, had the program ever got there);
//! - nothing is decoded from that address itself, whoever names it;
//! - the padding before it (is_padding) is not a block when nothing else is decoded with it:
//!   the return address of a call before the padding then has no block either, and a scan
//!   hit on the padding makes no function of it.
//!
//! An instruction that only runs across the address is left whole: MSVC's memcpy indexes its
//! tables from 1 (`jmp [eax*4 + table-4]`), where table-4 is the middle of the instruction
//! before the table.
//!
//! A table's start is the displacement of a decoded `jmp/call [reg*4 + table]` in the code of
//! a 32-bit Windows module, where the words at `table` and `table + 4` are both addresses of
//! code. Both, because a table indexed by a negative register is named by its end, where code
//! starts (jump_table.rs), and one instruction's bytes can read as a code address (`call
//! +0x4012` is e8 12 40 00 00).
//!
//! Tables turn up while blocks are decoded, so a block may have been decoded through one that
//! a later block names. Discovery then runs again from the start with the table starts it
//! found (Gather::run), until a pass finds no table that code runs into and has stopped only
//! at tables it found itself. A block whose decode failed inside a table (its bytes or what
//! follows them were no instructions) is no block, as before, and is not decoded again.

use std::collections::HashSet;

use iced_x86::{Mnemonic, OpKind, Register};

use super::Traverse;
use crate::{BlockType, Module};

/// What compilers fill the gap before an aligned table with: nop, int3 and the instructions
/// that change nothing, `lea r, [r+0]` and `mov r, r` (MSVC 7.1's memcpy has lea ecx, [ecx+0]
/// and mov edi, edi before its tables).
pub(super) fn is_padding(i: &iced_x86::Instruction) -> bool {
    match i.mnemonic() {
        Mnemonic::Nop | Mnemonic::Int3 => true,
        Mnemonic::Mov => {
            i.op0_kind() == OpKind::Register
                && i.op1_kind() == OpKind::Register
                && i.op0_register() == i.op1_register()
        }
        Mnemonic::Lea => {
            i.memory_base() == i.op0_register()
                && i.memory_index() == Register::None
                && i.memory_displacement32() == 0
        }
        _ => false,
    }
}

/// Discovery gives up on tables when this many passes haven't settled (see the module's
/// comment): one more pass then finds the blocks as if there were none.
pub(super) const PASSES: usize = 4;

impl<'a> Traverse<'a> {
    /// `table` is the displacement of a `jmp/call [reg*4 + table]` (scan_jump_table): note it
    /// if a table starts there.
    pub(super) fn note_table_start(&mut self, table: u32) {
        if !matches!(self.module, Module::Windows(m) if m.bits == 32 && !m.flat_dos) {
            return;
        }
        let code = self.module.code_memory();
        let entry = |at: u32| {
            code.contains(&at) && at as usize + 4 <= self.mem.bytes.len() && {
                let target = self.mem.read::<u32>(at);
                code.contains(&target) && self.looks_like_code(target)
            }
        };
        if entry(table) && table.checked_add(4).is_some_and(entry) {
            self.table_starts.insert(table);
        }
    }

    /// Whether no code is decoded at `addr`, a table's start an earlier pass found.
    pub(super) fn stop_at(&mut self, addr: u32) -> bool {
        self.stops.contains(&addr) && {
            self.stops_used.insert(addr);
            true
        }
    }

    /// After a pass: the table starts the next pass must stop at, or None when this pass's
    /// blocks stand: no instruction starts where a table does, and every stop this pass
    /// made was at a table it found too.
    pub(super) fn tables_to_stop_at(&self) -> Option<HashSet<u32>> {
        let found_all = self.stops_used.is_subset(&self.table_starts);
        let runs_into = |block: &crate::Block| {
            matches!(&block.ty, BlockType::Instrs(instrs)
                if instrs.iter().any(|i| self.table_starts.contains(&i.ip.to_addr())))
        };
        if found_all && (self.table_starts.is_empty() || !self.blocks.values().any(runs_into)) {
            return None;
        }
        Some(self.table_starts.clone())
    }
}
