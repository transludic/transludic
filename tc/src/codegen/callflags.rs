//! Flags across calls (deusex-web ticket 3023). A compiled function's flags are values of its
//! own: nothing passes them to its caller, as nothing would natively pay for it. Two things
//! are found here:
//!
//! - **Marks**, by func::flag_modes, the analysis the lowering goes by (one answer, so a call
//!   hands flags exactly to who reads them). A function whose direct caller reads the
//!   arithmetic flags after the call leaves them in the CPU state at its `ret`, and so does a
//!   function whose flags such a one passes on, and a chunk of a split function. So does a
//!   function that writes the direction flag, whoever reads it. No other function stores flags
//!   when it returns. A function reads the flags it is entered with where flag_modes finds them
//!   live at its entry.
//! - **The scan.** After a call through a pointer or into Windows the flags are undefined: no
//!   compiler's code reads them there. A program that does fails its build with the address,
//!   and doesn't run on a flag nobody set. So does one that reads the flags of a function that
//!   stayed in Rust mode, which returns none, or that such a function returns for another.
//!   Reads in a function that stayed in Rust mode aren't looked at: Rust mode drops the flags
//!   at every call, as it always did.
//!
//! The scan goes by the instructions that read flags (`Reads`), on the whole module. An
//! instruction that writes flags counts as writing them whatever its count is: a read behind
//! `shl edx, cl` or `repe cmpsb` isn't found, where a count of 0 leaves the flags alone.
//!
//! An instruction left to an interpreter step (tcir_steps.rs) reads and writes the flags word in
//! the CPU state as the instruction does natively, which is what flag_modes goes by.
//!
//! Not for DOS programs, whose code is often written by hand: they keep every flag.

use super::func::{self, CallTarget, Partition};
use super::tcir::Ir;
use super::tcir_facts::facts;
use super::tcir_facts::{RULE, Told};
use super::tcir_steps::Kind;
use crate::{Block, Instr};
use iced_x86::{FlowControl, Mnemonic, Register, RflagsBits};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The lowered functions with flags that cross a call.
#[derive(Default, Debug)]
pub(super) struct Marks {
    /// They store the flags word at their returns.
    pub returned: BTreeSet<u32>,
    /// They read the arithmetic flags they are entered with, or hand them on.
    pub read: BTreeSet<u32>,
    /// They have an instruction that writes the direction flag.
    pub direction: BTreeSet<u32>,
    /// Indirect (table) call instruction PCs whose returned flags are read by the caller (or
    /// passed through to its caller): caller clears `ret_flags_esp` before the call and checks
    /// `ret_flags_esp == esp` on return.
    pub pointer_flag_calls: BTreeSet<u32>,
    /// Return address (`next_ip`) -> call instruction PC for every call in `pointer_flag_calls`:
    /// checked on trampoline-resumed entry arms as well.
    pub pointer_flag_resumes: BTreeMap<u32, u32>,
    /// Lowered functions (and tail-jump / split-chunk targets) that may return flags through a
    /// call in `pointer_flag_calls`: store post-`ret` ESP into `ret_flags_esp` at `ret`.
    pub pointer_returned: BTreeSet<u32>,
    pub bodies: crate::llvm::BodyFacts,
    /// Lowered `setjmp`-like functions and tail-call wrappers around them (dataflow-proved).
    pub setjmp: BTreeSet<u32>,
    /// What each hands over of the vector registers at its calls and ways out.
    pub words: BTreeMap<u32, facts::words::Words>,
    /// The words of each one's frame that no pointer reaches.
    pub frames: BTreeMap<u32, facts::frame::Frame>,
    /// Warnings for address-taken functions that read flags at entry when the module has an
    /// unresolved pointer call, or one through a table they aren't in (not a build error).
    pub warnings: Vec<String>,
}

#[cfg(test)]
thread_local! {
    /// `Marks::returned` of the last module this thread translated, for the tests that run it.
    pub(super) static RETURNED: std::cell::RefCell<BTreeSet<u32>> = const { std::cell::RefCell::new(BTreeSet::new()) };
}

/// func::flag_modes' sets: the functions a direct call hands the flags (`entry`), and those whose
/// callers read the flags after the call (`ret`).
pub(super) type CallReads = (HashSet<u32>, HashSet<u32>);

