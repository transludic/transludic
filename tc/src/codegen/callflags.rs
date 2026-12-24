//! Flags across calls (deusex-web ticket 3023). A compiled function's flags are values of its
//! own: nothing passes them to its caller, as nothing would natively pay for it. Two things
//! are checked here, on the facts of the whole module (jit facts.rs):
//!
//! - **Marks.** A function whose direct caller reads the arithmetic flags after the call leaves
//!   them in the CPU state at its `ret`, and so does a function whose flags such a one passes
//!   on. So does a function that writes the direction flag, whoever reads it. No other function
//!   stores flags when it returns.
//! - **The scan.** After a call through a pointer or into Windows the flags are undefined: no
//!   compiler's code reads them there. A program that does fails its build with the address,
//!   and doesn't run on a flag nobody set. So does one that reads the flags of a function that
//!   stayed in Rust mode, which returns none, or that such a function returns for another.
//!   Reads in a function that stayed in Rust mode aren't looked at: Rust mode drops the flags
//!   at every call, as it always did.
//!
//! The facts take what they can't follow (a jump to an unknown address, another chunk of a
//! split function) as a read. That is right for a mark, which costs a store, and wrong for
//! refusing a program, so the scan goes by the instructions that read flags (`Reads`). An
//! instruction that writes flags counts as writing them whatever its count is: a read behind
//! `shl edx, cl` or `repe cmpsb` isn't found, where a count of 0 leaves the flags alone.
//!
//! An instruction left to an interpreter step (tcir_steps.rs) reads and writes the flags word in
//! the CPU state, and the facts take its way out for a trap whose context nobody looks at:
//! `with_steps` adds the marks it needs.
//!
//! Not for DOS programs, whose code is often written by hand: they keep every flag.

use super::func::{self, CallTarget, Partition};
use super::tcir::Ir;
use super::tcir_facts::facts::{self, Facts};
use super::tcir_facts::{RULE, Told};
use super::tcir_steps::Kind;
use crate::{Block, Instr};
use iced_x86::{FlowControl, Mnemonic, RflagsBits};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The lowered functions with flags that cross a call.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Marks {
    /// They store the flags word at their returns.
    pub returned: BTreeSet<u32>,
    /// They read the arithmetic flags they are entered with, or hand them on.
    pub read: BTreeSet<u32>,
    pub bodies: crate::llvm::BodyFacts,
}

/// The marks of a module, or what the scan found.
pub(super) fn marks(
    ir: &Ir,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    image: &[u8],
    exports: &[u32],
    slots: &HashMap<u32, u32>,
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
    let lowered = |pc: &u32| facts.funcs.contains_key(pc);
    let reads = Reads::new(part, blocks, &lowered);
    // A function with an instruction the runtime doesn't step is mostly data that discovery took
    // for code, and would stop there. It says what it reads, and the program is built.
    let stops = ir.steps.iter().filter(|s| s.kind == Kind::Stops);
    let stops: BTreeSet<u32> = stops.map(|s| s.func).collect();
    let (warned, undefined): (Vec<_>, Vec<_>) = reads
        .undefined(&lowered)
        .into_iter()
        .partition(|(f, _)| stops.contains(f));
    for (_, what) in warned {
        log::warn!("tc IR: {what} (it has an instruction that stops the program)");
    }
    if !undefined.is_empty() {
        let lines: Vec<String> = undefined.into_iter().map(|(_, what)| what).collect();
        return Err(lines.join("\n"));
    }
    let need = needed(&facts, part);
    let marked = need.need.iter().filter(|(_, n)| n.0 & facts::ARITH != 0);
    let mut returned: BTreeSet<u32> = marked.map(|(&pc, _)| pc).collect();
    let direction = direction_writers(part, blocks);
    returned.extend(direction.iter().filter(|pc| lowered(pc)));
    let read = |pc: &u32| facts.flags_in(&need, *pc) & facts::ARITH != 0;
    let read = facts.funcs.keys().copied().filter(read).collect();
    // Reuse the module analysis. Only a known frame can take an exceptional
    // continuation locally. Everything else unwinds to the trampoline.
    let mut bodies = crate::llvm::BodyFacts::default();
    for r in &ir.regions {
        let Some(f) = facts.funcs.get(&r.pc).filter(|f| !f.split) else {
            continue;
        };
        if f.sum.x87_ret_depth() == Some(1) && ir.depths.contains_key(&r.pc) {
            bodies.fp.insert(r.pc);
        }
        let mut entries = BTreeMap::new();
        for site in &f.sites {
            if let Some(pc) = site.cont
                && told
                    .windows
                    .get(&site.at)
                    .is_some_and(|name| func::returns_twice(name))
                && let Some(offset) = site.esp
            {
                // The setjmp family is cdecl, arguments still on the stack.
                entries.insert(pc, (false, offset));
            }
        }
        if f.live.fs_stores != 0 {
            for &(pc, b) in &r.entries {
                let block = &f.blocks[b as usize];
                if pc != r.pc
                    && let Some(offset) = block.esp.or(block.ebp)
                {
                    entries.insert(pc, (block.esp.is_none(), offset));
                }
            }
        }
        if !entries.is_empty() {
            bodies.owners.insert(r.pc, entries);
        }
    }
    Ok(Marks {
        returned,
        read,
        bodies,
    })
}

