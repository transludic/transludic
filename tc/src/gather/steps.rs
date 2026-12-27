//! An instruction that tc IR mode leaves to an interpreter step ends its block (deusex-web
//! issue 2958; codegen/tcir_steps.rs).
//!
//! The runtime runs the instruction and dispatches to the one after it, which finds compiled
//! code only at the start of one of tc's blocks: anywhere else the interpreter would run on.
//! So the block is split there, as a jump to that address would split it. The new block follows
//! its other half, so it is not a function's entry, and a loop keeps its entries: the address
//! is reached from the outside only by that dispatch.

use std::collections::HashSet;

use super::Traverse;
use crate::BlockType;
use crate::codegen::{Steps, carries_on};

impl<'a> Traverse<'a> {
    /// At the very end of a discovery pass, as `split_at_continuations`: split the blocks after
    /// each stepped instruction. Only in IR mode (`steps`).
    pub(super) fn split_after_steps(&mut self) {
        let Some(steps) = self.steps.filter(|_| Steps::apply_to(self.module)) else {
            return;
        };
        let dos = self.module.is_flat_dos();
        // The splits asked for: a place that turns out not to start a block (a jump table's
        // start) is asked for once.
        let mut asked = HashSet::new();
        loop {
            // Each block to decode again, after what follows its steps.
            let mut again = Vec::new();
            for (&start, block) in &self.blocks {
                let BlockType::Instrs(instrs) = &block.ty else {
                    continue;
                };
                let cuts: Vec<_> = (0..instrs.len().saturating_sub(1))
                    .filter(|&n| {
                        let prev = n.checked_sub(1).map(|p| &instrs[p].iced);
                        steps.wants(&instrs[n].iced, prev, dos) && carries_on(&instrs[n].iced)
                    })
                    .map(|n| instrs[n + 1].ip)
                    .filter(|&ip| asked.insert((start, ip.to_addr())))
                    .collect();
                if !cuts.is_empty() {
                    again.push((start, instrs[0].ip, cuts));
                }
            }
            if again.is_empty() {
                break;
            }
            for (start, first, cuts) in again {
                self.blocks.remove(&start);
                // From the last, so that each stops where the next starts.
                for ip in cuts.into_iter().rev().chain([first]) {
                    self.queue.enqueue(ip);
                }
            }
            self.drain();
        }
        if !asked.is_empty() {
            log::info!(
                "tc IR: {} blocks split after an interpreter step",
                asked.len()
            );
        }
    }
}