/// The marks of a module, or what the scan found. `whole`: the calls through a table that is known
/// to have no other entries (Kept::recheck_tables).
pub(super) fn marks(
    ir: &Ir,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    image: &[u8],
    exports: &[u32],
    slots: &HashMap<u32, u32>,
    flags: Option<&CallReads>,
    whole: &HashSet<u32>,
) -> Result<Marks, String> {
    let told = Told::new(ir, part, blocks, image, exports, slots);
    // The context a divide error's handler gets is no reader: natively it holds the callee's
    // flags too, and nothing looks at them.
    let options = facts::Options {
        fault_flags: false,
        // Nothing hands flags to a callee reached through a pointer.
        pointer_flags: false,
        ..RULE.1
    };
    let facts = told.analyze(ir, options, RULE.2).0;
    let unknown_esp_rets: u32 = ir.regions.iter().map(|r| r.unknown_esp_rets).sum();
    if unknown_esp_rets > 0 {
        log::warn!("tc IR: {unknown_esp_rets} ret(s) with unknown ESP (flags not kept; H366/H433)");
    }
    let lowered = |pc: &u32| facts.funcs.contains_key(pc);
    // A function with an instruction the runtime doesn't step is mostly data that discovery took
    // for code, and would stop there. It says what it reads, and the program is built.
    let stops = ir.steps.iter().filter(|s| s.kind == Kind::Stops);
    let stops: BTreeSet<u32> = stops.map(|s| s.func).collect();
    // Functions that aren't lowered or that stop don't contribute to any callee's `after` set, so
    // their reads aren't blamed on an unrelated callee.
    let active = |pc: &u32| lowered(pc) && !stops.contains(pc);
    let reads = Reads::new(part, blocks, &active);
    let (undefined, warnings) = reads.undefined(&lowered, &|pc| told.open(pc), whole);
    let (warned, undefined): (Vec<_>, Vec<_>) = undefined
        .into_iter()
        .partition(|(f, _, _)| stops.contains(f));
    for (_, _, what) in warned {
        log::warn!("tc IR: {what} (it has an instruction that stops the program)");
    }
    for what in &warnings {
        log::warn!("tc IR: {what}");
    }
    if !undefined.is_empty() {
        let lines: Vec<String> = undefined.into_iter().map(|(_, _, what)| what).collect();
        return Err(lines.join("\n"));
    }
    // Who reads the flags at entry and who returns them is func::flag_modes' answer, the one
    // the lowering went by (front::Formed::with_call_reads): its callers handed the flags to
    // a reader, and read them after the call of a returner. A chunk of a split function
    // stores them at its returns too: one leaves for a sibling through a jump with no known
    // target as a return (front.rs), and the sibling may read them. A chunk counts as reading
    // the flags it is entered with, as llvm.rs has it. None: every function reads and returns
    // them.
    let (mut read, mut returned): (BTreeSet<u32>, BTreeSet<u32>) = match flags {
        Some((entry, ret)) => {
            let chunk = |pc: &u32| part.split.contains_key(pc);
            let read = facts
                .funcs
                .keys()
                .copied()
                .filter(|pc| entry.contains(pc) || chunk(pc));
            let returned = facts
                .funcs
                .keys()
                .copied()
                .filter(|pc| ret.contains(pc) || chunk(pc));
            (read.collect(), returned.collect())
        }
        None => (
            facts.funcs.keys().copied().collect(),
            facts.funcs.keys().copied().collect(),
        ),
    };
    for r in &ir.regions {
        if r.hooked {
            read.insert(r.pc);
            returned.insert(r.pc);
        }
    }
    // H227: a hooked function's replacement may call the hooked function's callees via
    // `lift_call` and observe their returned flags; keep flags on return for those callees too.
    for &pc in &told.hooked_callees {
        if facts.funcs.contains_key(&pc) {
            returned.insert(pc);
        }
    }
    let mut direction = direction_writers(part, blocks);
    direction.retain(lowered);
    returned.extend(&direction);
    let (pointer_flag_calls, pointer_flag_resumes, pointer_returned) =
        reads.pointer_flags(&lowered);
    debug_assert!(
        pointer_returned.iter().all(|pc| returned.contains(pc)),
        "flag_modes missed pointer_returned: {:?}",
        pointer_returned.difference(&returned).collect::<Vec<_>>()
    );
    returned.extend(&pointer_returned);
    #[cfg(test)]
    RETURNED.set(returned.clone());
    // Reuse the module analysis. Only a known frame can take an exceptional
    // continuation locally. Everything else unwinds to the trampoline.
    let mut bodies = crate::llvm::BodyFacts::default();
    let setjmp_imports: BTreeSet<u32> = part
        .funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .filter_map(|b| blocks.get(b).and_then(func::instrs))
        .filter_map(|ins| {
            let last = ins.last()?;
            let name = last.hint.as_deref()?;
            func::returns_twice(name).then(|| last.ip.to_addr())
        })
        .collect();
    let is_setjmp_import = |pc: u32| {
        setjmp_imports.contains(&pc)
            || matches!(
                func::resolve_call(blocks, pc),
                CallTarget::Builtin(name) if func::returns_twice(name)
            )
    };
    let setjmp = crate::llvm::prove_setjmp(ir.regions.iter(), &is_setjmp_import);
    let links_eh = |f: &facts::FuncFacts| {
        f.live.fs_stores != 0
            || f.sites.iter().any(|s| {
                s.any_target().is_some_and(|t| facts.links_handler(t))
                    || told
                        .windows
                        .get(&s.at)
                        .is_some_and(|n| func::links_eh_frame(n))
            })
    };
    let skip_normal: BTreeSet<u32> = facts
        .shared
        .iter()
        .map(|p| p.0)
        .chain(
            facts
                .funcs
                .iter()
                .filter(|(_, f)| links_eh(f))
                .map(|(&pc, _)| pc),
        )
        .collect();
    let mut normal_ret = crate::llvm::prove_normal_returns(ir.regions.iter());
    normal_ret.retain(|pc| !skip_normal.contains(pc));
    bodies.normal_ret = Some(normal_ret);
    told.fill_body_regs(&facts, &mut bodies);
    for r in &ir.regions {
        let Some(f) = facts.funcs.get(&r.pc).filter(|f| !f.split) else {
            continue;
        };
        if !r.hooked && f.sum.x87_ret_depth() == Some(1) && ir.depths.contains_key(&r.pc) {
            bodies.fp.insert(r.pc);
        }
        if !r.hooked
            && let facts::Cleanup::Known(n) = f.sum.cleanup
            && n >= 0
        {
            bodies.ret_pop.insert(r.pc, n);
        }
        let mut entries = BTreeMap::new();
        for site in &f.sites {
            if let Some(pc) = site.cont
                && (told
                    .windows
                    .get(&site.at)
                    .is_some_and(|name| func::returns_twice(name))
                    || site.any_target().is_some_and(|t| setjmp.contains(&t)))
            {
                let offset = r
                    .entries
                    .iter()
                    .find(|&&(epc, _)| epc == pc)
                    .and_then(|&(_, b)| f.blocks[b as usize].esp)
                    .or(site.esp);
                if let Some(offset) = offset {
                    entries.insert(pc, (false, offset));
                }
            }
        }
        if links_eh(f) {
            // For external `_EH_prolog` imports where `facts` has no body for the helper, only
            // `_EH_prolog` / `__EH_prolog` have the fixed `ebp = call_esp - 4` layout (H45).
            let prolog_ebp = f.sites.iter().find_map(|s| {
                let delta = told
                    .windows
                    .get(&s.at)
                    .and_then(|n| func::eh_prolog_ebp_offset(n))?;
                s.esp.map(|e| e.wrapping_add(delta))
            });
            for &(pc, b) in &r.entries {
                let block = &f.blocks[b as usize];
                if pc != r.pc {
                    if let Some(offset) = block.esp {
                        entries.insert(pc, (false, offset));
                    } else if let Some(offset) = block.ebp.or(prolog_ebp) {
                        entries.insert(pc, (true, offset));
                    }
                }
            }
        }
        if !entries.is_empty() {
            bodies.owners.insert(r.pc, entries);
        }
    }
    let frames = told.frames(&facts, options, &setjmp);
    Ok(Marks {
        returned,
        read,
        direction,
        pointer_flag_calls,
        pointer_flag_resumes,
        pointer_returned,
        bodies,
        setjmp,
        frames,
        words: (told.lanes(ir, &facts).into_iter())
            .map(|(pc, f)| (pc, f.words))
            .collect(),
        warnings,
    })
}

