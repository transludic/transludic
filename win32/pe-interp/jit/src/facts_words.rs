//! The words of the vector registers (facts_lanes.rs) that the runtime CPU must have where a
//! function hands over, one entry per place, for the back end: which of its own values it
//! stores there, and which it takes back after a call (deusex-web issue 3097).
//!
//! A place is known by its guest address, so what the back end does to a region's blocks
//! (copies of loops, a leaf in its caller) changes nothing. Ops that share one are joined. A
//! place that isn't here hands everything over, both ways.

use super::lanes::{EVERY, Lanes, XMM};
use std::collections::BTreeMap;

/// What a call hands over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hand {
    /// The words the CPU must have before it: what the callee reads, and what is read after it
    /// and the callee changes on some of its paths only.
    pub before: Lanes,
    /// More words that are read after it. The function keeps them itself, so the CPU needs
    /// them only where the call doesn't come back to it (refused, or left another way).
    pub rest: Lanes,
    /// The words the CPU may have new values of after it.
    pub changed: Lanes,
}

/// Everything, both ways.
pub const ALL: Hand = Hand {
    before: EVERY,
    rest: 0,
    changed: EVERY,
};

/// A callee, by the words: what it reads, may change, and always writes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Callee {
    pub reads: Lanes,
    pub may: Lanes,
    pub must: Lanes,
}

/// Each xmm register's first word: a float or a double in the register uses it. The others hold
/// what some instruction left there more often than a value.
const FIRST: Lanes = XMM & 0x1111_1111;

impl Hand {
    /// A call, `after` read after it; `here`: this region goes on after it. A callee behind a
    /// `pointer` reads and changes nothing. But if a float is read after it, it is one that
    /// returns it in a register (the math functions of the later C runtimes), and may take one
    /// in a register too.
    pub(super) fn call(c: Callee, after: Lanes, here: bool, pointer: bool) -> Hand {
        if pointer && after & FIRST != 0 {
            return ALL;
        }
        let kept = if here { after & !c.may } else { 0 };
        let before = c.reads | after & !c.must & !kept;
        Hand {
            before,
            rest: kept & !before,
            changed: c.may,
        }
    }

    fn join(&mut self, h: Hand) {
        self.before |= h.before;
        self.changed |= h.changed;
        self.rest = (self.rest | h.rest) & !self.before;
    }
}

/// The places of a region.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    /// By the call's address.
    calls: BTreeMap<u32, Hand>,
    /// By the instruction's address and the constant target.
    outs: BTreeMap<(u32, Option<u32>), Lanes>,
}

impl Words {
    pub(super) fn add_call(&mut self, at: u32, h: Hand) {
        self.calls.entry(at).or_default().join(h);
    }

    pub(super) fn add_out(&mut self, at: u32, target: Option<u32>, before: Lanes) {
        *self.outs.entry((at, target)).or_default() |= before;
    }

    /// What the call at `at` hands over.
    pub fn call(&self, at: u32) -> Hand {
        self.calls.get(&at).copied().unwrap_or(ALL)
    }

    /// The words the CPU must have where the instruction at `at` leaves the function: by an exit
    /// to `target` (None: not a constant), or for a divide error's handler (None).
    pub fn out(&self, at: u32, target: Option<u32>) -> Lanes {
        self.outs.get(&(at, target)).copied().unwrap_or(EVERY)
    }
}
