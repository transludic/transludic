//! tc IR mode for a 64-bit (long mode) module (ticket 2853): whole functions lowered by the
//! long pipeline (theseus-jit front_long.rs into ir_long.rs, compiled from llvm_long.rs's text)
//! instead of emitted as Rust text. The 32-bit pipeline (tcir.rs) is not involved, except that
//! both write `<crate>/ir/*.ll` for the same build.rs and that a lowered function's wrapper
//! enters through the same `runtime::tcir::enter`.
//!
//! `TC_IR_LONG=1` turns it on, for the functions `TC_IR` / `TC_IR_SKIP` pick (tcir.rs). Without
//! it tc's output for a 64-bit module is what it was. There is no 64-bit interpreter to run
//! what isn't lowered, so with `TC_IR_LONG=1` everything must be: tc fails after the module's
//! last function with every instruction (and function) it didn't lower, each with its address,
//! its function and the reason (`not_lowered`). `TC_IR_LONG=mixed` is for development while
//! Rust mode exists: such a function stays Rust mode. Either way `<crate>/ir/unlowered.txt`
//! lists them, `ir/lowered.txt` the lowered functions, and `ir/gap_exits.txt` those of them
//! that leave at a trap instruction (int3, ud2, ...) with a translation gap, as Rust mode does.
//!
//! THE CONVENTION on tc's side, all of it in the four functions after `ABI`: `wrapper` (the
//! depth check and `enter`), `c_entry` (the `tcc_` entries compiled code calls), `builtin_entry`
//! (a builtin called by name) and `mode_check` (what makes a crate written for another
//! convention fail to build).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use anyhow::Result;
use iced_x86::Mnemonic;

use super::CodeGen;
use super::func::{self, CallTarget, Func, Partition};
use super::tcir;
use crate::front_long::{self, Env, Target};
use crate::ir_long::{self, Callee};
use crate::{Block, IP, llvm_long, write_if_changed};

/// The convention this file's text is written for (runtime tcir_long.rs `ABI`).
const ABI: u32 = 1;

/// f_X for a lowered function: Rust mode's depth check (func.rs gen_wrapper), then the
/// compiled code. A chunk of a split function passes the whole function's entry (`whole`):
/// only there do the flags start empty (runtime tcir.rs `enter`).
fn wrapper(entry: u32, whole: u32) -> String {
    format!(
        "unsafe extern \"C-unwind\" {{ fn t_{entry:x}(st: *mut u8, mem: *mut u8, entry: u32) -> u64; }}\n\
         pub fn f_{entry:x}(ctx: &mut Context, entry: u32) -> u32 {{ \
         if ctx.depth >= runtime::max_depth() {{ return entry; }} ctx.depth += 1; \
         let r = runtime::tcir::enter(ctx, entry, {whole:#x}, t_{entry:x}); ctx.depth -= 1; r }}\n"
    )
}

/// The C entry of the function at `owner`, which compiled code calls directly.
fn c_entry(owner: u32) -> String {
    format!(
        "#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_{owner:x}(st: *mut u8, entry: u32) -> u32 {{ \
         unsafe {{ runtime::tcir::shim(st, entry, f_{owner:x}) }} }}"
    )
}

/// The C entry `symbol` of the builtin `func`, for a module without a layout (with one the
/// compiled code calls the builtin by its address: runtime `tcir_long_builtin_at`).
fn builtin_entry(symbol: &str, func: &str) -> String {
    format!(
        "#[unsafe(no_mangle)] pub extern \"C-unwind\" fn {symbol}(st: *mut u8, next: u32) -> u32 {{ \
         unsafe {{ runtime::tcir_long::builtin_shim(st, next, {func}) }} }}"
    )
}

/// A compile error with a runtime whose features compiled code would ignore, or whose long
/// mode convention isn't this one.
fn mode_check() -> String {
    format!("runtime::ir_mode_check!();\nconst _: () = assert!(runtime::tcir_long::ABI == {ABI});")
}

