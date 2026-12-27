//! The instructions tc IR mode leaves to the interpreter, one at a time (deusex-web issue
//! 2958). A function is lowered whole or not at all (tcir.rs), so one instruction the IR can't
//! take would keep its whole function in Rust mode. Instead, the compiled code leaves at that
//! instruction (front.rs `form_steps`, the exit a trap has), the runtime runs it alone
//! (runtime interp/step.rs) and the compiled code carries on after it.
//!
//! `TC_IR_STEP=<file>` also steps the instructions at the listed addresses (as TC_IR's lists),
//! though the IR can lower them: for tests.
//!
//! The runtime steps only the forms a test has compared with a processor (steppable.rs, whose
//! list tc reads here). Any other gets the same exit, and the program stops there, naming the
//! instruction, if it ever runs: they are mostly data that discovery took for code. SSE without
//! tc --sse gets it too, and SSSE3, SSE4 and AVX always: the processor the program is shown has
//! none, and the runtime delivers the invalid opcode.
//! `<crate>/ir/steps.txt` lists every site, with how the translator came to its code (`Reach`):
//! the build log names the first ones that stop the program in code the entry point or an export
//! reaches by calls and jumps, so that a missing form shows when the program is built and not
//! when it is run.
//!
//! 32-bit Windows and flat DOS modules: 64-bit and real-mode DOS code get no step list here.

use std::collections::{BTreeSet, HashMap, HashSet};

use iced_x86::{FlowControl, Instruction};

use super::CodeGen;
use super::func::{self, CallTarget, Func, Partition};
use crate::steppable::{absent, can_step};
use crate::{Block, Instr, Module, front};

/// Which instructions are stepped: those the IR can't lower, and the ones a test asks for.
#[derive(Clone, Debug, Default)]
pub struct Steps {
    /// Stepped though the IR may lower them: the addresses TC_IR_STEP lists.
    pub forced: HashSet<u32>,
}

impl Steps {
    /// The steps of a module translated in IR mode.
    pub fn from_env() -> Option<Steps> {
        let forced = std::env::var("TC_IR_STEP").ok().filter(|v| !v.is_empty());
        Some(Steps {
            forced: forced.map_or_else(HashSet::new, |p| super::tcir::read_list(&p)),
        })
    }

    /// Whether a module's code may be stepped (32-bit Windows and flat DOS).
    pub fn apply_to(module: &Module) -> bool {
        matches!(module, Module::Windows(m) if m.bits == 32)
    }

    /// Whether `i` is stepped; `prev` is the instruction before it in its block. (A trap has
    /// that exit already.)
    pub fn wants(&self, i: &Instruction, prev: Option<&Instruction>, dos: bool) -> bool {
        let trap = if dos {
            front::tcfn::is_trap_dos(i)
        } else {
            front::tcfn::is_trap(i)
        };
        !trap && (self.forced.contains(&i.ip32()) || !lowered(i, prev, dos))
    }

    /// Whether `i` is stepped and the runtime runs it, so that the function is entered again
    /// where it leads. Not one that stops the program or is delivered as an invalid opcode: such
    /// sites are mostly data taken for code, whose function needs no more entries for them.
    pub fn comes_back(&self, i: &Instruction, prev: Option<&Instruction>, dos: bool) -> bool {
        self.wants(i, prev, dos) && matches!(kind(i, prev, dos), Kind::Step | Kind::Forced)
    }

    /// The stepped instructions of a function's blocks.
    pub fn of(&self, code: &[(u32, &[Instr])], dos: bool) -> HashSet<u32> {
        let mut v = HashSet::new();
        for (_, is) in code {
            for (n, i) in is.iter().enumerate() {
                let prev = n.checked_sub(1).map(|p| &is[p].iced);
                if self.wants(&i.iced, prev, dos) {
                    v.insert(i.iced.ip32());
                }
            }
        }
        v
    }
}

/// Whether tc's IR takes `i`: the front end does, and tc's own limits (tcir.rs try_ir) allow it.
pub(super) fn lowered(i: &Instruction, prev: Option<&Instruction>, dos: bool) -> bool {
    let fe = if dos {
        front::tcfn::lowers_dos(i, prev)
    } else {
        front::tcfn::lowers(i, prev)
    };
    fe && super::tcir::untested(i, dos).is_none() && !super::tcir::vector_unsupported(i)
}

