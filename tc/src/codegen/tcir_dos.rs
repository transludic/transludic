//! A DOS module in IR mode is lowered whole or not at all (deusex-web issue 2852): its code has
//! no interpreter fallback, so what tc can't lower is an error of the translation, which names
//! every place at once: the instruction, its address and its function. (Code the program
//! rewrites at run time into bytes tc doesn't know is the one exception, at the sites smc.rs
//! finds: runtime smc_miss.rs.)

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iced_x86::Mnemonic;

use super::func::{self, Func};
use crate::{Block, front};

/// What keeps a module's functions from being lowered.
#[derive(Default)]
pub struct Refused {
    /// function, address, instruction, why
    places: BTreeSet<(u32, u32, String, &'static str)>,
    /// Reasons that are a whole function's: the functions.
    whole: BTreeMap<&'static str, BTreeSet<u32>>,
}

impl Refused {
    /// `f`, which `try_ir` refused for `why`: every instruction of it that would be.
    pub fn add(
        &mut self,
        f: &Func,
        blocks: &HashMap<u32, Block>,
        (why, at): (&'static str, Option<(u32, Mnemonic)>),
    ) {
        let Some((at, mnemonic)) = at else {
            self.whole.entry(why).or_default().insert(f.entry);
            return;
        };
        let code: Vec<(u32, Vec<iced_x86::Instruction>)> = f
            .blocks
            .iter()
            .filter_map(|b| {
                let is = blocks.get(b).and_then(func::instrs)?;
                Some((*b, is.iter().map(|i| i.iced).collect()))
            })
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            code.iter().map(|(b, v)| (*b, &v[..])).collect();
        let mut all: BTreeMap<u32, &'static str> = front::tcfn::blockers_dos(&refs)
            .into_iter()
            .map(|r| (r.at, r.why))
            .collect();
        let mut text: HashMap<u32, (Mnemonic, String)> = HashMap::new();
        for i in code.iter().flat_map(|(_, is)| is) {
            text.insert(i.ip32(), (i.mnemonic(), i.to_string()));
            let why = if super::tcir::vector_unsupported(i) {
                Some("mmx/sse")
            } else {
                super::tcir::untested(i, true)
            };
            if let Some(why) = why {
                all.entry(i.ip32()).or_insert(why);
            }
        }
        // A reason that is none of its instructions' own (another version of a rewritten one,
        // two blocks that differ at an address...).
        all.entry(at).or_insert(why);
        for (a, why) in all {
            let what = match text.get(&a) {
                Some((m, t)) if a != at || *m == mnemonic => t.clone(),
                _ => format!("{mnemonic:?}").to_lowercase(),
            };
            self.places.insert((f.entry, a, what, why));
        }
    }

    /// Real-mode 16-bit DOS counterpart of `add`: lists every instruction in `f` (segment `seg`)
    /// that `front_real` / `tcir_real` refuses.
    pub fn add_real(
        &mut self,
        f: &Func,
        seg: u16,
        blocks: &HashMap<u32, Block>,
        (why, at): (&'static str, Option<(u32, Mnemonic)>),
    ) {
        let Some((at, mnemonic)) = at else {
            self.whole.entry(why).or_default().insert(f.entry);
            return;
        };
        let lin = |i: &iced_x86::Instruction| ((seg as u32) << 4) + (i.ip16() as u32);
        let code: Vec<(u32, Vec<iced_x86::Instruction>)> = f
            .blocks
            .iter()
            .filter_map(|b| {
                let is = blocks.get(b).and_then(func::instrs)?;
                Some((*b, is.iter().map(|i| i.iced).collect()))
            })
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            code.iter().map(|(b, v)| (*b, &v[..])).collect();
        let mut all: BTreeMap<u32, &'static str> = front::tcfn::blockers_real(seg, &refs)
            .into_iter()
            .map(|r| (r.at, r.why))
            .collect();
        let mut text: HashMap<u32, (Mnemonic, String)> = HashMap::new();
        for i in code.iter().flat_map(|(_, is)| is) {
            let a = lin(i);
            text.insert(a, (i.mnemonic(), i.to_string()));
            let why = if super::tcir::vector_unsupported(i) {
                Some("mmx/sse")
            } else {
                super::tcir_real::untested(i)
            };
            if let Some(why) = why {
                all.entry(a).or_insert(why);
            }
        }
        all.entry(at).or_insert(why);
        for (a, why) in all {
            let what = match text.get(&a) {
                Some((m, t)) if a != at || *m == mnemonic => t.clone(),
                _ => format!("{mnemonic:?}").to_lowercase(),
            };
            self.places.insert((f.entry, a, what, why));
        }
    }

    /// The error, if anything was refused.
    pub fn error(&self) -> Option<String> {
        if self.places.is_empty() && self.whole.is_empty() {
            return None;
        }
        let mut out = String::from(
            "tc IR: this DOS module has code tc doesn't lower, and DOS code has no fallback:",
        );
        for (f, a, what, why) in &self.places {
            out += &format!("\n  {what} at {a:x} in function {f:x}: {why}");
        }
        for (why, fs) in &self.whole {
            let list: Vec<String> = fs.iter().map(|f| format!("{f:x}")).collect();
            out += &format!("\n  {why}: functions {}", list.join(" "));
        }
        Some(out)
    }
}
