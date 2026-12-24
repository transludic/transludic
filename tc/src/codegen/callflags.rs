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
//!   and doesn't run on a flag nobody set.
//!
//! Not for DOS programs, whose code is often written by hand: they keep every flag.

use super::func::{self, Partition};
use super::tcir::Ir;
use super::tcir_facts::facts::{self, Facts, SiteKind};
use super::tcir_facts::{RULE, Told};
use crate::Block;
use iced_x86::Mnemonic;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The lowered functions that store the flags word at their returns, or what the scan found.
pub(super) fn marks(
    ir: &Ir,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    image: &[u8],
    exports: &[u32],
) -> Result<BTreeSet<u32>, String> {
    let told = Told::new(ir, part, blocks, image, exports);
    // The context a divide error's handler gets is no reader: natively it holds the callee's
    // flags too, and nothing looks at them.
    let options = facts::Options {
        fault_flags: false,
        ..RULE.1
    };
    let facts = told.analyze(ir, options, RULE.2).0;
    let (mut marks, read) = returned(&facts);
    if !read.is_empty() {
        return Err(read.join("\n"));
    }
    let direction = direction_writers(part, blocks);
    marks.extend(direction.iter().filter(|pc| facts.funcs.contains_key(pc)));
    Ok(marks)
}

/// The functions whose arithmetic flags a direct caller reads, and the flags read where
/// nothing defines them.
fn returned(facts: &Facts) -> (BTreeSet<u32>, Vec<String>) {
    // Code outside the regions reads nothing: Rust mode's functions drop the flags at every
    // call, and other images' code comes in through a pointer.
    let callers = facts::Callers {
        open: &|_| false,
        direct: &BTreeSet::new(),
        indirect: 0,
    };
    let need = facts::return_flags(facts, &callers).need;
    let reads = read_by_callers(facts);
    let needs = |pc: &u32| reads.get(pc).copied().unwrap_or(0);
    let mut undefined = Vec::new();
    for (pc, f) in &facts.funcs {
        for s in &f.sites {
            let open = s.target.is_none() || s.outside.is_some();
            if !open {
                continue;
            }
            // A way out that says nothing (`after[1]`) isn't a read. A call with no
            // continuation never comes back.
            let (bits, what) = match s.kind {
                SiteKind::Call if s.cont.is_some() => {
                    let bits = s.after[0] | s.after[2] & needs(pc);
                    (bits & facts::ARITH, "call")
                }
                SiteKind::Call => (0, ""),
                SiteKind::Jump => (needs(pc), "jump"),
            };
            if bits != 0 {
                undefined.push(format!(
                    "function {pc:#x}: the flags {bits:#x} are read after the {what} through a \
                     pointer or into Windows at {:#x}, where they are undefined",
                    s.at
                ));
            }
        }
    }
    let marked = need.iter().filter(|(_, n)| n.0 & facts::ARITH != 0);
    (marked.map(|(&pc, _)| pc).collect(), undefined)
}

/// Function -> the arithmetic flags some direct caller's code reads after it. The marks also
/// take what isn't followed (a chunk of a split function, a `ret` that goes elsewhere) as
/// read; that is no reason to refuse a program.
fn read_by_callers(facts: &Facts) -> BTreeMap<u32, u32> {
    let mut reads = BTreeMap::new();
    loop {
        let mut changed = false;
        let mut add = |t: u32, bits: u32| {
            let r: &mut u32 = reads.entry(t).or_default();
            changed |= bits & !*r != 0;
            *r |= bits;
            *r
        };
        for (&pc, f) in &facts.funcs {
            let own = add(pc, 0);
            for s in f.sites.iter().filter(|s| s.outside.is_none()) {
                let bits = match s.kind {
                    SiteKind::Call => s.after[0] | s.after[2] & own,
                    SiteKind::Jump => own,
                };
                if let Some(t) = s.target.and_then(|t| facts.func_of(t)) {
                    add(t, bits & facts::ARITH);
                }
            }
        }
        for &(a, b) in &facts.shared {
            let bits = add(b, 0);
            add(a, bits);
        }
        if !changed {
            return reads;
        }
    }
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
