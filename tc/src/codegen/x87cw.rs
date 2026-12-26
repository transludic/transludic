//! Which functions return with the x87 control word they were called with, because neither
//! they nor anything they call can change it (deusex-web issue 2620). After a call to one,
//! the caller's `x87p` (func.rs X87P_REFRESH) still holds: no refresh. A function whose calls
//! all go to such functions has no refresh beyond its entries, so it can be generic over
//! `x87p` (func.rs x87p_generic), testing the control word once in its wrapper.
//!
//! A function can change the control word when:
//! - it has an instruction that loads it (fldcw, fldenv, frstor, fxrstor, xrstor, finit,
//!   fsave: func.rs writes_fpu_control);
//! - it has a division whose divide-error handler may resume it with a changed context
//!   (func.rs func_divide_error), or an interrupt (a flat DOS program's handler);
//! - it is a flat DOS program's and has a loop: its loop heads serve the program's interrupt
//!   handlers (func.rs gen_func_block_code);
//! - it calls (or jumps to) code that isn't the entry of a function of this module that can't,
//!   through a pointer or into another module;
//! - it calls a system call (builtin) other than the pure ones of [`builtin_keeps`].
//!
//! The set is the greatest one closed under those rules: functions that call each other in a
//! cycle, with nothing else changing the control word, keep it.

use super::dataflow::Cfg;
use super::func::{CallTarget, Partition, builtin_base_name, near_target, resolve_call};
use crate::Block;
use iced_x86::{FlowControl, Mnemonic};
use std::collections::{HashMap, HashSet};

/// System calls (builtins, by base name) that never change the control word and never run
/// guest code: math, memory and string functions, the 64-bit integer helpers, clocks. Any
/// other may (msvcrt's _control87/_controlfp/_fpreset, exception dispatch, every function
/// that calls back into guest code: window procedures, qsort's comparison, atexit...).
pub fn builtin_keeps(hint: &str) -> bool {
    matches!(
        builtin_base_name(hint),
        "sqrt"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "exp"
            | "log"
            | "log10"
            | "pow"
            | "fabs"
            | "floor"
            | "ceil"
            | "fmod"
            | "modf"
            | "frexp"
            | "ldexp"
            | "sinh"
            | "cosh"
            | "tanh"
            | "_hypot"
            | "_CIsqrt"
            | "_CIsin"
            | "_CIcos"
            | "_CItan"
            | "_CIasin"
            | "_CIacos"
            | "_CIatan"
            | "_CIatan2"
            | "_CIexp"
            | "_CIlog"
            | "_CIlog10"
            | "_CIpow"
            | "_CIfmod"
            | "_CIsinh"
            | "_CIcosh"
            | "_CItanh"
            | "_ftol"
            | "_ftol2"
            | "_ftol2_sse"
            | "_allmul"
            | "_alldiv"
            | "_allrem"
            | "_aulldiv"
            | "_aullrem"
            | "_allshl"
            | "_allshr"
            | "_aullshr"
            | "memcpy"
            | "memmove"
            | "memset"
            | "memcmp"
            | "strlen"
            | "strcmp"
            | "strcpy"
            | "strcat"
            | "strncpy"
            | "strncmp"
            | "_stricmp"
            | "_strnicmp"
            | "wcslen"
            | "abs"
            | "labs"
            | "rand"
            | "srand"
            | "GetTickCount"
            | "QueryPerformanceCounter"
            | "timeGetTime"
    )
}

