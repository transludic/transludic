//! Collecting and reporting functions that tc IR mode refused to lower (F1 / R4 / R14): names
//! every place at once (instruction, address, function, and reason). With `--strict-ir` /
//! `TC_IR_STRICT=1`, any refusal turns into a translation error; without it, refused 32-bit
//! Windows and flat-DOS functions run in the interpreter instead of emitting a Rust body.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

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
    /// Record a whole-function reason keeping `entry` out of IR (e.g. `TC_HOOK`, `TC_IR_SKIP`,
    /// cold `TC_KEEP_FUNCS`, or not selected by a `TC_IR` list).
    pub fn add_whole(&mut self, entry: u32, why: &'static str) {
        self.whole.entry(why).or_default().insert(entry);
    }

    /// `f`, which `try_ir` refused for `why`: every instruction of it that would be, excluding
    /// addresses already handled as interpreter steps (`stepped`).
    pub fn add(
        &mut self,
        f: &Func,
        blocks: &HashMap<u32, Block>,
        (why, at): (&'static str, Option<(u32, Mnemonic)>),
        dos: bool,
        stepped: &HashSet<u32>,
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
        let mut all: BTreeMap<u32, &'static str> = if dos {
            front::tcfn::blockers_dos(&refs)
                .into_iter()
                .filter(|r| !stepped.contains(&r.at))
                .map(|r| (r.at, r.why))
                .collect()
        } else {
            BTreeMap::new()
        };
        let mut text: HashMap<u32, (Mnemonic, String)> = HashMap::new();
        for i in code.iter().flat_map(|(_, is)| is) {
            text.insert(i.ip32(), (i.mnemonic(), i.to_string()));
            if dos && !stepped.contains(&i.ip32()) {
                let why = if super::tcir::vector_unsupported(i) {
                    Some("mmx/sse")
                } else {
                    super::tcir::untested(i, true)
                };
                if let Some(why) = why {
                    all.entry(i.ip32()).or_insert(why);
                }
            }
        }
        // A reason that is none of its instructions' own (another version of a rewritten one,
        // two blocks that differ at an address, or `step inside a block` at `at`).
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
        let mut out = String::from("tc IR: refused functions (strict IR mode):");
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