/// The symbol of a builtin's C entry.
fn builtin_symbol(func: &str) -> String {
    let name: String = func
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("tcb_{name}")
}

/// Whether the environment asks for the long pipeline, and how: Some(true) when everything
/// must lower (`TC_IR_LONG=1`), Some(false) when the rest may stay Rust mode (`=mixed`).
fn asked(var: impl Fn(&str) -> Option<String>) -> Option<bool> {
    match var("TC_IR_LONG").as_deref() {
        Some("1") => Some(true),
        Some("mixed") => Some(false),
        _ => None,
    }
}

/// Something that kept a function from being lowered.
#[derive(Debug, Clone, PartialEq)]
struct Refused {
    why: &'static str,
    /// The instruction, when it is one's doing: address, mnemonic, and its text.
    at: Option<(u32, Mnemonic)>,
    text: String,
    /// More about it (the verifier's finding), or empty.
    note: String,
}

impl Refused {
    /// The whole function's doing.
    fn plain(why: &'static str) -> Refused {
        Refused {
            why,
            at: None,
            text: String::new(),
            note: String::new(),
        }
    }

    fn at(why: &'static str, i: &iced_x86::Instruction) -> Refused {
        Refused {
            why,
            at: Some((i.ip32(), i.mnemonic())),
            text: i.to_string(),
            note: String::new(),
        }
    }
}

/// Whether TC_IR and TC_IR_SKIP pick the function (or chunk) at this entry of the partition.
type Wants = Box<dyn Fn(u32, &Partition) -> bool>;

/// A run of the long pipeline over a module's functions.
pub(super) struct Long {
    /// Everything must lower (`TC_IR_LONG=1`): what doesn't is tc's error at the end.
    strict: bool,
    wants: Wants,
    funcs: Vec<ir_long::Func>,
    /// entry, blocks, instructions
    lowered: Vec<(u32, usize, usize)>,
    /// function, what kept it from being lowered (every instruction's, not the first only)
    refused: Vec<(u32, Refused)>,
    /// function, address, instruction
    gaps: Vec<(u32, u32, Mnemonic)>,
    /// The C entries of builtins called by name: symbol, builtin.
    builtins: RefCell<BTreeMap<String, String>>,
}

impl Long {
    fn new(strict: bool, wants: Wants) -> Long {
        Long {
            strict,
            wants,
            funcs: Vec::new(),
            lowered: Vec::new(),
            refused: Vec::new(),
            gaps: Vec::new(),
            builtins: RefCell::default(),
        }
    }
}

/// The run for this module, if any: `TC_IR_LONG`, 64-bit code, TC_IR's selection, and none
/// of the Rust-only instrumentation.
pub(super) fn selection(cg: &CodeGen) -> Option<Long> {
    let strict = asked(|k| std::env::var(k).ok())?;
    if !super::long_mode() {
        return None;
    }
    let sel = tcir::selection()?;
    let rust_only = [
        ("coverage", super::coverage::on()),
        ("a call profile", func::call_profile_on()),
        ("--trace", cg.trace),
        ("TC_FOLD_LOW", cg.fold_low),
    ];
    if let Some((what, _)) = rust_only.iter().find(|(_, on)| *on) {
        log::warn!("TC_IR_LONG: {what} is Rust mode's: nothing is lowered");
        return None;
    }
    Some(Long::new(strict, Box::new(|pc, part| sel.wants(pc, part))))
}