/// What an instruction needs of the rest of the module to keep the control word: nothing
/// (`Ok(None)`), that function (`Ok(Some(entry))`), or it can change it (`Err`: how).
fn needs(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    f: &super::func::Func,
    i: &crate::Instr,
) -> Result<Option<u32>, &'static str> {
    let m = i.iced.mnemonic();
    if super::func::writes_fpu_control(m) {
        return Err("loads the control word");
    }
    if matches!(m, Mnemonic::Div | Mnemonic::Idiv) {
        return Err("division");
    }
    // The function a call or a jump out of this one reaches, if it is one this module
    // translates, entered at its entry, and not split into chunks.
    let function = |t: u32| match resolve_call(blocks, t) {
        CallTarget::Code(t) if part.owner.get(&t) == Some(&t) && !part.split.contains_key(&t) => {
            Ok(Some(t))
        }
        CallTarget::Builtin(h) if builtin_keeps(h) => Ok(None),
        CallTarget::Builtin(_) => Err("system call"),
        CallTarget::Code(t) if !part.owner.contains_key(&t) => Err("code outside the module"),
        CallTarget::Code(_) => Err("split function or a jump into one's middle"),
    };
    // A system call: `call [IAT]`, which gather hints with the builtin's name (an indirect
    // call by its form; gen_func_instr calls the builtin for any hinted call).
    if m == Mnemonic::Call
        && let Some(h) = &i.hint
    {
        return if builtin_keeps(h) {
            Ok(None)
        } else {
            Err("system call")
        };
    }
    match i.iced.flow_control() {
        FlowControl::Call => near_target(&i.iced).map_or(Err("far call"), function),
        FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch => {
            match near_target(&i.iced) {
                Some(t) if f.blocks.contains(&t) => Ok(None),
                Some(t) => function(t),
                None => Err("far jump"),
            }
        }
        FlowControl::IndirectCall => Err("call through a pointer"),
        FlowControl::IndirectBranch => Err("computed jump"),
        FlowControl::Interrupt | FlowControl::Exception | FlowControl::XbeginXabortXend => {
            Err("interrupt or trap")
        }
        FlowControl::Next | FlowControl::Return => Ok(None),
    }
}

/// The entries of this module's functions that keep the control word (module doc), of a flat
/// DOS program if `flat_dos`.
#[cfg(test)]
pub fn keeps(part: &Partition, blocks: &HashMap<u32, Block>, flat_dos: bool) -> HashSet<u32> {
    keeps_noting(part, blocks, flat_dos, &mut |_, _, _| {})
}

/// `keeps`; `note` gets each function that isn't kept, the address that rules it out if one
/// does by itself, and why.
pub fn keeps_noting(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    flat_dos: bool,
    note: &mut dyn FnMut(u32, Option<u32>, &'static str),
) -> HashSet<u32> {
    // Each candidate's dependencies: the functions it calls or jumps to.
    let mut deps: HashMap<u32, Vec<u32>> = HashMap::new();
    'f: for f in &part.funcs {
        if let Some(&whole) = part.split.get(&f.entry) {
            note(whole, None, "split function");
            continue;
        }
        if flat_dos && !super::func::loop_heads(f, part, blocks).is_empty() {
            note(f.entry, None, "loop in a DOS program");
            continue;
        }
        let cfg = Cfg::new(f, blocks, &part.jump_targets);
        let mut d = Vec::new();
        for (_, _, i) in cfg.instrs() {
            match needs(part, blocks, f, i) {
                Ok(None) => {}
                Ok(Some(t)) => d.push(t),
                Err(why) => {
                    note(f.entry, Some(i.iced.ip32()), why);
                    continue 'f;
                }
            }
        }
        // A block that ends without a jump falls through to the next address: if that isn't
        // the function's, it is another function's code (a tail by fall-through).
        for &b in &f.blocks {
            let code = cfg.code(b);
            if let Some(last) = code.last()
                && matches!(
                    last.iced.flow_control(),
                    FlowControl::Next | FlowControl::Call | FlowControl::ConditionalBranch
                )
                && !f.blocks.contains(&last.iced.next_ip32())
            {
                match part.owner.get(&last.iced.next_ip32()) {
                    Some(&o) if o == last.iced.next_ip32() && !part.split.contains_key(&o) => {
                        d.push(o)
                    }
                    _ => {
                        note(f.entry, Some(last.iced.ip32()), "falls out of the function");
                        continue 'f;
                    }
                }
            }
        }
        deps.insert(f.entry, d);
    }
    // Greatest fixpoint: a function that isn't kept drops its callers, from the ones that
    // can change the control word themselves.
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&e, d) in &deps {
        for &t in d {
            callers.entry(t).or_default().push(e);
        }
    }
    let mut keep: HashSet<u32> = deps.keys().copied().collect();
    let mut work: Vec<u32> = deps
        .iter()
        .filter(|(_, d)| d.iter().any(|t| !deps.contains_key(t)))
        .map(|(&e, _)| e)
        .collect();
    while let Some(e) = work.pop() {
        if keep.remove(&e) {
            note(e, None, "calls a function that may change it");
            work.extend(callers.get(&e).into_iter().flatten().copied());
        }
    }
    keep
}