/// The arithmetic flags, as iced names them.
const ARITH: u32 = RflagsBits::CF
    | RflagsBits::PF
    | RflagsBits::AF
    | RflagsBits::ZF
    | RflagsBits::SF
    | RflagsBits::OF;

/// What the code from some point on does with the flags it finds there.
#[derive(Clone, Copy, Default, PartialEq)]
struct Fate {
    /// Read by an instruction, in the function or in what it calls.
    read: u32,
    /// Still there at a return of the function.
    pass: u32,
}

/// Where a call goes.
enum Callee {
    Code(u32),
    /// Through a discovered pointer table whose entries all resolve to code in this image.
    Table(Vec<u32>),
    /// Through an unknown pointer, or into Windows.
    Open,
    /// A builtin call that never returns (`ExitProcess`, `exit`, ...).
    NoReturn,
}

/// Who reads which flags: from the x86 instructions, over the whole module.
struct Reads<'a> {
    part: &'a Partition,
    blocks: &'a HashMap<u32, Block>,
    /// What a block does with the flags it is entered with.
    entry: HashMap<u32, Fate>,
    /// Function (a split one whole) -> the flags its lowered direct callers read when it
    /// returns.
    after: BTreeMap<u32, u32>,
}

impl<'a> Reads<'a> {
    fn new(
        part: &'a Partition,
        blocks: &'a HashMap<u32, Block>,
        active: &dyn Fn(&u32) -> bool,
    ) -> Reads<'a> {
        let mut r = Reads {
            part,
            blocks,
            entry: HashMap::new(),
            after: BTreeMap::new(),
        };
        // Both only grow.
        loop {
            let mut changed = false;
            for (&b, block) in blocks {
                let Some(code) = func::instrs(block) else {
                    continue;
                };
                let fate = r.walk(code, &mut |_, _, _| {});
                changed |= r.entry.insert(b, fate).unwrap_or_default() != fate;
            }
            if !changed {
                break;
            }
        }
        loop {
            let mut more: Vec<(u32, u32)> = Vec::new();
            for f in &part.funcs {
                if !active(&f.entry) {
                    continue;
                }
                let own = r.after(f.entry);
                for code in f.blocks.iter().filter_map(|b| r.code(*b)) {
                    r.walk(code, &mut |_, callee, then| match callee {
                        Callee::Code(t) => {
                            more.push((t, then.read | then.pass & own));
                        }
                        Callee::Table(ts) => {
                            let bits = then.read | then.pass & own;
                            if bits != 0 {
                                for t in ts {
                                    more.push((t, bits));
                                }
                            }
                        }
                        Callee::Open | Callee::NoReturn => {}
                    });
                    // A jump into another function: that one returns for this. (A block of
                    // this one can have another function as its owner.)
                    let jumps = r.successors(code).into_iter();
                    more.extend(jumps.filter(|t| !f.blocks.contains(t)).map(|t| (t, own)));
                }
            }
            let mut changed = false;
            for (t, bits) in more {
                if let Some(f) = r.function(t) {
                    let have = r.after.entry(f).or_default();
                    changed |= bits & !*have != 0;
                    *have |= bits;
                }
            }
            if !changed {
                return r;
            }
        }
    }

    fn code(&self, b: u32) -> Option<&'a [Instr]> {
        self.blocks.get(&b).and_then(func::instrs)
    }

    /// The function block `pc` belongs to for dispatch; a split one's chunks count as one.
    fn function(&self, pc: u32) -> Option<u32> {
        let owner = *self.part.owner.get(&pc)?;
        Some(self.part.split.get(&owner).copied().unwrap_or(owner))
    }

    /// The flags direct callers read when the function (or its chunk) at `entry` returns.
    fn after(&self, entry: u32) -> u32 {
        let f = self.part.split.get(&entry).copied().unwrap_or(entry);
        self.after.get(&f).copied().unwrap_or(0)
    }

    fn successors(&self, code: &[Instr]) -> Vec<u32> {
        match code.is_empty() {
            true => Vec::new(),
            false => func::edges(code, &self.part.jump_targets).0,
        }
    }

    fn callee(&self, call: &Instr) -> Callee {
        if let Some(hint) = &call.hint {
            return if super::pops::no_return(hint) {
                Callee::NoReturn
            } else {
                Callee::Open
            };
        }
        if let Some(t) = func::near_target(&call.iced) {
            return match func::resolve_call(self.blocks, t) {
                CallTarget::Code(t) => Callee::Code(t),
                CallTarget::Builtin(name) if super::pops::no_return(name) => Callee::NoReturn,
                CallTarget::Builtin(_) => Callee::Open,
            };
        }
        let at = call.ip.to_addr();
        if !self.part.incomplete_jumps.contains(&at)
            && let Some(ts) = self.part.jump_targets.get(&at)
            && !ts.is_empty()
        {
            let mut code = Vec::with_capacity(ts.len());
            for &t in ts {
                match func::resolve_call(self.blocks, t) {
                    CallTarget::Code(real) => code.push(real),
                    CallTarget::Builtin(_) => return Callee::Open,
                }
            }
            code.sort_unstable();
            code.dedup();
            return Callee::Table(code);
        }
        Callee::Open
    }

    /// A block backward: what it does with the flags it is entered with. `call` gets each call
    /// in it, with what follows that.
    fn walk(&self, code: &[Instr], call: &mut dyn FnMut(&Instr, Callee, Fate)) -> Fate {
        let of = |b: u32| self.entry.get(&b).copied().unwrap_or_default();
        let mut now = Fate::default();
        for t in self.successors(code) {
            now.read |= of(t).read;
            now.pass |= of(t).pass;
        }
        for i in code.iter().rev() {
            match i.iced.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall => {
                    let callee = self.callee(i);
                    if matches!(callee, Callee::NoReturn) {
                        now = Fate::default();
                        continue;
                    }
                    let first = match &callee {
                        Callee::Code(t) => of(*t),
                        Callee::Table(_) | Callee::Open => Fate::default(),
                        Callee::NoReturn => unreachable!(),
                    };
                    call(i, callee, now);
                    now = Fate {
                        read: first.read | first.pass & now.read,
                        pass: first.pass & now.pass,
                    };
                    continue;
                }
                FlowControl::Return => now.pass = ARITH,
                FlowControl::Interrupt => now = Fate::default(),
                _ => {}
            }
            // `pushfd` stores the word for whoever reads it: a test for `cpuid` wants none of
            // these bits, and one that saves and restores the flags doesn't either.
            let read = match i.iced.mnemonic() {
                Mnemonic::Pushf | Mnemonic::Pushfd | Mnemonic::Pushfq => 0,
                _ => i.iced.rflags_read() & ARITH,
            };
            let written = if matches!(
                i.iced.mnemonic(),
                Mnemonic::Bt | Mnemonic::Bts | Mnemonic::Btr | Mnemonic::Btc
            ) {
                i.iced.rflags_modified() & !RflagsBits::AF
            } else {
                i.iced.rflags_modified()
            };
            now.read = read | now.read & !written;
            now.pass &= !written;
        }
        now
    }

    /// The flags read where nothing defines them, by `(function, site_ip, message)`, plus
    /// warnings for address-taken functions reading flags at entry when the module has an
    /// unresolved pointer call or a call through a table that isn't in `whole`: the scan may have
    /// ended before the table did (issue 3429). `lowered`: the functions in IR mode. `open`:
    /// functions whose address is taken or exported (may be called via a pointer).
    fn undefined(
        &self,
        lowered: &dyn Fn(&u32) -> bool,
        open: &dyn Fn(u32) -> bool,
        whole: &HashSet<u32>,
    ) -> (Vec<(u32, Option<u32>, String)>, Vec<String>) {
        let mut found = BTreeSet::new();
        let mut warnings = BTreeSet::new();
        let mut direct_targets = BTreeSet::new();
        let mut table_targets = BTreeSet::new();
        let mut has_pointer_call = false;
        let mut table_calls = BTreeSet::new();
        for f in &self.part.funcs {
            for code in f.blocks.iter().filter_map(|b| self.code(*b)) {
                self.walk(code, &mut |i, callee, _| match callee {
                    Callee::Code(t) => {
                        direct_targets.insert(t);
                    }
                    Callee::Table(ts) if lowered(&f.entry) => {
                        let at = Some(i.ip.to_addr());
                        table_calls.extend(at.filter(|at| !whole.contains(at)));
                        table_targets.extend(ts);
                    }
                    Callee::Table(_) => {}
                    Callee::Open
                        if lowered(&f.entry)
                            && i.iced.flow_control() == FlowControl::IndirectCall
                            && i.hint.is_none() =>
                    {
                        has_pointer_call = true;
                    }
                    Callee::Open | Callee::NoReturn => {}
                });
                for t in self.successors(code) {
                    if !f.blocks.contains(&t) {
                        direct_targets.insert(t);
                    }
                }
            }
        }
        for &t in &table_targets {
            let Some(&owner) = self.part.owner.get(&t) else {
                continue;
            };
            if lowered(&owner) && !self.part.split.contains_key(&owner) {
                let bits = self.entry.get(&t).copied().unwrap_or_default().read & !RflagsBits::AF;
                if bits != 0 {
                    found.insert((
                        owner,
                        None,
                        format!(
                            "function {owner:#x}: {} read at entry of a pointer-called function, \
                             where nothing defines them",
                            names(bits),
                        ),
                    ));
                }
            }
        }
        let through_tables = match table_calls.len() {
            0 => String::new(),
            n => {
                let first: Vec<_> = table_calls
                    .iter()
                    .take(3)
                    .map(|a| format!("{a:#x}"))
                    .collect();
                let more = match n - first.len() {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                let first = first.join(", ");
                format!("; it is in no table read for the calls through a table at {first}{more}")
            }
        };
        for f in &self.part.funcs {
            let own = self.after(f.entry);
            if (has_pointer_call || !table_calls.is_empty())
                && lowered(&f.entry)
                && !table_targets.contains(&f.entry)
                && !self.part.split.contains_key(&f.entry)
                && open(f.entry)
                && !direct_targets.contains(&f.entry)
            {
                let bits =
                    self.entry.get(&f.entry).copied().unwrap_or_default().read & !RflagsBits::AF;
                if bits != 0 {
                    warnings.insert(format!(
                        "function {:#x}: {} read at entry of a pointer-called function, \
                         where nothing defines them{through_tables}",
                        f.entry,
                        names(bits),
                    ));
                }
            }
            let mut report = |i: &Instr, bits: u32, what: &str| {
                // G2: leave AF out of undefined-flag refusals (AF after an opaque call is
                // architectural noise like `lahf`/`pushfd` or unanalyzed data, not an ABI flag).
                let bits = bits & !RflagsBits::AF;
                if bits != 0 {
                    let at = i.ip.to_addr();
                    let what = format!(
                        "function {:#x}: {} read after the {what} at {at:#x}, where nothing \
                         defines them",
                        f.entry,
                        names(bits),
                    );
                    found.insert((f.entry, Some(at), what));
                }
            };
            for code in f.blocks.iter().filter_map(|b| self.code(*b)) {
                let end = code.last().map(|i| (i, i.iced.flow_control()));
                if let Some((i, FlowControl::IndirectBranch)) = end
                    && self.successors(code).is_empty()
                    && !i.hint.as_deref().is_some_and(super::pops::no_return)
                {
                    report(i, own, "jump through a pointer or into Windows");
                }
                if !lowered(&f.entry) {
                    if let Some((i, FlowControl::Return)) = end {
                        report(i, own, "return of a function IR mode didn't lower");
                    }
                    continue;
                }
                self.walk(code, &mut |i, callee, then| {
                    let bits = then.read | then.pass & own;
                    match callee {
                        Callee::Open => report(i, bits, "call through a pointer or into Windows"),
                        Callee::Table(ts) if bits != 0 => {
                            for t in ts {
                                let owner = self.part.owner.get(&t);
                                if owner.is_none_or(|o| !lowered(o)) {
                                    let what = format!(
                                        "table call target {t:#x}, which IR mode didn't lower,"
                                    );
                                    report(i, bits, &what);
                                    continue;
                                }
                                let pass = self.entry.get(&t).copied().unwrap_or_default().pass;
                                if pass & bits != 0 {
                                    let what = format!(
                                        "table call target {t:#x}, which may leave {} undefined,",
                                        names(pass & bits)
                                    );
                                    report(i, bits & pass, &what);
                                }
                            }
                        }
                        Callee::Table(_) => {}
                        Callee::NoReturn => {}
                        Callee::Code(t) => {
                            // Without an owner it is no code tc has: garbage, or a call that
                            // the interpreter takes.
                            let owner = self.part.owner.get(&t);
                            if owner.is_some_and(|o| !lowered(o)) {
                                let what = format!("call of {t:#x}, which IR mode didn't lower,");
                                report(i, bits, &what);
                            }
                        }
                    }
                });
            }
        }
        (found.into_iter().collect(), warnings.into_iter().collect())
    }

    /// The accepted pointer/table calls whose returned flags are read, their return resume
    /// addresses (`next_ip -> call_at`), and the lowered functions that may return for them
    /// (closed over tail-jumps and sibling chunks of split functions).
    fn pointer_flags(
        &self,
        lowered: &dyn Fn(&u32) -> bool,
    ) -> (BTreeSet<u32>, BTreeMap<u32, u32>, BTreeSet<u32>) {
        let mut calls = BTreeSet::new();
        let mut resumes = BTreeMap::new();
        let mut work = Vec::new();
        let mut returned = BTreeSet::new();
        for f in &self.part.funcs {
            if !lowered(&f.entry) {
                continue;
            }
            let own = self.after(f.entry);
            for code in f.blocks.iter().filter_map(|b| self.code(*b)) {
                self.walk(code, &mut |i, callee, then| {
                    // AF alone is no reason to stop, as in `report`.
                    let bits = (then.read | then.pass & own) & !RflagsBits::AF;
                    if bits == 0 {
                        return;
                    }
                    if let Callee::Table(ts) = callee {
                        let call_at = i.ip.to_addr();
                        calls.insert(call_at);
                        resumes.insert(i.next_ip().to_addr(), call_at);
                        for t in ts {
                            if let Some(&o) = self.part.owner.get(&t)
                                && lowered(&o)
                                && returned.insert(o)
                            {
                                work.push(o);
                            }
                        }
                    }
                });
            }
        }
        let by_entry: HashMap<u32, &func::Func> =
            self.part.funcs.iter().map(|f| (f.entry, f)).collect();
        while let Some(entry) = work.pop() {
            if let Some(&parent) = self.part.split.get(&entry)
                && lowered(&parent)
                && returned.insert(parent)
            {
                work.push(parent);
            }
            for (&chunk, &parent) in &self.part.split {
                if parent == entry && lowered(&chunk) && returned.insert(chunk) {
                    work.push(chunk);
                }
            }
            if let Some(f) = by_entry.get(&entry) {
                for code in f.blocks.iter().filter_map(|b| self.code(*b)) {
                    for t in self.successors(code) {
                        if !f.blocks.contains(&t)
                            && let Some(&o) = self.part.owner.get(&t)
                            && lowered(&o)
                            && returned.insert(o)
                        {
                            work.push(o);
                        }
                    }
                }
            }
        }
        (calls, resumes, returned)
    }
}

