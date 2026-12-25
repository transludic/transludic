//! Liveness of the arithmetic flags (CF PF ZF SF OF) over a function.
//!
//! Every flag is a local that flows around the function's `loop { match pc }`, so LLVM keeps
//! each one computed after every arithmetic instruction: it can't see that the next block
//! overwrites it first. On a jump to a block where a flag is dead, codegen sets the local to a
//! constant instead, and the computation that produced it becomes dead code.
//!
//! Calls and returns end flag liveness (compiled code never passes flags across them; the
//! caller's flags locals aren't the callee's anyway). A jump out of the function keeps
//! everything live, since the flags are handed on in ctx. Flat DOS programs are the exception
//! (CallFlags::Readers): asm helpers take and return status in the flags, so a call to a
//! function that reads them keeps them live, and so does the ret of a function whose caller
//! reads them after the call (Watcom's `int 21h; jc err; ...; ret` helpers, issue 880).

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

struct FlagLive<'m> {
    mode: &'m CallFlags,
    /// Direct call targets with flags live after the call (their ret hands flags back).
    consumed: std::collections::HashSet<u32>,
    /// An indirect call with flags live after it (any address-taken function may be its callee).
    consumed_indirect: bool,
}

/// What a call does to flag liveness.
pub enum CallFlags {
    /// Compiled code's ABI: the flags are dead at every call.
    Abi,
    /// Every call may read the flags (flat DOS programs, before the callees are known).
    #[allow(dead_code)]
    All,
    /// Flat DOS. `entry`: direct calls to these functions may read the flags (Watcom's asm
    /// helpers read the CF an int left); others don't (compiled code never passes flags
    /// through a pointer). `ret`: the functions (and chunks) whose callers read the flags
    /// after the call, so their ret reads them all (the ret spills them to ctx and the caller
    /// takes them back, func.rs flags_back): direct calls' callees, and when a call through a
    /// pointer has flags live after it, every function whose address the program takes.
    Readers {
        entry: std::collections::HashSet<u32>,
        ret: std::collections::HashSet<u32>,
    },
}

/// Read by every function's analysis (codegen threads in parallel), set once by
/// func::find_flag_readers.
pub static CALL_FLAGS: std::sync::RwLock<CallFlags> = std::sync::RwLock::new(CallFlags::Abi);

impl FlagLive<'_> {
    fn call_reads(&self, x: &iced_x86::Instruction) -> bool {
        match self.mode {
            CallFlags::Abi => false,
            CallFlags::All => true,
            CallFlags::Readers { entry, .. } => {
                super::func::near_target(x).is_some_and(|t| entry.contains(&t))
            }
        }
    }

    /// Whether a ret (or a flat DOS retf) ending a block of the function at `entry` hands the
    /// flags back to a caller that reads them.
    fn ret_reads(&self, entry: u32) -> bool {
        match self.mode {
            CallFlags::Abi => false,
            CallFlags::All => true,
            CallFlags::Readers { ret, .. } => ret.contains(&entry),
        }
    }
}

impl Analysis for FlagLive<'_> {
    type State = u32;
    type Err = ();
    fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut u32) -> Result<(), ()> {
        if cfg.succs(b).iter().any(|t| !cfg.f.blocks.contains(t))
            || ends_unknown(cfg, b)
            || (ends_return(cfg, b) && self.ret_reads(cfg.f.entry))
        {
            *s = ALL;
        }
        for i in cfg.code(b).iter().rev() {
            let x = &i.iced;
            if x.mnemonic() == Mnemonic::Call {
                // States only grow, so flags seen live here are live at the fixpoint.
                if *s != 0 && !matches!(self.mode, CallFlags::Abi) {
                    match super::func::near_target(x) {
                        Some(t) => {
                            self.consumed.insert(t);
                        }
                        None => {
                            if i.hint.is_none()
                                && let Some(ts) = cfg.jump_targets.get(&i.ip.to_addr())
                            {
                                self.consumed.extend(ts.iter().copied());
                            }
                            self.consumed_indirect = true;
                        }
                    }
                }
                *s = if self.call_reads(x) { ALL } else { 0 };
                continue;
            }
            // A DOS software interrupt (flat DOS programs) may read or keep any flag; so may an
            // instruction the program rewrites (smc.rs): a variant or the interpreter runs there.
            if x.mnemonic() == Mnemonic::Int || super::smc::in_site(x.ip32()) {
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
/// an immediate that masks to 0, or a placeholder count read from memory, which the program
/// may patch to 0: crate::shift_placeholder), and rep cmps/scas with ecx = 0. They don't end
/// liveness.
pub(super) fn may_keep_flags(x: &iced_x86::Instruction) -> bool {
    use Mnemonic::*;
    match x.mnemonic() {
        Shl | Shr | Sar | Sal | Rol | Ror | Rcl | Rcr | Shld | Shrd => {
            let n = x.op_count() - 1;
            x.op_kind(n) != iced_x86::OpKind::Immediate8
                || x.immediate8() & 31 == 0
                || crate::shift_placeholder(x)
        }
        Cmpsb | Cmpsw | Cmpsd | Scasb | Scasw | Scasd => x.has_rep_prefix() || x.has_repne_prefix(),
        _ => false,
    }
}

/// An indirect jump with no complete known target list (pc goes to the dispatcher with the
/// flags in ctx).
fn ends_unknown(cfg: &Cfg, b: u32) -> bool {
    let code = cfg.code(b);
    code.last().is_some_and(|l| {
        l.iced.flow_control() == iced_x86::FlowControl::IndirectBranch
            && (cfg.succs(b).is_empty() || cfg.is_incomplete_jump(l.ip.to_addr()))
    })
}

/// Where the function's blocks leave it other than by call or ret: the targets of its tail
/// jumps, and whether an indirect jump with no known target leaves it.
pub fn exits(cfg: &Cfg) -> (Vec<u32>, bool) {
    let mut out = Vec::new();
    let mut unknown = false;
    for &b in &cfg.f.blocks {
        out.extend(
            cfg.succs(b)
                .into_iter()
                .filter(|t| !cfg.f.blocks.contains(t)),
        );
        unknown |= ends_unknown(cfg, b);
    }
    (out, unknown)
}

/// A ret or retf (not an iret: the runtime restores the flags itself).
fn ends_return(cfg: &Cfg, b: u32) -> bool {
    cfg.code(b)
        .last()
        .is_some_and(|l| matches!(l.iced.mnemonic(), Mnemonic::Ret | Mnemonic::Retf))
}

/// Flags live at the start of each block (RflagsBits), under CALL_FLAGS.
pub fn live_in(cfg: &Cfg) -> HashMap<u32, u32> {
    let mode = CALL_FLAGS.read().unwrap_or_else(|e| e.into_inner());
    live_in_calls(cfg, &mode).0
}

/// live_in under `mode`, with the direct call targets whose flags the function reads after
/// the call, and whether flags are live after an indirect call.
pub fn live_in_calls(
    cfg: &Cfg,
    mode: &CallFlags,
) -> (HashMap<u32, u32>, std::collections::HashSet<u32>, bool) {
    let mut a = FlagLive {
        mode,
        consumed: Default::default(),
        consumed_indirect: false,
    };
    let live = backward(cfg, &mut a).unwrap_or_default();
    (live, a.consumed, a.consumed_indirect)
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