/// Which arithmetic flags of a function a direct caller reads, or may.
fn needed(facts: &Facts, part: &Partition) -> facts::ReturnFlags {
    // Code outside the regions reads nothing: Rust mode's functions drop the flags at every
    // call, and other images' code comes in through a pointer.
    let callers = facts::Callers {
        open: &|_| false,
        direct: &BTreeSet::new(),
        indirect: 0,
        whole: &|pc| part.split.get(&pc).copied(),
    };
    facts::return_flags(facts, &callers)
}

/// The arithmetic flags, as iced names them (tc has no AF).
const ARITH: u32 =
    RflagsBits::CF | RflagsBits::PF | RflagsBits::ZF | RflagsBits::SF | RflagsBits::OF;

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
    /// Through a pointer, or into Windows.
    Open,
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
        lowered: &dyn Fn(&u32) -> bool,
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
                let own = r.after(f.entry);
                let reads = if lowered(&f.entry) { ARITH } else { 0 };
                for code in f.blocks.iter().filter_map(|b| r.code(*b)) {
                    r.walk(code, &mut |_, callee, then| {
                        if let Callee::Code(t) = callee {
                            more.push((t, then.read & reads | then.pass & own));
                        }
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
        if call.hint.is_some() {
            return Callee::Open;
        }
        match func::near_target(&call.iced).map(|t| func::resolve_call(self.blocks, t)) {
            Some(CallTarget::Code(t)) => Callee::Code(t),
            Some(CallTarget::Builtin(_)) | None => Callee::Open,
        }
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
                    let first = match callee {
                        Callee::Code(t) => of(t),
                        Callee::Open => Fate::default(),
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
                Mnemonic::Pushf | Mnemonic::Pushfd => 0,
                _ => i.iced.rflags_read() & ARITH,
            };
            let written = i.iced.rflags_modified();
            now.read = read | now.read & !written;
            now.pass &= !written;
        }
        now
    }

    /// The flags read where nothing defines them, by function. `lowered`: the functions in IR
    /// mode.
    fn undefined(&self, lowered: &dyn Fn(&u32) -> bool) -> Vec<(u32, String)> {
        let mut found = BTreeSet::new();
        for f in &self.part.funcs {
            let own = self.after(f.entry);
            let mut report = |i: &Instr, bits: u32, what: &str| {
                if bits != 0 {
                    let what = format!(
                        "function {:#x}: {} read after the {what} at {:#x}, where nothing \
                         defines them",
                        f.entry,
                        names(bits),
                        i.ip.to_addr()
                    );
                    found.insert((f.entry, what));
                }
            };
            for code in f.blocks.iter().filter_map(|b| self.code(*b)) {
                let end = code.last().map(|i| (i, i.iced.flow_control()));
                if let Some((i, FlowControl::IndirectBranch)) = end
                    && self.successors(code).is_empty()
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
        found.into_iter().collect()
    }
}

/// "the flags CF ZF are".
fn names(bits: u32) -> String {
    let all = [
        (RflagsBits::CF, "CF"),
        (RflagsBits::PF, "PF"),
        (RflagsBits::ZF, "ZF"),
        (RflagsBits::SF, "SF"),
        (RflagsBits::OF, "OF"),
    ];
    let set = all.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n);
    format!("the flags {} are", set.collect::<Vec<_>>().join(" "))
}

/// The functions with an instruction that writes the direction flag.
/// Every function `marks` stores the arithmetic flags at the returns of (less those that only
/// write the direction flag) is one whose callers func::flag_modes found reading them after the
/// call (`ret`), and every function marked as reading the flags it is entered with is one
/// flag_modes found reading them at its entry (`entry`): the calls to it handed it the flags
/// (front::Formed::need).
pub(super) fn check_returners(
    marks: &Marks,
    entry: &std::collections::HashSet<u32>,
    ret: &std::collections::HashSet<u32>,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> Result<(), String> {
    let direction = direction_writers(part, blocks);
    let owner = |pc: u32| part.split.get(&pc).copied().unwrap_or(pc);
    let has =
        |set: &std::collections::HashSet<u32>, m: u32| set.contains(&m) || set.contains(&owner(m));
    let returned = marks
        .returned
        .iter()
        .filter(|&&m| !has(ret, m) && !direction.contains(&m));
    let returned = returned.map(|m| {
        format!("tc IR: {m:#x} returns flags its callers read, but its calls don't hand them")
    });
    let read = marks.read.iter().filter(|&&m| !has(entry, m));
    let read = read.map(|m| {
        format!("tc IR: {m:#x} reads the flags it is entered with, but its calls don't hand them")
    });
    let missed: Vec<String> = returned.chain(read).collect();
    if missed.is_empty() {
        Ok(())
    } else {
        Err(missed.join("\n"))
    }
}

/// The marks the interpreter steps of `ir` need besides those of the facts: a step reads the
/// flags as the CPU state has them. A stepped function whose flags at its entry are read
/// (func::flag_modes' `entry`) is handed them, and through its callers, where they hand on
/// their own; a function whose flags are read after its call (`ret`) stores them if a stepped
/// function calls it, or one that calls such a reader, and so does one whose flags that one
/// returns.
pub(super) fn with_steps(
    marks: &mut Marks,
    ir: &Ir,
    entry: &std::collections::HashSet<u32>,
    ret: &std::collections::HashSet<u32>,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) {
    let stepped: BTreeSet<u32> = ir.steps.iter().map(|s| s.func).collect();
    if stepped.is_empty() {
        return;
    }
    let lowered: BTreeSet<u32> = ir.regions.iter().map(|r| r.pc).collect();
    let has = |set: &std::collections::HashSet<u32>, f: u32| {
        set.contains(&f) || part.split.get(&f).is_some_and(|w| set.contains(w))
    };
    // The direct calls and jumps between functions.
    let mut goes: Vec<(u32, u32)> = Vec::new();
    for f in &part.funcs {
        for code in (f.blocks.iter()).filter_map(|b| blocks.get(b).and_then(func::instrs)) {
            if code.is_empty() {
                continue;
            }
            let calls = code.iter().filter_map(|i| {
                match func::resolve_call(blocks, func::near_target(&i.iced)?) {
                    CallTarget::Code(t) => Some(t),
                    CallTarget::Builtin(_) => None,
                }
            });
            let jumps = func::edges(code, &part.jump_targets).0.into_iter();
            let out = calls.chain(jumps.filter(|t| !f.blocks.contains(t)));
            goes.extend(out.filter_map(|t| Some((f.entry, *part.owner.get(&t)?))));
        }
    }
    let grow = |from: BTreeSet<u32>, next: &dyn Fn(u32) -> Vec<u32>| {
        let mut all = from.clone();
        let mut work: Vec<u32> = from.into_iter().collect();
        while let Some(f) = work.pop() {
            work.extend(next(f).into_iter().filter(|&g| all.insert(g)));
        }
        all
    };
    let callers = |t: u32| -> Vec<u32> {
        let to = goes.iter().filter(|g| g.1 == t && has(entry, g.0));
        to.map(|g| g.0).collect()
    };
    let callees = |f: u32| -> Vec<u32> {
        let from = goes.iter().filter(|g| g.0 == f && has(ret, g.1));
        from.map(|g| g.1).collect()
    };
    let readers = stepped.iter().copied().filter(|&f| has(entry, f)).collect();
    let readers = grow(readers, &callers);
    let before = goes.iter().filter(|g| readers.contains(&g.1)).map(|g| g.0);
    let first = stepped.iter().copied().chain(before);
    let first = first.flat_map(callees).collect();
    marks.read.extend(readers.intersection(&lowered));
    marks
        .returned
        .extend(grow(first, &callees).intersection(&lowered));
}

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