/// `ir/flag-reads.txt`: every call after which some code reads the flags the call returns, also
/// after direct calls and in functions that stay in Rust mode (which drops the flags at every
/// call of a Windows program). An upper bound: some of it is data taken for code. `lowered`: the
/// functions in IR mode; `stops`: those with an instruction that stops the program.
pub(super) fn list(
    module: &crate::WindowsModule,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    lowered: &dyn Fn(&u32) -> bool,
    stops: &BTreeSet<u32>,
) -> String {
    let reach = super::tcir_steps::reach(module, part, blocks);
    let reads = Reads::new(part, blocks, &|_| true);
    let mut rows = BTreeSet::new();
    for f in &part.funcs {
        let own = reads.after(f.entry);
        let mode = if lowered(&f.entry) { "ir" } else { "rust" };
        let stop = if stops.contains(&f.entry) {
            "stops"
        } else {
            "-"
        };
        for code in f.blocks.iter().filter_map(|b| reads.code(*b)) {
            reads.walk(code, &mut |i, callee, then| {
                let bits = then.read | then.pass & own;
                if bits == 0 {
                    return;
                }
                let (kind, target, kept) = match callee {
                    Callee::Code(t) => {
                        let pass = reads.entry.get(&t).copied().unwrap_or_default().pass;
                        ("direct", format!("{t:x}"), joined(bits & pass, "+"))
                    }
                    Callee::Table(ts) => {
                        let targets: Vec<String> = ts.iter().map(|t| format!("{t:x}")).collect();
                        let pass = ts.iter().fold(0u32, |acc, t| {
                            acc | reads.entry.get(t).copied().unwrap_or_default().pass
                        });
                        ("table", targets.join(","), joined(bits & pass, "+"))
                    }
                    Callee::NoReturn => return,
                    Callee::Open => {
                        let builtin =
                            || match func::resolve_call(blocks, func::near_target(&i.iced)?) {
                                CallTarget::Builtin(name) => Some(name),
                                CallTarget::Code(_) => None,
                            };
                        match i.hint.as_deref().or_else(builtin) {
                            Some(name) => ("windows", name.replace(' ', "_"), String::new()),
                            None if i.iced.memory_index() != Register::None => {
                                ("table", String::new(), String::new())
                            }
                            None => ("pointer", String::new(), String::new()),
                        }
                    }
                };
                let or = |s: String| if s.is_empty() { "-".to_string() } else { s };
                let reader = if then.read != 0 { "here" } else { "caller" };
                rows.insert((
                    f.entry,
                    i.ip.to_addr(),
                    format!(
                        "{kind} {} {} {} {reader} {mode} {stop} {} {}",
                        or(target),
                        joined(bits, "+"),
                        or(kept),
                        reach(i.iced.ip32()).name(),
                        i.iced
                    ),
                ));
            });
        }
    }
    let mut t = String::from(
        "# function address kind target flags kept reader mode stops reach instruction (calls after \
         which flags are read; `table`: through a pointer picked by an index register; `kept`: \
         those of the flags a direct callee may leave as they were before the call, the others it \
         always writes; `caller`: only the function's own callers read them; reach as in steps.txt)\n",
    );
    for (f, at, row) in rows {
        t.push_str(&format!("{f:x} {at:x} {row}\n"));
    }
    t
}

