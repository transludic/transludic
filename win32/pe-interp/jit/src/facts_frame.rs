//! Words of a function's own frame and of its arguments that no pointer reaches (deusex-web issue
//! 3098, step 1 of the private frame): what a store through a pointer can't change, so that LLVM
//! may keep such a word in a register over one.
//!
//! **The rule.** A part of the stack (`LOCALS`: below the entry esp; `ARGS`: from it up) is hidden
//! in a function when no address in it goes anywhere: none stored, passed to a callee that may
//! read it, or computed with by an op the analysis doesn't follow (`LiveFacts::escaped`). A
//! program whose pointer reaches such a word all the same is out of its object's bounds and
//! doesn't count. An address at an unknown offset that goes somewhere (`&a[i]`) uncovers both
//! parts, and so does the address of the boundary itself, which a frame's top array has as its
//! end. A caller may have the address of what it passes: it built the object in the argument
//! area (`f(String("x"))`). It uncovers its callee's arguments, and those of the function a
//! callee jumps on to.
//!
//! **Which functions.** Not a chunk of a split function, nor one with a block that is entered by
//! dispatch only; not one that shares a block with another function (an activation of the other
//! may be resumed in this one's code, with another frame); not one that links an exception
//! handler, itself or by a helper (`__SEH_prolog`), and not one with an interpreter step. The
//! caller names more (tc: the callers of `setjmp`).
//!
//! **What is said of an access** (`Frame::accesses`): `Frame`, of a hidden word at a known offset;
//! `Other`, through a value that is no stack address: it misses every hidden word; `Any`, nothing
//! (a stack address at an unknown offset, an access across the boundary). The back end puts the
//! function's alias scope on the first and "not in that scope" on the second. The scope belongs
//! to one activation: a callee's own accesses, inlined or not, say nothing of its caller's frame,
//! and a call says nothing at all. The two parts share the scope: which one a word is in depends
//! on the activation, and a tail call LLVM turned into a loop has two of them in one body.

use super::*;

/// What an access touches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    /// A word at this offset from the entry esp, `Frame::hides` it or not.
    Slot(i32, i32),
    /// No stack address.
    Other,
    Any,
}

impl Touch {
    pub(super) fn of(addr: Av, size: Option<i32>) -> Touch {
        match (addr.frame(), size) {
            (Some(d), Some(n)) => Touch::Slot(d, n),
            _ if addr.stacky() => Touch::Any,
            _ => Touch::Other,
        }
    }

    /// The part of the stack it is in, when it is in one.
    fn zone(self) -> Option<u8> {
        match self {
            Touch::Slot(d, n) if d.checked_add(n)? <= 0 => Some(LOCALS),
            Touch::Slot(0.., _) => Some(ARGS),
            _ => None,
        }
    }
}

/// What the function itself does with its frame's addresses (`function`).
#[derive(Clone, Debug, Default)]
pub(super) struct Own {
    /// The parts it hides.
    pub hides: u8,
    /// The end of its accesses at known offsets to the arguments, from the entry esp.
    pub top: i32,
    /// Block address -> the state it is entered with (one that makes such an access).
    pub states: BTreeMap<u32, State>,
}

impl Own {
    /// `states`: every block's, in the region's order; `touch`: every block's accesses.
    pub(super) fn new(
        r: &Region,
        states: Vec<Option<State>>,
        touch: &[Vec<(V, V, Touch)>],
        lv: &LiveFacts,
    ) -> Own {
        let mut own = Own::default();
        if !lv.escaped_wild && !lv.escaped_at.contains(&0) {
            own.hides = (LOCALS | ARGS) & !lv.escaped;
        }
        let slots = || touch.iter().flatten().map(|t| t.2);
        for t in slots().filter(|t| t.zone() == Some(ARGS)) {
            if let Touch::Slot(d, n) = t {
                own.top = own.top.max(d.saturating_add(n));
            }
        }
        // Where two blocks have one address, what holds in both.
        for ((b, st), t) in r.blocks.iter().zip(states).zip(touch) {
            if let (Some(st), false) = (st, t.is_empty()) {
                match own.states.entry(b.pc) {
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(st);
                    }
                    std::collections::btree_map::Entry::Occupied(mut e) => {
                        e.get_mut().join(&st);
                    }
                }
            }
        }
        own
    }
}

/// A function's hidden words, for the back end.
#[derive(Clone, Debug)]
pub struct Frame {
    hides: u8,
    opt: Options,
    states: BTreeMap<u32, State>,
}

impl Frame {
    /// Whether an access of `t` is of a hidden word.
    pub fn hides(&self, t: Touch) -> bool {
        t.zone().is_some_and(|z| self.hides & z != 0)
    }

    /// Whether anything is hidden.
    pub fn any(&self) -> bool {
        self.hides != 0
    }

    /// esp's offset from the entry esp at the start of the block at `pc`.
    pub fn esp(&self, pc: u32) -> Option<i32> {
        self.states.get(&pc)?.regs[ESP].frame()
    }

