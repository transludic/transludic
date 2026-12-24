//! The words of a function's own frame, for LLVM (facts_frame.rs finds them; deusex-web issue
//! 3098). Every guest access is off one base, `%mem`, so without this a store through any
//! pointer counts as one to every local and argument, and each is loaded again after it.
//!
//! - **Against the rest of memory** each function has an alias scope: an access to a hidden word
//!   is in it (`!alias.scope`), one through a value that is no stack address isn't
//!   (`!noalias`). The scope is of one activation. LLVM's inliner gives each copy of a body
//!   its own scopes, so a callee's accesses say nothing of its caller's frame: a callee whose
//!   own frame escapes may read its arguments, the caller's pushed words, through a pointer.
//!   That is also why this is no type in the TBAA tree, which all functions share. Calls and
//!   whatever else touches guest memory have neither mark. A scope a loop leaves and enters
//!   again would need `llvm.experimental.noalias.scope.decl`; the function's holds throughout.
//! - **Against each other** by their addresses: `[ebp-8]` and `[esp+4]` are two unrelated sums
//!   to LLVM, and `zext(r - 4)` is no known distance from `zext(r) - 32`, since the first may
//!   wrap. So a word at a known offset is always addressed off the function's `%esp` with the
//!   constant outside the 32-bit sum (`Addresses::Flat`). Behind a call that would keep `%esp`
//!   over it, so there it is off the esp the block starts with: words of such a block are told
//!   apart, and those of two blocks with a call between them needn't be.

use super::*;
use crate::facts::frame::{Frame, Touch};
use std::collections::{BTreeMap, BTreeSet};

/// The first number LLVM's own names for the nodes don't reach; a function's scope has its pc.
const FIRST: u32 = 64;

/// A function's frame, as one body of it sees it.
pub(super) struct Words<'a> {
    of: &'a Frame,
    pc: u32,
    /// The esp the function was entered with is `%esp`, in these blocks.
    entry: Vec<bool>,
}

/// The accesses of one block, by op.
#[derive(Default)]
pub(super) struct Tags {
    marks: BTreeMap<usize, String>,
    /// The base and the distance from it.
    slots: BTreeMap<usize, (V, i32)>,
    base: String,
}

impl<'a> Words<'a> {
    pub(super) fn new(of: &'a Frame, r: &Region, middle: bool) -> Words<'a> {
        // Everything a call may come before.
        let mut entry = vec![!middle; r.blocks.len()];
        let mut todo: Vec<B> = (r.blocks.iter())
            .filter_map(|b| match b.ops.last() {
                Some(Op::Call(c)) => c.cont,
                _ => None,
            })
            .collect();
        while let Some(b) = todo.pop() {
            if std::mem::replace(&mut entry[b as usize], false) {
                todo.extend(r.blocks[b as usize].ops.iter().flat_map(next));
            }
        }
        Words {
            of,
            pc: r.pc,
            entry,
        }
    }

    pub(super) fn tags(&self, r: &Region, bi: usize) -> Tags {
        let mut t = Tags::default();
        let below = if self.entry[bi] {
            t.base = "%esp".into();
            Some(0)
        } else {
            t.base = format!("%b{bi}_p{P_ESP}");
            self.of.esp(r.blocks[bi].pc)
        };
        for (v, addr, touch) in self.of.accesses(r, bi) {
            let v = v as usize;
            if let (Touch::Slot(d, _), Some(e)) = (touch, below) {
                t.slots.insert(v, (addr, d.wrapping_sub(e)));
            }
            let mark = match touch {
                _ if !self.of.any() || self.pc < FIRST => continue,
                _ if self.of.hides(touch) => "alias.scope",
                Touch::Other => "noalias",
                _ => continue,
            };
            t.marks.insert(v, format!(", !{mark} !{{!{}}}", self.pc));
        }
        t
    }
}

impl Tags {
    /// What the access at op `v` says besides its type.
    pub(super) fn of(&self, v: usize) -> String {
        self.marks.get(&v).cloned().unwrap_or_default()
    }

    /// Where the address `addr` of the access at op `v` is, if that is a word of the frame.
    pub(super) fn slot(&self, v: usize, addr: V) -> Option<(&str, i32)> {
        let &(a, d) = self.slots.get(&v)?;
        (a == addr).then_some((self.base.as_str(), d))
    }
}

/// The blocks an op goes on to in the region.
fn next(op: &Op) -> Vec<B> {
    match op {
        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => vec![e.to],
        Op::Call(c) => c.cont.into_iter().collect(),
        _ => vec![],
    }
}

/// The definitions of the scopes `text` names.
pub(super) fn scopes(text: &str) -> String {
    let used: BTreeSet<u32> = ["!alias.scope !{!", "!noalias !{!"]
        .iter()
        .flat_map(|m| text.split(m).skip(1))
        .filter_map(|t| t.split_once('}')?.0.parse().ok())
        .filter(|&n| n >= FIRST)
        .collect();
    let mut s = String::new();
    if !used.is_empty() {
        s += "!28 = distinct !{!28}\n";
    }
    for n in used {
        let _ = writeln!(s, "!{n} = distinct !{{!{n}, !28}}");
    }
    s
}