/// "the flags CF ZF are".
fn names(bits: u32) -> String {
    format!("the flags {} are", joined(bits, " "))
}

fn joined(bits: u32, sep: &str) -> String {
    let all = [
        (RflagsBits::CF, "CF"),
        (RflagsBits::PF, "PF"),
        (RflagsBits::AF, "AF"),
        (RflagsBits::ZF, "ZF"),
        (RflagsBits::SF, "SF"),
        (RflagsBits::OF, "OF"),
    ];
    let set = all.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n);
    set.collect::<Vec<_>>().join(sep)
}

/// 64-bit IR mode (issue 3159): functions whose own entry must preserve the caller's
/// arithmetic flags (`runtime::tcir::enter_with_flags`) because they read entry flags or pass
/// them through to a direct caller that reads them.
pub(super) fn long_entry_flags(part: &Partition, blocks: &HashMap<u32, Block>) -> BTreeSet<u32> {
    let reads = Reads::new(part, blocks, &|_| true);
    let mut keep = BTreeSet::new();
    for f in &part.funcs {
        let fate = reads.entry.get(&f.entry).copied().unwrap_or_default();
        if fate.read != 0 || (fate.pass & reads.after(f.entry)) != 0 {
            keep.insert(f.entry);
        }
    }
    keep
}