    /// The accesses of block `bi` of `r`, by op with its address, in order. `r` is the function's region, or the
    /// back end's version of it: a block at an address gets there with the registers the block
    /// at that address had.
    pub fn accesses(&self, r: &Region, bi: usize) -> Vec<(V, V, Touch)> {
        let Some(st) = self.states.get(&r.blocks[bi].pc) else {
            return Vec::new();
        };
        // Within a block no callee's facts matter.
        let walk = Walk {
            r,
            opt: self.opt,
            callee: &|_| Callee::None,
            outside: &|_| None,
            pops: None,
        };
        walk.block(bi, st).touch
    }
}

/// What the callers outside the regions and the setjmp family say (`Facts::frames`).
pub struct Around<'a> {
    /// The function's address is somewhere: a call through a pointer may reach it.
    pub open: &'a dyn Fn(u32) -> bool,
    /// Code outside the regions, of the same program, may call it.
    pub unseen: &'a dyn Fn(u32) -> bool,
    /// Its frames are left alone.
    pub skip: &'a dyn Fn(u32) -> bool,
}

/// Where a caller's address in the area it passes starts, from the first argument: `i32::MAX`
/// when there is none.
fn handed(c: &FuncFacts, s: &Site) -> i32 {
    if c.counts.escapes == 0 {
        return i32::MAX;
    }
    let Some(esp) = s.esp.filter(|_| s.reached) else {
        return 0;
    };
    if c.counts.unreached != 0 || c.live.escaped_wild {
        return 0;
    }
    // A jump leaves the return address where it is.
    let base = esp.saturating_add(if s.kind == SiteKind::Jump { 4 } else { 0 });
    (c.live.escaped_at.range(base..).next()).map_or(i32::MAX, |d| d.saturating_sub(base))
}

impl Facts {
    /// The functions with hidden words. `opt`: the options these facts were found with.
    pub fn frames(&self, opt: Options, around: &Around) -> BTreeMap<u32, Frame> {
        // A helper that links or unlinks a handler for its caller: it leaves the caller's esp
        // or ebp elsewhere.
        let links = |pc: u32| {
            self.func_of(pc)
                .and_then(|pc| self.funcs.get(&pc))
                .is_some_and(|f| {
                    f.live.fs_stores != 0
                        && (f.sum.ret_stack & (1 << EBP) != 0
                            || !matches!(f.sum.cleanup, Cleanup::Known(0..) | Cleanup::NoReturn))
                })
        };
        // Per function, the least offset from its first argument that a caller may have the
        // address of; for a call through a pointer, by the bytes the callee takes off (None:
        // not known). A function hands on by a jump what it was handed.
        let mut direct: BTreeMap<u32, i32> = BTreeMap::new();
        let mut pointer: BTreeMap<Option<i32>, i32> = BTreeMap::new();
        let lower = |at: i32, to: &mut i32| std::mem::replace(to, at.min(*to)) > at;
        let of = |pc: u32, f: &FuncFacts, direct: &BTreeMap<_, i32>, pointer: &BTreeMap<_, i32>| {
            let by = |n| pointer.get(&n).copied().unwrap_or(i32::MAX);
            let any = match f.sum.cleanup {
                _ if (around.unseen)(pc) => 0,
                _ if !(around.open)(pc) => i32::MAX,
                Cleanup::Known(n) => by(Some(n)).min(by(None)),
                _ => pointer.values().copied().min().unwrap_or(i32::MAX),
            };
            direct.get(&pc).copied().unwrap_or(i32::MAX).min(any)
        };
        let mut again = true;
        while std::mem::take(&mut again) {
            for (&pc, f) in &self.funcs {
                for s in f.sites.iter().filter(|s| s.outside.is_none()) {
                    let mut at = handed(f, s);
                    if s.kind == SiteKind::Jump {
                        let got = of(pc, f, &direct, &pointer);
                        if got != i32::MAX {
                            at = at.min(got.saturating_sub(s.esp.unwrap_or(got)).max(0));
                        }
                    }
                    if at == i32::MAX {
                        continue;
                    }
                    let Some(t) = s.target else {
                        let n = match s.popped {
                            Popped::Proved(n) => Some(n),
                            _ => None,
                        };
                        // An object past what the callee takes is a local.
                        if n.is_none_or(|n| n <= 0 || at < n) {
                            again |= lower(at, pointer.entry(n).or_insert(i32::MAX));
                        }
                        continue;
                    };
                    if let Some(g) = self.func_of(t).filter(|g| self.funcs.contains_key(g)) {
                        again |= lower(at, direct.entry(g).or_insert(i32::MAX));
                    }
                }
            }
        }
        let shares: BTreeSet<u32> = self.shared.iter().map(|p| p.0).collect();
        (self.funcs.iter())
            .filter(|&(&pc, f)| {
                !f.own.states.is_empty()
                    && f.live.fs_stores == 0
                    && !shares.contains(&pc)
                    && !(around.skip)(pc)
                    && !f.sites.iter().filter_map(|s| s.target).any(links)
            })
            .map(|(&pc, f)| {
                let mut hides = f.own.hides;
                // The first argument is four above the entry esp.
                if of(pc, f, &direct, &pointer) < f.own.top.saturating_sub(4) {
                    hides &= !ARGS;
                }
                let states = f.own.states.clone();
                (pc, Frame { hides, opt, states })
            })
            .collect()
    }
}
