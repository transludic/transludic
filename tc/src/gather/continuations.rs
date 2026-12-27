//! Where a C++ catch block says the function carries on.
//!
//! MSVC compiles a catch block as code of its own that ends by returning, in eax, the address
//! in the function at which execution carries on: `mov eax, offset L; ret`. The C++ run time
//! calls the catch block and jumps to what it returned (Wine: dlls/msvcrt/except_i386.c
//! call_catch_block, `addr = call_handler(handler, ...)`, then continue_after_catch's `jmp
//! *%eax`; the CallCatchBlock and _JumpToContinuation of the run time a program links do the
//! same). No instruction of the function names L, so it can lie inside a block: in
//! llvm-test-suite's Shootout-C++ except it is the instruction after the `add esp, 4` that
//! follows the try body's call, and every catch then ran the function's tail in the
//! interpreter (deusex-web issue 2968).
//!
//! So each such L starts a block: the block around it is split there, as a jump to L would
//! split it. Only at an instruction of that block; the new block follows its other half, so
//! it is not a function's entry. In 32-bit Windows modules, with --scan-immediates.

use std::collections::BTreeSet;

use iced_x86::{Code, Mnemonic, OpKind, Register};

use super::Traverse;
use crate::{BlockType, Module};

impl<'a> Traverse<'a> {
    /// Whether `addr` is an instruction inside a decoded block, not its first.
    pub(super) fn inside_a_block(&self, addr: u32) -> bool {
        !self.blocks.contains_key(&addr)
            && self
                .block_instrs_at(addr)
                .is_some_and(|instrs| instrs.iter().any(|i| i.ip.to_addr() == addr))
    }

    /// At the end of a discovery pass (after promote_immediates, which must not see these
    /// addresses as blocks and make function entries of them): split the blocks at the
    /// addresses that `mov eax, imm32; ret` returns (see the module's comment).
    pub(super) fn split_at_continuations(&mut self) {
        if !self.gather.scan_immediates
            || !matches!(self.module, Module::Windows(m) if m.bits == 32 && !m.flat_dos)
        {
            return;
        }
        let code = self.module.code_memory();
        // Code addresses that instructions have as immediates: those returned, and the rest.
        let (mut returned, mut others) = (BTreeSet::new(), BTreeSet::new());
        for block in self.blocks.values() {
            let BlockType::Instrs(instrs) = &block.ty else {
                continue;
            };
            for (n, i) in instrs.iter().enumerate() {
                let i = &i.iced;
                if !(0..i.op_count()).any(|k| i.op_kind(k) == OpKind::Immediate32)
                    || !code.contains(&i.immediate32())
                {
                    continue;
                }
                let ret = i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == Register::EAX
                    && instrs
                        .get(n + 1)
                        .is_some_and(|next| next.iced.code() == Code::Retnd);
                if ret {
                    returned.insert(i.immediate32());
                } else {
                    others.insert(i.immediate32());
                }
            }
        }
        let split: Vec<u32> = returned
            .into_iter()
            .filter(|&a| self.inside_a_block(a))
            .collect();
        let rest = others
            .iter()
            .filter(|&&a| !split.contains(&a) && self.inside_a_block(a))
            .count();
        for &addr in &split {
            self.queue.enqueue(self.module.local_addr(addr));
        }
        self.drain();
        log::info!(
            "continuations: {} blocks split where a catch block returns to; {rest} other code \
             addresses in immediates are inside a block",
            split.len()
        );
    }
}