impl CodeGen<'_> {
    /// Lower `f` whole, or say why not: everything that stops it.
    fn lower_long(
        &self,
        long: &Long,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> std::result::Result<ir_long::Func, Vec<Refused>> {
        let plain = |why| vec![Refused::plain(why)];
        if func::is_hooked(f.entry) {
            return Err(plain("hooked"));
        }
        let mut bad: Vec<Refused> = Vec::new();
        let mut code: Vec<(u32, &[crate::Instr])> = Vec::new();
        for &b in &f.blocks {
            let Some(is) = blocks.get(&b).and_then(func::instrs) else {
                return Err(plain("builtin block"));
            };
            if is.iter().any(|i| !matches!(i.ip, IP::Flat(_))) {
                return Err(plain("segmented code"));
            }
            code.push((b, is));
        }
        // Calls of builtins that tc knows from the instruction (through an import slot).
        let mut hints: HashMap<u32, &str> = HashMap::new();
        // The spin checks, where Rust mode has them (func.rs gen_func_block_code): a read-only
        // self-loop's every time round, else func::spin_heads'.
        let mut spins: HashMap<u32, bool> = if func::spin_checks() {
            func::spin_heads(f, part, blocks)
        } else {
            HashMap::new()
        };
        for &(b, is) in &code {
            for (k, i) in is.iter().enumerate() {
                // Code the program rewrites or patches (smc.rs, smc_offsets): Rust mode's
                // checks and run-time operands have no counterpart here.
                if !matches!(self.smc_emit(is, k), super::smc::SiteEmit::None) {
                    bad.push(Refused::at("smc site", &i.iced));
                }
                if self.smc_offsets(&i.iced).is_some() {
                    bad.push(Refused::at("patchable code", &i.iced));
                }
                if let Some(h) = &i.hint {
                    if func::is_inlined_builtin(h) {
                        bad.push(Refused::at("inlined builtin", &i.iced));
                    }
                    hints.insert(i.iced.ip32(), h);
                }
            }
            let Some((last, body)) = is.split_last() else {
                continue;
            };
            if last.iced.flow_control() == iced_x86::FlowControl::ConditionalBranch
                && func::near_target(&last.iced) == Some(b)
                && last.iced.next_ip32() != b
                && super::frame::is_spin_wait(body.iter().map(|i| &i.iced))
            {
                spins.insert(b, true);
            }
        }
        // TC_LOOP_BARRIER's calls at loop heads: until the 32-bit pipeline's (ticket 2734) are
        // on main to follow.
        if func::loop_barriers() && !func::barrier_heads(self.module, f, part, blocks).is_empty() {
            bad.push(Refused::plain("loop barrier"));
        }
        // A builtin: by its address under a layout (Rust mode's call_builtin_at64), else by
        // name through a C entry written in finish_ir_long (call_builtin64).
        let unusable = Cell::new(None);
        let builtin = |name: &str| match self.builtin_addrs.get(name) {
            Some(&addr) => Callee::BuiltinAt(addr),
            None => {
                if self.layout.is_some() {
                    // Rust mode's translation stops here ("no builtin address").
                    unusable.set(Some("builtin without an address"));
                }
                let symbol = builtin_symbol(name);
                let mut known = long.builtins.borrow_mut();
                let other = known
                    .entry(symbol.clone())
                    .or_insert_with(|| name.to_string());
                if other != name {
                    unusable.set(Some("builtin symbol taken"));
                }
                Callee::Builtin(symbol)
            }
        };
        // What Rust mode's call does (func.rs: the builtin a thunk jumps to, the function
        // that owns the target, or dispatch for cold and unknown code).
        let direct = |t: u32| match func::resolve_call(blocks, t) {
            CallTarget::Builtin(name) => Target::Builtin(builtin(name)),
            CallTarget::Code(t) => match part.owner.get(&t) {
                Some(&owner) if !self.cold.contains(&owner) => Target::Func { owner, pc: t },
                _ => Target::Dispatch,
            },
        };
        let hinted = |ip: u32| hints.get(&ip).map(|h| builtin(h));
        let siblings = tcir::chunk_siblings(f.entry, part).unwrap_or_default();
        let iced: Vec<(u32, Vec<iced_x86::Instruction>)> = code
            .iter()
            .map(|(b, is)| (*b, is.iter().map(|i| i.iced).collect()))
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            iced.iter().map(|(b, v)| (*b, &v[..])).collect();
        let env = Env {
            direct: &direct,
            hinted: &hinted,
            siblings: &siblings,
            spins: &spins,
        };
        let r = front_long::lower_or_all(f.entry, &refs, &env);
        if let Err(all) = &r {
            for e in all {
                let text = refs
                    .iter()
                    .flat_map(|(_, is)| is.iter())
                    .find(|i| i.ip32() == e.at && i.mnemonic() == e.mnemonic)
                    .map(|i| i.to_string())
                    .unwrap_or_default();
                bad.push(Refused {
                    why: e.why,
                    at: Some((e.at, e.mnemonic)),
                    text,
                    note: e.note.clone(),
                });
            }
        }
        if let Some(why) = unusable.get() {
            bad.push(Refused::plain(why));
        }
        match r {
            Ok(r) if bad.is_empty() => Ok(r),
            _ => Err(bad),
        }
    }

    /// Lower `f` and write its wrapper, or leave it to Rust mode (false) with the reason noted.
    pub(super) fn try_ir_long(
        &mut self,
        long: &mut Long,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> bool {
        // Left to Rust mode by choice: tc's cold functions (as the 32-bit pipeline leaves
        // them) and what TC_IR doesn't pick. Where everything must lower, that is said.
        let left = if self.cur_cold.get() {
            Some("cold function")
        } else if !(long.wants)(f.entry, part) {
            Some("not selected (TC_IR)")
        } else {
            None
        };
        if let Some(why) = left {
            if long.strict {
                long.refused.push((f.entry, Refused::plain(why)));
            }
            return false;
        }
        let r = match self.lower_long(long, f, part, blocks) {
            Ok(r) => r,
            Err(all) => {
                long.refused.extend(all.into_iter().map(|r| (f.entry, r)));
                return false;
            }
        };
        let instrs = || {
            f.blocks
                .iter()
                .filter_map(|b| blocks.get(b).and_then(func::instrs))
                .flatten()
        };
        for &g in &r.gaps {
            let m = instrs()
                .find(|i| i.iced.ip32() == g)
                .map_or(Mnemonic::INVALID, |i| i.iced.mnemonic());
            long.gaps.push((f.entry, g, m));
        }
        long.lowered
            .push((f.entry, r.blocks.len(), instrs().count()));
        let whole = part.split.get(&f.entry).copied().unwrap_or(f.entry);
        self.line(wrapper(f.entry, whole));
        long.funcs.push(r);
        *self.struct_stats.entry("ir").or_default() += 1;
        true
    }

    /// After the functions: `ir/*.ll`, the C entries the compiled code calls, the reports and
    /// build.rs.
    pub(super) fn finish_ir_long(&mut self, outdir: &str, long: Long) -> Result<()> {
        let dir = format!("{outdir}/ir");
        log::info!("{}", summary(&long));
        if long.strict && !long.refused.is_empty() {
            // Nothing can run what isn't lowered: the list, in the file and as tc's error.
            std::fs::create_dir_all(&dir)?;
            write_if_changed(&format!("{dir}/unlowered.txt"), reports(&long).1.as_bytes())?;
            anyhow::bail!("{}", not_lowered(&long));
        }
        if long.funcs.is_empty() {
            tcir::clear_ir(outdir);
            return Ok(());
        }
        std::fs::create_dir_all(&dir)?;
        // One module per function, named by its entry, as the 32-bit pipeline's: build.rs
        // caches each object under a hash of its module.
        let mut names = HashSet::new();
        let mut called = BTreeSet::new();
        for f in &long.funcs {
            // For any target, and where it differs the x86-64 one (tcir_build.rs
            // module_sources picks), as tcir.rs writes them.
            let one = std::slice::from_ref(f);
            let (ll, owners) = llvm_long::module(one, false);
            called.extend(owners);
            let (native, _) = llvm_long::module(one, true);
            let name = format!("t_{:x}.ll", f.entry);
            if native != ll {
                let name = format!("{name}-x86_64");
                write_if_changed(&format!("{dir}/{name}"), native.as_bytes())?;
                names.insert(name);
            }
            write_if_changed(&format!("{dir}/{name}"), ll.as_bytes())?;
            names.insert(name);
        }
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if (n.ends_with(".ll") || n.ends_with(".ll-x86_64")) && !names.contains(&n) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        self.line(mode_check());
        for owner in called {
            self.line(c_entry(owner));
        }
        for (symbol, func) in long.builtins.borrow().iter() {
            self.line(builtin_entry(symbol, func));
        }
        let (lowered, unlowered, gaps) = reports(&long);
        write_if_changed(&format!("{dir}/lowered.txt"), lowered.as_bytes())?;
        write_if_changed(&format!("{dir}/unlowered.txt"), unlowered.as_bytes())?;
        write_if_changed(&format!("{dir}/gap_exits.txt"), gaps.as_bytes())?;
        write_if_changed(&format!("{outdir}/build.rs"), BUILD_RS.as_bytes())?;
        Ok(())
    }
}

/// The generated crate's build.rs (tcir_build.rs, written verbatim, as tcir.rs does).
const BUILD_RS: &str = include_str!("tcir_build.rs");

/// `ir/lowered.txt`, `ir/unlowered.txt` (both in the 32-bit pipeline's form) and
/// `ir/gap_exits.txt`.
fn reports(long: &Long) -> (String, String, String) {
    let mut lowered = String::from("# entry blocks instrs (tc IR mode, 64-bit)\n");
    for (e, b, n) in &long.lowered {
        let _ = writeln!(lowered, "{e:x} {b} {n}");
    }
    let mut unlowered = String::from("# entry why at mnemonic (not lowered)\n");
    for (e, r) in &long.refused {
        let why = r.why;
        let note = if r.note.is_empty() {
            String::new()
        } else {
            format!(" note={}", r.note)
        };
        match &r.at {
            Some((a, m)) => {
                let _ = writeln!(unlowered, "{e:x} {why} {a:x} {m:?}{note}");
            }
            None => {
                let _ = writeln!(unlowered, "{e:x} {why} - -{note}");
            }
        }
    }
    let mut gaps =
        String::from("# function at mnemonic (lowered; leaves with a translation gap)\n");
    for (f, a, m) in &long.gaps {
        let _ = writeln!(gaps, "{f:x} {a:x} {m:?}");
    }
    (lowered, unlowered, gaps)
}

/// The counts, in one line: lowered, of those with a gap exit, refused by reason.
fn summary(long: &Long) -> String {
    let mut why: BTreeMap<String, usize> = BTreeMap::new();
    for (_, r) in &long.refused {
        let key = match r.at {
            Some((_, m)) => format!("{} {m:?}", r.why),
            None => r.why.to_string(),
        };
        *why.entry(key).or_default() += 1;
    }
    let gap: BTreeSet<u32> = long.gaps.iter().map(|g| g.0).collect();
    let not: BTreeSet<u32> = long.refused.iter().map(|r| r.0).collect();
    format!(
        "tc IR (64-bit): {} of {} functions lowered ({} of them with a gap exit); not lowered {} ({} places): {:?}",
        long.lowered.len(),
        long.lowered.len() + not.len(),
        gap.len(),
        not.len(),
        long.refused.len(),
        why
    )
}

/// tc's error where everything must lower (`TC_IR_LONG=1`): every instruction and function
/// that wasn't, each with its function, its address and text, and the reason.
fn not_lowered(long: &Long) -> String {
    let funcs: BTreeSet<u32> = long.refused.iter().map(|r| r.0).collect();
    let mut s = format!(
        "64-bit code the IR pipeline doesn't lower, and nothing else can run it (no 64-bit \
         interpreter): {} places in {} functions",
        long.refused.len(),
        funcs.len()
    );
    for (f, r) in &long.refused {
        let note = if r.note.is_empty() {
            String::new()
        } else {
            format!(" ({})", r.note)
        };
        match r.at {
            Some((a, _)) => {
                let _ = write!(s, "\n  function {f:x}: {a:x} {}: {}{note}", r.text, r.why);
            }
            None => {
                let _ = write!(s, "\n  function {f:x}: {}{note}", r.why);
            }
        }
    }
    s
}

#[cfg(test)]
#[path = "tests_tcir_long.rs"]
mod tests;