/// Calls at the end of a block whose fallthrough address is an explicit branch target inside
/// the same function: compilers place cold branch targets immediately after `noreturn` calls
/// (e.g. GCC's `ri.Error(ERR_FATAL, ...)` followed by a `je` jumped to by an earlier `jle`).
fn noreturn_cold_calls(part: &Partition, blocks: &HashMap<u32, Block>) -> BTreeSet<u32> {
    let mut cold = BTreeSet::new();
    for f in &part.funcs {
        let mut branch_targets = BTreeSet::new();
        for &b in &f.blocks {
            let Some(last) = blocks.get(&b).and_then(func::instrs).and_then(|c| c.last()) else {
                continue;
            };
            match last.iced.flow_control() {
                FlowControl::UnconditionalBranch | FlowControl::ConditionalBranch => {
                    if let Some(t) = func::near_target(&last.iced) {
                        branch_targets.insert(t);
                    }
                }
                FlowControl::IndirectBranch => {
                    if let Some(ts) = part.jump_targets.get(&last.ip.to_addr()) {
                        branch_targets.extend(ts.iter().copied());
                    }
                }
                _ => {}
            }
        }
        for &b in &f.blocks {
            let Some(last) = blocks.get(&b).and_then(func::instrs).and_then(|c| c.last()) else {
                continue;
            };
            if matches!(
                last.iced.flow_control(),
                FlowControl::Call | FlowControl::IndirectCall
            ) && branch_targets.contains(&last.iced.next_ip32())
            {
                cold.insert(last.ip.to_addr());
            }
        }
    }
    cold
}

