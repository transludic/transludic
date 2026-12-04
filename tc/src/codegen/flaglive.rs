//! Liveness of the arithmetic flags (CF PF ZF SF OF) over a function.
//!
//! Every flag is a local that flows around the function's `loop { match pc }`, so LLVM keeps
//! each one computed after every arithmetic instruction: it can't see that the next block
//! overwrites it first. On a jump to a block where a flag is dead, codegen sets the local to a
//! constant instead, and the computation that produced it becomes dead code.
//!
//! Calls and returns end flag liveness (compiled code never passes flags across them; the
//! caller's flags locals aren't the callee's anyway). A jump out of the function keeps
//! everything live, since the flags are handed on in ctx.

use super::dataflow::{Analysis, Cfg, backward};
use iced_x86::{Mnemonic, RflagsBits};
use std::collections::HashMap;

/// The flags tracked, as iced RflagsBits, with their LFlags field names.
pub const FLAGS: [(u32, &str); 5] = [
    (RflagsBits::CF, "cf"),
    (RflagsBits::PF, "pf"),
    (RflagsBits::ZF, "zf"),
    (RflagsBits::SF, "sf"),
    (RflagsBits::OF, "of"),
];
const ALL: u32 = RflagsBits::CF | RflagsBits::PF | RflagsBits::ZF | RflagsBits::SF | RflagsBits::OF;

struct FlagLive;

/// What a call does to flag liveness.
pub enum CallFlags {
    /// Compiled code's ABI: the flags are dead at every call.
    Abi,
    /// Every call may read the flags (flat DOS programs, before the callees are known).
    #[allow(dead_code)]
    All,
    /// Direct calls to these functions may read the flags (flat DOS: Watcom's asm helpers read
    /// the CF an int left); others don't (compiled code never passes flags through a pointer).
    Readers(std::collections::HashSet<u32>),
}

pub static CALL_FLAGS: std::sync::Mutex<CallFlags> = std::sync::Mutex::new(CallFlags::Abi);

fn call_reads(x: &iced_x86::Instruction) -> bool {
    match &*CALL_FLAGS.lock().unwrap() {
        CallFlags::Abi => false,
        CallFlags::All => true,
        CallFlags::Readers(set) => super::func::near_target(x).is_some_and(|t| set.contains(&t)),
    }
}

impl Analysis for FlagLive {
    type State = u32;
    type Err = ();
    fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut u32) -> Result<(), ()> {
        if cfg.succs(b).iter().any(|t| !cfg.f.blocks.contains(t)) || ends_unknown(cfg, b) {
            *s = ALL;
        }
        for i in cfg.code(b).iter().rev() {
            let x = &i.iced;
            if x.mnemonic() == Mnemonic::Call {
                *s = if call_reads(x) { ALL } else { 0 };
                continue;
            }
            // A DOS software interrupt (flat DOS programs) may read or keep any flag.
            if x.mnemonic() == Mnemonic::Int {
                *s = ALL;
                continue;
            }
            let kills = if may_keep_flags(x) {
                0
            } else {
                x.rflags_modified()
            };
            *s = (*s & !kills) | (x.rflags_read() & ALL);
        }
        Ok(())
    }
    fn join(&mut self, into: &mut u32, s: &u32) -> Result<bool, ()> {
        let old = *into;
        *into |= *s;
        Ok(*into != old)
    }
}

/// Instructions that leave the flags alone for a zero count: shifts and rotates by cl (or by
/// an immediate that masks to 0), and rep cmps/scas with ecx = 0. They don't end liveness.
fn may_keep_flags(x: &iced_x86::Instruction) -> bool {
    use Mnemonic::*;
    match x.mnemonic() {
        Shl | Shr | Sar | Sal | Rol | Ror | Rcl | Rcr | Shld | Shrd => {
            let n = x.op_count() - 1;
            x.op_kind(n) != iced_x86::OpKind::Immediate8 || x.immediate8() & 31 == 0
        }
        Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd => x.has_rep_prefix() || x.has_repne_prefix(),
        _ => false,
    }
}

/// An indirect jump with no known targets (pc goes to the dispatcher with the flags in ctx).
fn ends_unknown(cfg: &Cfg, b: u32) -> bool {
    let code = cfg.code(b);
    code.last().is_some_and(|l| {
        l.iced.flow_control() == iced_x86::FlowControl::IndirectBranch && cfg.succs(b).is_empty()
    })
}

/// Flags live at the start of each block (RflagsBits).
pub fn live_in(cfg: &Cfg) -> HashMap<u32, u32> {
    backward(cfg, &mut FlagLive).unwrap_or_default()
}

/// Statements killing the flags dead on entry to `t` (live_in as from `live_in`).
pub fn kill_dead(live_in: &HashMap<u32, u32>, t: u32) -> String {
    let live = live_in.get(&t).copied().unwrap_or(ALL);
    FLAGS
        .iter()
        .filter(|(bit, _)| live & bit == 0)
        .map(|(_, name)| format!("flags.{name} = false; "))
        .collect()
}
