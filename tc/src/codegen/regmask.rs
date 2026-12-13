//! Which general registers function-mode code moves between its locals and `ctx.cpu.regs`.
//!
//! Translated functions keep eax..edi in locals and sync them with `ctx.cpu.regs` (the
//! authoritative copy) around calls, returns and exits. Doing all eight every time is a large
//! part of the cost of a call. Instead:
//!
//! - a function loads at entry only the registers its own instructions use (`local`); the
//!   rest stay in ctx, which is authoritative for them throughout;
//! - before a call (and at `ret`) it stores only the registers it may have written since the
//!   last sync (`dirty`): every other local equals ctx;
//! - after a call it reloads only the registers the callee may change (`writes`: regflow's
//!   summaries over the module's call graph, which count a register saved with push and
//!   restored with pop as kept), intersected with `local`.
//!
//! ctx stays authoritative for every register that isn't dirty at a call, so a transfer that
//! returns somewhere else (exceptions, longjmp, the call-depth bailout) needs nothing extra.
//! No calling convention is assumed for translated code. System calls (builtins) are taken to
//! keep ebx/esi/edi/ebp, as Windows does, except the ones that capture or restore a whole
//! register context (exception dispatch and unwinding). The save/restore recognition assumes
//! compiled code's stack discipline (see regflow::clobbers); TC_REGMASK=check verifies every
//! call's kept registers at run time (runtime::regmask_check).
//!
//! Register sets are bit masks in iced's order: eax ecx edx ebx esp ebp esi edi.

use super::dataflow::{self, Analysis, Cfg};
use super::func::{CallTarget, Func, Partition, near_target, resolve_call};
use crate::{Block, Instr};
use iced_x86::{FlowControl, InstructionInfoFactory, Mnemonic, OpAccess, Register as R};
use std::collections::HashMap;
use std::convert::Infallible;

pub const ALL: u8 = 0xff;
const ESP: u8 = 1 << 4;
/// What a system call may change: the return registers, ecx, and esp (stdcall pops).
const BUILTIN: u8 = 0b0001_0111;

fn bit(r: R) -> u8 {
    let n = (r.full_register32() as u32).wrapping_sub(R::EAX as u32);
    if n < 8 { 1 << n } else { 0 }
}

fn is_write(a: OpAccess) -> bool {
    matches!(
        a,
        OpAccess::Write | OpAccess::ReadWrite | OpAccess::CondWrite | OpAccess::ReadCondWrite
    )
}

/// (registers used, registers written) by one instruction, implicit operands included.
fn regs_of(blocks: &HashMap<u32, Block>, i: &Instr) -> (u8, u8) {
    let (mut used, mut written) = (0, 0);
    for u in InstructionInfoFactory::new().info(&i.iced).used_registers() {
        let b = bit(u.register());
        used |= b;
        if is_write(u.access()) {
            written |= b;
        }
    }
    if i.iced.mnemonic() == Mnemonic::Int || super::smc::in_site(i.iced.ip32()) {
        // A DOS software interrupt (flat DOS programs) reads and may change any register; so
        // may an instruction the program rewrites (smc.rs).
        used = ALL;
        written |= ALL & !ESP;
    }
    if i.iced.mnemonic() == Mnemonic::Call && builtin_name(blocks, i).is_some() {
        // Builtins (called through the import table or a jmp thunk) return in eax, edx:eax for
        // _ftol, which is emitted inline.
        used |= BUILTIN;
        written |= BUILTIN;
    }
    (used, written)
}

/// The builtin a call instruction reaches, directly or through jmp thunks.
fn builtin_name<'b>(blocks: &'b HashMap<u32, Block>, i: &'b Instr) -> Option<&'b str> {
    match &i.hint {
        Some(h) => Some(h.as_str()),
        None => match near_target(&i.iced).map(|t| resolve_call(blocks, t)) {
            Some(CallTarget::Builtin(h)) => Some(h),
            _ => None,
        },
    }
}