/// Whether the code carries on after `i` once it has been stepped: tc splits its block there,
/// so the runtime finds compiled code at the next address. (Control flow that doesn't come back
/// ends its block, and a block after it would be a function of its own.)
pub fn carries_on(i: &Instruction) -> bool {
    matches!(
        i.flow_control(),
        FlowControl::Next | FlowControl::Call | FlowControl::IndirectCall
    )
}

/// What the step at a site comes to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The runtime runs the form.
    Step,
    /// So it does, and the IR takes it too: TC_IR_STEP asked for it.
    Forced,
    /// SSE without tc --sse: an invalid opcode, delivered to the program.
    NoSse,
    /// An instruction of an extension cpuid doesn't report (SSSE3 and up; xgetbv): the same.
    NoCpu,
    /// The runtime doesn't run the form: the program stops there.
    Stops,
}

/// How the translator came to a piece of code.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Reach {
    /// By direct calls, jumps and switch tables from the entry point or an export. (Data can be
    /// among it, behind a call that doesn't return.)
    Direct,
    /// By those from an address the relocation table names (a vtable's function, a callback).
    Pointer,
    /// Neither: a scan of the image found it, or nothing says how. Data taken for code is here,
    /// and in an image without relocations a function only a pointer reaches.
    #[default]
    Found,
}

impl Reach {
    pub(super) fn name(self) -> &'static str {
        match self {
            Reach::Direct => "direct",
            Reach::Pointer => "pointer",
            Reach::Found => "found",
        }
    }
}

/// A stepped instruction, for `ir/steps.txt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub func: u32,
    pub at: u32,
    pub text: String,
    pub bytes: Vec<u8>,
    pub kind: Kind,
    /// It is in a loop of its function.
    pub in_loop: bool,
    pub reach: Reach,
}

fn kind(i: &Instruction, prev: Option<&Instruction>, dos: bool) -> Kind {
    if super::tcir::vector_unsupported(i) {
        Kind::NoSse
    } else if absent(i) {
        Kind::NoCpu
    } else if !can_step(i) || (dos && i.mnemonic() == iced_x86::Mnemonic::Verr) {
        Kind::Stops
    } else if lowered(i, prev, dos) {
        Kind::Forced
    } else {
        Kind::Step
    }
}

/// Whether the block at `b` can be reached again from its own end, within the function.
fn in_loop(b: u32, f: &Func, part: &Partition, blocks: &HashMap<u32, Block>) -> bool {
    let next = |b: u32| {
        blocks
            .get(&b)
            .and_then(func::instrs)
            .filter(|is| !is.is_empty())
            .map_or(Vec::new(), |is| func::edges(is, &part.jump_targets).0)
    };
    let mut seen = HashSet::new();
    let mut work = next(b);
    while let Some(s) = work.pop() {
        if s == b {
            return true;
        }
        if f.blocks.contains(&s) && seen.insert(s) {
            work.extend(next(s));
        }
    }
    false
}

impl CodeGen<'_> {
    /// The stepped instructions of a function `try_ir` is to lower.
    pub(super) fn stepped(&self, code: &[(u32, &[Instr])]) -> HashSet<u32> {
        let dos = self.module.is_flat_dos();
        match self.ir_steps {
            Some(s) if Steps::apply_to(self.module) => s.of(code, dos),
            _ => HashSet::new(),
        }
    }

    /// The stepped instructions of a lowered function, by address.
    pub(super) fn step_sites(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> Vec<Site> {
        let dos = self.module.is_flat_dos();
        let mut v = Vec::new();
        let mut done = BTreeSet::new();
        for &b in &f.blocks {
            let Some(is) = blocks.get(&b).and_then(func::instrs) else {
                continue;
            };
            let stepped = self.stepped(&[(b, is)]);
            for (n, i) in is.iter().enumerate() {
                let at = i.iced.ip32();
                if !stepped.contains(&at) || !done.insert(at) {
                    continue;
                }
                let prev = n.checked_sub(1).map(|p| &is[p].iced);
                v.push(Site {
                    func: f.entry,
                    at,
                    text: i.iced.to_string(),
                    bytes: self.mem.slice(at, i.iced.len() as u32).to_vec(),
                    kind: kind(&i.iced, prev, dos),
                    in_loop: in_loop(b, f, part, blocks),
                    reach: Reach::default(),
                });
            }
        }
        v.sort_by_key(|s| s.at);
        v
    }
}

