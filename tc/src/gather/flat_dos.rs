//! What flat 32-bit DOS programs do that finds code where there is none.
//!
//! A LE program's code and data are linked into the same objects, so its code section is full
//! of data: strings, constant tables, the words after a call. Two sources of junk blocks:
//! - Immediates and relocated operands that point at such data (scan candidates). A few
//!   instructions of it nearly always decode, so a hit must also not read as data
//!   (reads_as_data).
//! - Data after a call whose callee takes its return address as a pointer to it: `pop reg;
//!   ret` returns to the caller's caller, so nothing after the call runs
//!   (takes_return_address).
//!
//! Only for flat DOS modules: Windows compilers put little data in the code section, and what
//! they do put there is found otherwise (tables.rs).

use iced_x86::{Code, FlowControl, Mnemonic, Register};

use super::Traverse;

impl<'a> Traverse<'a> {
    fn decoder(&self, addr: u32, max: usize) -> iced_x86::Decoder<'_> {
        let data = self.mem.slice_all(addr);
        iced_x86::Decoder::with_ip(
            self.module.bitness(),
            &data[..data.len().min(max)],
            addr as u64,
            iced_x86::DecoderOptions::NONE,
        )
    }

    /// Whether the straight run of instructions at a scan hit, up to its first branch, call or
    /// return, holds one that no compiler emits and data often reads as: `add [eax], al` (two
    /// zero bytes) or arpl (0x63, the letter c).
    pub(super) fn reads_as_data(&self, addr: u32) -> bool {
        if !self.module.is_flat_dos() {
            return false;
        }
        for i in self.decoder(addr, 64) {
            let zeros =
                i.code() == Code::Add_rm8_r8 && i.memory_base() == Register::EAX && i.len() == 2;
            if (zeros && i.op1_register() == Register::AL) || i.mnemonic() == Mnemonic::Arpl {
                return true;
            }
            if i.is_invalid() || i.flow_control() != FlowControl::Next {
                break;
            }
        }
        false
    }

    /// Whether the code at `callee` is `pop reg; ret` and nothing else: it takes its return
    /// address off the stack and returns to its caller's caller.
    pub(super) fn takes_return_address(&self, callee: u32) -> bool {
        if !self.module.is_flat_dos() || !self.module.code_memory().contains(&callee) {
            return false;
        }
        let mut decoder = self.decoder(callee, 2);
        let pop = decoder.decode();
        pop.code() == Code::Pop_r32
            && pop.op0_register() != Register::ESP
            && decoder.decode().code() == Code::Retnd
    }
}