/// A call emitted inline (_ftol), with no sync around it.
fn inline_builtin(blocks: &HashMap<u32, Block>, i: &Instr) -> bool {
    builtin_name(blocks, i).is_some_and(super::func::is_inlined_builtin)
}

/// Registers a system call may change.
pub fn builtin_writes(name: &str) -> u8 {
    // msvcrt's exception handling: _CxxThrowException and __RT* (which throw) raise and
    // redirect; the frame handlers jump to catch and __except blocks with esp and ebp set;
    // _EH_prolog sets ebp and esp; _local_unwind2/_global_unwind2 run handlers.
    const WHOLE_CONTEXT: [&str; 12] = [
        "RaiseException",
        "RtlUnwind",
        "Unwind",
        "longjmp",
        "Context",
        "seh_",
        "CxxThrowException",
        "CxxFrameHandler",
        "except_handler",
        "_EH_prolog",
        "_unwind",
        "__RT",
    ];
    if WHOLE_CONTEXT.iter().any(|w| name.contains(w)) {
        ALL
    } else {
        BUILTIN
    }
}

/// Registers the function's own instructions use: the ones it keeps in locals.
pub fn local(f: &Func, blocks: &HashMap<u32, Block>, part: &Partition) -> u8 {
    let cfg = Cfg::new(f, blocks, &part.jump_targets);
    let mut m = ESP;
    for (_, _, i) in cfg.instrs() {
        m |= regs_of(blocks, i).0;
    }
    m
}

/// Per function: the registers it (or anything it calls) may change in ctx, from regflow's
/// summaries, which see through registers saved and restored with push/pop. Everything for
/// every function if those didn't converge.
pub fn writes(part: &Partition, blocks: &HashMap<u32, Block>) -> HashMap<u32, u8> {
    match super::regflow::clobbers(part, blocks) {
        Some(c) => c.into_iter().map(|(e, m)| (e, m | ESP)).collect(),
        None => part.funcs.iter().map(|f| (f.entry, ALL)).collect(),
    }
}

/// Registers possibly written since the last sync with ctx, at each call (before its return
/// address is pushed) and `ret` of the function. Points only reachable through mid-function
/// entries are missing; callers then store every local. A chunk of a split function is entered
/// at many blocks its own entry doesn't reach, whose writes can then meet entry paths at a
/// call or ret without showing in this analysis: chunks store every local everywhere.
pub fn dirty_at(f: &Func, blocks: &HashMap<u32, Block>, part: &Partition) -> HashMap<u32, u8> {
    if part.split.contains_key(&f.entry) {
        return HashMap::new();
    }
    struct Dirty {
        at: HashMap<u32, u8>,
    }
    impl Analysis for Dirty {
        type State = u8;
        type Err = Infallible;
        fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut u8) -> Result<(), Infallible> {
            for i in cfg.code(b) {
                let fc = i.iced.flow_control();
                if matches!(
                    fc,
                    FlowControl::Call | FlowControl::IndirectCall | FlowControl::Return
                ) {
                    self.at.insert(i.iced.ip32(), *s);
                }
                if matches!(fc, FlowControl::Call | FlowControl::IndirectCall)
                    && !inline_builtin(cfg.blocks, i)
                {
                    // Synced: dirty registers stored, the callee's changes reloaded.
                    *s = 0;
                } else {
                    *s |= regs_of(cfg.blocks, i).1;
                }
            }
            Ok(())
        }
        fn join(&mut self, into: &mut u8, s: &u8) -> Result<bool, Infallible> {
            let old = *into;
            *into |= *s;
            Ok(*into != old)
        }
    }
    let cfg = Cfg::new(f, blocks, &part.jump_targets);
    let mut a = Dirty { at: HashMap::new() };
    let Ok(_) = dataflow::forward(&cfg, &mut a, f.entry, 0);
    a.at
}