/// The instructions of the blocks that `roots` reach by direct calls, jumps, switch tables and
/// falling through.
fn reached(
    roots: impl IntoIterator<Item = u32>,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> HashSet<u32> {
    let (mut seen, mut at) = (HashSet::new(), HashSet::new());
    let mut work: Vec<u32> = roots.into_iter().collect();
    while let Some(b) = work.pop() {
        if !seen.insert(b) {
            continue;
        }
        let Some(is) = blocks.get(&b).and_then(func::instrs) else {
            continue;
        };
        if is.is_empty() {
            continue;
        }
        at.extend(is.iter().map(|i| i.iced.ip32()));
        let (next, calls) = func::edges(is, &part.jump_targets);
        work.extend(next);
        for t in calls {
            if let CallTarget::Code(t) = func::resolve_call(blocks, t) {
                work.push(t);
            }
        }
    }
    at
}

/// How the translator came to each instruction of a Windows module.
pub(super) fn reach(
    m: &crate::WindowsModule,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> impl Fn(u32) -> Reach {
    let roots = m.exports.iter().copied().chain([m.entry_point]);
    let direct = reached(roots, part, blocks);
    let named = m.reloc_entries.iter().chain(&m.reloc_pointers).copied();
    let pointer = reached(named, part, blocks);
    move |at| {
        if direct.contains(&at) {
            Reach::Direct
        } else if pointer.contains(&at) {
            Reach::Pointer
        } else {
            Reach::Found
        }
    }
}

/// Fill in each site's `reach`.
pub(super) fn mark_reach(
    sites: &mut [Site],
    module: &Module,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) {
    let Module::Windows(m) = module else { return };
    if sites.is_empty() {
        return;
    }
    let reach = reach(m, part, blocks);
    for s in sites {
        s.reach = reach(s.at);
    }
}

/// What the build log says of the sites that stop the program in code `Reach::Direct` (or,
/// without any, in code `Reach::Pointer`): how many, the first few, and how many others there
/// are. None without a direct or pointer-reached site.
pub(super) fn stops_warning(sites: &[Site]) -> Option<String> {
    const NAMED: usize = 8;
    let stops = || sites.iter().filter(|s| s.kind == Kind::Stops);
    let direct = || stops().filter(|s| s.reach == Reach::Direct);
    let n = direct().count();
    if n > 0 {
        let named: Vec<String> = direct()
            .take(NAMED)
            .map(|s| format!("{:x} {}", s.at, s.text))
            .collect();
        let more = if n > NAMED { ", ..." } else { "" };
        return Some(format!(
            "tc IR: THE PROGRAM STOPS at {n} instructions it reaches by calls and jumps, if they \
             run (neither the IR nor the interpreter step has them): {}{more} ({} more in code \
             only pointers or a scan led to)",
            named.join(", "),
            stops().count() - n
        ));
    }
    let pointer = || stops().filter(|s| s.reach == Reach::Pointer);
    let n = pointer().count();
    if n == 0 {
        return None;
    }
    let named: Vec<String> = pointer()
        .take(NAMED)
        .map(|s| format!("{:x} {}", s.at, s.text))
        .collect();
    let more = if n > NAMED { ", ..." } else { "" };
    Some(format!(
        "tc IR: the program may stop at {n} instructions reached only through pointers, if they \
         run (neither the IR nor the interpreter step has them): {}{more} ({} more in code only a \
         scan led to)",
        named.join(", "),
        stops().count() - n
    ))
}

/// `ir/steps.txt`.
pub(super) fn list(sites: &[Site]) -> String {
    use std::fmt::Write as _;
    let mut t = String::from(
        "# function address bytes what loop reach instruction (instructions left to an \
         interpreter step; `no-sse`: an invalid opcode in a build without tc --sse; `no-cpu`: \
         one always, as cpuid reports no such extension; `stops`: the \
         runtime doesn't run the form, and the program stops there; `direct`: calls and jumps \
         lead there from the entry point or an export, `pointer`: from a relocated address, \
         `found`: neither)\n",
    );
    for s in sites {
        let bytes: String = s.bytes.iter().map(|b| format!("{b:02x}")).collect();
        let what = match s.kind {
            Kind::Step => "step",
            Kind::Forced => "forced",
            Kind::NoSse => "no-sse",
            Kind::NoCpu => "no-cpu",
            Kind::Stops => "stops",
        };
        let place = if s.in_loop { "loop" } else { "-" };
        let reach = s.reach.name();
        let _ = writeln!(
            t,
            "{:x} {:x} {bytes} {what} {place} {reach} {}",
            s.func, s.at, s.text
        );
    }
    t
}