/// 64-bit IR mode (issue 3159): check for undefined cross-call flag reads (after a pointer or
/// Windows call, or at entry of a pointer-called open function). Functions with a gap exit,
/// or a call followed directly by an explicit branch target (likely a `noreturn` call before a
/// cold block), warn instead of failing.
pub(super) fn check_long_undefined(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    lowered: &dyn Fn(&u32) -> bool,
    open: &dyn Fn(u32) -> bool,
    gaps: &BTreeSet<u32>,
) -> Result<Vec<String>, String> {
    let reads = Reads::new(part, blocks, lowered);
    let cold_calls = noreturn_cold_calls(part, blocks);
    let (undefined, warnings) = reads.undefined(lowered, open, &HashSet::new());
    let (warned, undefined): (Vec<_>, Vec<_>) = undefined
        .into_iter()
        .partition(|(f, at, _)| gaps.contains(f) || at.is_some_and(|ip| cold_calls.contains(&ip)));
    let mut emitted = Vec::with_capacity(warned.len() + warnings.len());
    for (_, _, what) in warned {
        log::warn!("tc IR (64-bit): {what} (gap exit or branch target after likely noreturn call)");
        emitted.push(what);
    }
    for what in warnings {
        log::warn!("tc IR (64-bit): {what}");
        emitted.push(what);
    }
    if !undefined.is_empty() {
        let lines: Vec<String> = undefined.into_iter().map(|(_, _, what)| what).collect();
        return Err(lines.join("\n"));
    }
    Ok(emitted)
}

/// The functions with an instruction that writes the direction flag.
fn direction_writers(part: &Partition, blocks: &HashMap<u32, Block>) -> BTreeSet<u32> {
    let writes = |b: &u32| {
        let code = blocks.get(b).and_then(func::instrs).unwrap_or(&[]);
        code.iter().any(|i| {
            matches!(
                i.iced.mnemonic(),
                Mnemonic::Cld
                    | Mnemonic::Std
                    | Mnemonic::Popf
                    | Mnemonic::Popfd
                    | Mnemonic::Iret
                    | Mnemonic::Iretd
            )
        })
    };
    let with = part.funcs.iter().filter(|f| f.blocks.iter().any(writes));
    with.map(|f| f.entry).collect()
}
