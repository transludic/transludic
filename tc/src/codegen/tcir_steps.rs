//! The instructions tc IR mode leaves to the interpreter, one at a time (deusex-web issue
//! 2958). A function is lowered whole or not at all (tcir.rs), so one instruction the IR can't
//! take kept its whole function in Rust mode. Instead, the compiled code can leave at that
//! instruction (front.rs `form_steps`, the exit a trap has), the runtime runs it alone
//! (runtime interp/step.rs) and the compiled code carries on after it.
//!
//! `TC_IR_FALLBACK=interp` turns it on; by default (`rust`) such a function stays in Rust mode.
//! `TC_IR_STEP=<file>` steps the instructions at the listed addresses (as TC_IR's lists)
//! whatever the default, though the IR can lower them: for tests.
//!
//! The runtime steps only the forms a test has compared with a processor (steppable.rs, whose
//! list tc reads here). Any other gets the same exit, and the program stops there, naming the
//! instruction, if it ever runs: they are mostly data that discovery took for code.
//! `<crate>/ir/steps.txt` lists every site.
//!
//! Only 32-bit Windows modules: a DOS program's code gets no interpreter for a missing form.

use std::collections::{BTreeSet, HashMap, HashSet};

use iced_x86::{FlowControl, Instruction};

use super::CodeGen;
use super::func::{self, Func, Partition};
use crate::steppable::can_step;
use crate::{Block, Instr, Module, front};

/// Which instructions are stepped.
#[derive(Clone, Debug, Default)]
pub struct Steps {
    /// What the IR can't lower (TC_IR_FALLBACK=interp).
    pub interp: bool,
    /// Those at these addresses (TC_IR_STEP).
    pub forced: HashSet<u32>,
}

impl Steps {
    /// What the environment asks for, for a module TC_IR translates. None: nothing is stepped,
    /// and tc does exactly what it did without this.
    pub fn from_env() -> Option<Steps> {
        super::tcir::selection()?;
        Steps::parse(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    fn parse(var: impl Fn(&str) -> Option<String>) -> Option<Steps> {
        let interp = match var("TC_IR_FALLBACK").as_deref() {
            None | Some("rust") => false,
            Some("interp") => true,
            Some(v) => panic!("TC_IR_FALLBACK={v}: rust or interp"),
        };
        let forced = var("TC_IR_STEP").map(|p| super::tcir::read_list(&p));
        (interp || forced.is_some()).then(|| Steps {
            interp,
            forced: forced.unwrap_or_default(),
        })
    }

    /// Whether a module's code may be stepped.
    pub fn apply_to(module: &Module) -> bool {
        matches!(module, Module::Windows(m) if m.bits == 32 && !m.flat_dos)
    }

    /// Whether `i` is stepped; `prev` is the instruction before it in its block. (A trap has
    /// that exit already.)
    pub fn wants(&self, i: &Instruction, prev: Option<&Instruction>) -> bool {
        !front::tcfn::is_trap(i)
            && (self.forced.contains(&i.ip32()) || self.interp && !lowered(i, prev))
    }

    /// The stepped instructions of a function's blocks.
    pub fn of(&self, code: &[(u32, &[Instr])]) -> HashSet<u32> {
        let mut v = HashSet::new();
        for (_, is) in code {
            for (n, i) in is.iter().enumerate() {
                let prev = n.checked_sub(1).map(|p| &is[p].iced);
                if self.wants(&i.iced, prev) {
                    v.insert(i.iced.ip32());
                }
            }
        }
        v
    }
}

/// Whether tc's IR takes `i`: the front end does, and tc's own limits (tcir.rs try_ir) allow it.
fn lowered(i: &Instruction, prev: Option<&Instruction>) -> bool {
    front::tcfn::lowers(i, prev)
        && (!front::supported(i) || super::tcir::tc_supported(i.mnemonic()))
        && !super::tcir::vector_unsupported(i)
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

/// A stepped instruction, for `ir/steps.txt`.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    pub func: u32,
    pub at: u32,
    pub text: String,
    pub bytes: Vec<u8>,
    /// The runtime runs the form; otherwise the program stops there.
    pub runs: bool,
    /// The IR takes it, and TC_IR_STEP asked for it.
    pub forced: bool,
    /// It is in a loop of its function.
    pub in_loop: bool,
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
        match self.ir_steps {
            Some(s) if Steps::apply_to(self.module) => s.of(code),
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
                    runs: can_step(&i.iced),
                    forced: lowered(&i.iced, prev),
                    in_loop: in_loop(b, f, part, blocks),
                });
            }
        }
        v.sort_by_key(|s| s.at);
        v
    }
}

/// `ir/steps.txt`.
pub(super) fn list(sites: &[Site]) -> String {
    use std::fmt::Write as _;
    let mut t = String::from(
        "# function address bytes what loop instruction (instructions left to an interpreter \
         step; `stops`: the runtime doesn't run the form, and the program stops there)\n",
    );
    for s in sites {
        let bytes: String = s.bytes.iter().map(|b| format!("{b:02x}")).collect();
        let what = match (s.runs, s.forced) {
            (false, _) => "stops",
            (true, true) => "forced",
            (true, false) => "step",
        };
        let place = if s.in_loop { "loop" } else { "-" };
        let _ = writeln!(
            t,
            "{:x} {:x} {bytes} {what} {place} {}",
            s.func, s.at, s.text
        );
    }
    t
}
