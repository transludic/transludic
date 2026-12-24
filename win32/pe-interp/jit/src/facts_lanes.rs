//! The 32-bit words of the vector registers across calls (deusex-web issue 3097): which ones a
//! function reads before it writes them, which ones its callers read after it returned, and from
//! those what has to move between the runtime CPU and a function's own values at its entry, its
//! calls and its returns. Like the flags facts (facts.rs) they are shown over the regions, not
//! taken from a calling convention: link-time code generation may hand floats over in any xmm
//! register.
//!
//! **A word** (`Lanes`: one bit each) is register `r`'s dword `l` at bit `4 * r + l`: xmm0-7 are
//! registers 0-7, mm0-7 are 8-15 with two words each (as `ir::xmm_off`).
//!
//! **A read** is one something comes of: a word copied into a value or a register nobody reads
//! isn't read.
//!
//! **Through pointers nothing goes in or out**, as with the flags: a callee reached through a
//! pointer, and a Windows function, is taken to read no word and to change none; what the caller
//! holds it keeps. Where a program would need more is named: a function whose address is
//! somewhere, called by nobody directly, that reads a word it is entered with (`unfed`), and a
//! call through a pointer whose continuation reads a word (`Site::lost`).
//! Code that wasn't lowered reads and writes every word, whether it calls or is called; so does
//! what follows a jump whose target isn't known, and an instruction left to the interpreter
//! (`EXIT_GAP`).
//!
//! **Ways out that say nothing** (a trap, a guard, a divide error's handler, a call that returns
//! elsewhere) aren't reads. The code may go on where it was, though: the cold path has to store
//! the words read from there on that the function changed and hasn't stored (`Func::words`).
//!
//! **The moves.** At every way out the runtime CPU has each word somebody still reads there. So
//! a function
//! - loads `Func::enter` at its primary entry, and `Func::blocks[b] & Func::own` where dispatch
//!   enters it at block `b`;
//! - stores `Site::store` before a call, a jump out or a `ret`, and loads `Site::load` after a
//!   call's normal return; its other values stay as they are over the call.
//!
//! `Site::store` has only words the function may have changed since they were last loaded or
//! stored.
//!
//! The chunks of a split function are one function here: a jump to a sibling chunk goes on at its
//! block, and each chunk's `Func` has the whole function's `reads`, `may`, `must` and `need`.

use super::words::{Callee, Hand, Words};
use super::{Callers, Facts, Outside, Walk, components, inputs};
use crate::ir::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Words of the vector registers, one bit each.
pub type Lanes = u64;
/// xmm0-7.
pub const XMM: Lanes = 0xffff_ffff;
/// mm0-7.
pub const MM: Lanes = 0x3333_3333 << 32;
pub const EVERY: Lanes = XMM | MM;

/// The word at a state struct offset.
pub(crate) fn lane(off: u32) -> Lanes {
    match off {
        S_XMM..S_MM => 1 << ((off - S_XMM) / 4),
        o if (S_MM..S_MM + 64).contains(&o) => 1 << (32 + (o - S_MM) / 8 * 4 + (o - S_MM) % 8 / 4),
        _ => 0,
    }
}

/// An xmm register's low or high double.
pub(crate) fn double(r: u32, high: bool) -> Lanes {
    3 << (4 * r + 2 * high as u32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Call,
    Jump,
    Return,
}

/// A call, a jump out of the region, or a `ret`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    /// The guest instruction, and the region's block it is in.
    pub at: u32,
    pub block: B,
    pub kind: Kind,
    /// A direct call's or jump's.
    pub target: Option<u32>,
    /// A call: the words read after it before they are written, by the function or by who runs
    /// after it. A jump, a `ret`: by who runs after the function returned.
    pub after: Lanes,
    /// The words to store before it, and to load after a call.
    pub store: Lanes,
    pub load: Lanes,
    /// A call through a pointer or of a Windows function: `after`. The callee isn't taken to
    /// have returned anything in them, and native code can't have kept a value there either,
    /// unless the program has a convention of its own with that callee.
    pub lost: Lanes,
}

#[derive(Clone, Debug, Default)]
pub struct Func {
    /// The words the function reads, itself or in its callees, before it writes them, where
    /// something comes of it: a copy into a word nobody reads doesn't count. With them, those
    /// of `need` that some path returns with as they were.
    pub reads: Lanes,
    /// The words it may change, and those it writes on every path to a normal return.
    pub may: Lanes,
    pub must: Lanes,
    /// The words of `may` something may read after a normal return of it before writing them.
    pub need: Lanes,
    /// The words this region's own code reads or writes.
    pub own: Lanes,
    /// The words to load at the primary entry.
    pub enter: Lanes,
    /// Per block of the region: the words read from there on before they are written.
    pub blocks: Vec<Lanes>,
    pub sites: Vec<Site>,
    /// What each place hands over, the ways out that say nothing included.
    pub words: Words,
}

/// Where control goes at an op, for the words.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// To a block of the same region, by its number in `Module::nodes`.
    Block(usize),
    /// To a block of the same function, out of the region: dispatch enters it there.
    Enter(usize),
    /// To the function's caller.
    Return,
    /// A call of, or a jump to, a function (its number).
    Func(usize),
    /// Through a pointer, or to a Windows function: it reads and changes nothing.
    Nothing,
    /// To code nothing is known of.
    Anything,
    /// A way out that says nothing.
    Side,
}

struct Go {
    op: usize,
    way: Way,
    /// A call: where it goes on. None: not a call.
    cont: Option<Way>,
    at: u32,
    target: Option<u32>,
}

/// A block.
struct Node<'a> {
    ops: &'a [Op],
    goes: Vec<Go>,
    /// The words its ops name; with none only `goes` matter.
    own: Lanes,
    /// Its region's first node.
    first: usize,
}

/// A function: a region, or a split function's chunks.
#[derive(Clone, Default)]
struct Whole {
    entry: usize,
    nodes: Vec<usize>,
    reads: Lanes,
    may: Lanes,
    must: Lanes,
    need: Lanes,
}

struct Module<'a> {
    nodes: Vec<Node<'a>>,
    funcs: Vec<Whole>,
}

/// What an op reads and writes in place (`LoadState` and `StoreState` apart).
fn in_place(op: &Op) -> (Lanes, Lanes) {
    let from = |s: &SdSrc, high| match *s {
        SdSrc::Xmm(k) => double(k, high),
        _ => 0,
    };
    match op {
        Op::Sd(x) => match x {
            Sd::Arith(o, d, s) | Sd::ArithHi(o, d, s) => {
                let high = matches!(x, Sd::ArithHi(..));
                let to = double(*d, high);
                let both = !matches!(o, SdOp::Mov | SdOp::Sqrt);
                (from(s, high) | if both { to } else { 0 }, to)
            }
            Sd::Cmp(d, s) => (double(*d, false) | from(s, false), 0),
            Sd::ToI32(s, _) | Sd::ToF32(s) => (from(s, false), 0),
        },
        // The state images: the mm registers with the x87 stack, or all of them.
        Op::FpuImage(k, _) => match k {
            FpuImage::Save(_) => (MM, 0),
            FpuImage::Rstor(_) => (0, MM),
            FpuImage::FxSave => (EVERY, 0),
            FpuImage::FxRstor => (0, EVERY),
            _ => (0, 0),
        },
        // The JIT's: the host runs an instruction or a builtin on the state.
        Op::Fallback { .. } | Op::Ext { .. } => (EVERY, EVERY),
        Op::Dos { state: Some(_), .. } => (EVERY, EVERY),
        _ => (0, 0),
    }
}

/// The words an op writes.
fn writes(op: &Op) -> Lanes {
    match op {
        Op::StoreState(off, _) => lane(*off),
        _ => in_place(op).1,
    }
}

/// The words an op reads, whether or not anything comes of it.
fn reads_state(op: &Op) -> Lanes {
    match op {
        Op::LoadState(off) => lane(*off),
        _ => in_place(op).0,
    }
}

/// The words an op names.
fn names(op: &Op) -> Lanes {
    let (r, w) = in_place(op);
    match op {
        Op::LoadState(off) | Op::StoreState(off, _) => lane(*off),
        _ => r | w,
    }
}

/// The exit goes to a word that it takes off the stack, as a `ret` does and a jump through a
/// pointer doesn't.
fn pops(x: &Exit, ops: &[Op]) -> bool {
    // A value without the constants added to it, and their sum.
    let base = |mut v: V| {
        let mut sum = 0u32;
        while let Some(Op::Bin(Bin::Add, a, b)) = ops.get(v as usize)
            && let Some(Op::Const(k)) = ops.get(*b as usize)
        {
            (v, sum) = (*a, sum.wrapping_add(*k));
        }
        (v, sum)
    };
    let Some(Op::Load { size: 4, addr, .. }) = ops.get(x.pc as usize) else {
        return false;
    };
    let ((from, k), (esp, n)) = (base(*addr), base(x.state[P_ESP as usize]));
    from == esp && (4..=4 + 0xffff).contains(&n.wrapping_sub(k))
}

/// An op that does nothing but make its value.
fn pure(op: &Op) -> bool {
    matches!(
        op,
        Op::Param(_)
            | Op::Const(_)
            | Op::LoadState(_)
            | Op::Bin(..)
            | Op::InRanges(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::F32ToI32(_)
            | Op::F32ToI32Near(_)
            | Op::I32ToF32(_)
            | Op::F32Sqrt(_)
            | Op::RtF32(..)
            | Op::Select(..)
            | Op::Div { .. }
            | Op::Load { .. }
            | Op::Load64(_)
            | Op::Load128(_)
            | Op::Packed { .. }
            | Op::PackedLane { .. }
            | Op::FCmp64(..)
            | Op::LoadSlot(_)
            | Op::Sd(Sd::Cmp(..) | Sd::ToI32(..) | Sd::ToF32(_))
    )
}

/// The values an op's result comes from. An xor or a difference of a register with itself comes
/// from nothing.
fn sources(ops: &[Op], op: &Op, mut f: impl FnMut(V)) {
    let same = |x: V, y: V| {
        let (from, to) = (x.min(y) as usize, x.max(y) as usize);
        x == y
            || matches!((ops.get(from), ops.get(to)),
                (Some(Op::LoadState(p)), Some(Op::LoadState(q)))
                    if p == q && ops[from..to].iter().all(|o| writes(o) & lane(*p) == 0))
    };
    let nothing = match op {
        Op::Packed { op, wide, a, b } => {
            use Packed::*;
            let n = if *wide { 4 } else { 2 };
            matches!(
                op,
                Xor | AndN | SubB | SubW | SubD | SubQ | EqB | EqW | EqD | GtB | GtW | GtD
            ) && (0..n).all(|i| same(a[i], b[i]))
        }
        Op::Bin(Bin::Xor | Bin::Sub, x, y) => same(*x, *y),
        _ => false,
    };
    if nothing {
        return;
    }
    if let Op::Packed { op, wide, a, b } = op {
        // These read `b` alone.
        let one =
            op.is_mask() || matches!(op, Packed::SqrtPs | Packed::CvtPs2Dq(_) | Packed::CvtDq2Ps);
        let n = if *wide { 4 } else { 2 };
        b[..n].iter().for_each(|&v| f(v));
        if !one {
            a[..n].iter().for_each(|&v| f(v));
        }
        return;
    }
    inputs(op, |v, _| f(v))
}

impl Module<'_> {
    /// The words read from a way out on: `live` per node, `ret` by the function's callers.
    fn before(&self, way: Way, ret: Lanes, live: &[Lanes]) -> Lanes {
        match way {
            Way::Block(n) | Way::Enter(n) => live[n],
            Way::Return | Way::Nothing => ret,
            Way::Func(f) => self.funcs[f].reads | ret & !self.funcs[f].must,
            Way::Anything => EVERY,
            Way::Side => 0,
        }
    }

    /// The words read from the start of node `n` on; `seen` gets those read after each call, and
    /// at a way out that says nothing those read if the code goes on with its instruction.
    fn back(
        &self,
        n: usize,
        ret: Lanes,
        live: &[Lanes],
        seen: &mut dyn FnMut(&Go, Lanes),
    ) -> Lanes {
        let node = &self.nodes[n];
        let mut now = 0;
        let mut go = |g: &Go, now: &mut Lanes| match g.cont {
            Some(cont) => {
                let after = self.before(cont, ret, live);
                seen(g, after);
                *now = self.before(g.way, after, live);
            }
            None => {
                if g.way == Way::Side {
                    // The instruction's own reads can be ahead of the exit.
                    let ops = &node.ops[..g.op];
                    let read = ops.iter().fold(0, |m, op| m | reads_state(op));
                    let ends = matches!(node.ops[g.op], Op::Br(_));
                    seen(g, if ends { EVERY } else { *now | read });
                }
                *now |= self.before(g.way, ret, live);
            }
        };
        if node.own == 0 {
            node.goes.iter().rev().for_each(|g| go(g, &mut now));
            return now;
        }
        let mut goes = node.goes.iter().rev().peekable();
        let mut used = vec![false; node.ops.len()];
        for (i, op) in node.ops.iter().enumerate().rev() {
            if let Some(g) = goes.next_if(|g| g.op == i) {
                go(g, &mut now);
            }
            let (reads, written) = in_place(op);
            let counts = match op {
                Op::StoreState(off, _) if lane(*off) != 0 => now & lane(*off) != 0,
                // Changes its register and nothing else.
                Op::Sd(Sd::Arith(..) | Sd::ArithHi(..)) => now & written != 0,
                _ => used[i] || !pure(op),
            };
            now &= !writes(op);
            if !counts {
                continue;
            }
            now |= reads;
            if let Op::LoadState(off) = op {
                now |= lane(*off);
            }
            sources(node.ops, op, |v| {
                if let Some(u) = used.get_mut(v as usize) {
                    *u = true;
                }
            });
        }
        now
    }

    /// The words read from the start of each of `f`'s nodes on, into `live`.
    fn solve(&self, f: usize, ret: Lanes, live: &mut [Lanes]) {
        let nodes = &self.funcs[f].nodes;
        nodes.iter().for_each(|&n| live[n] = 0);
        loop {
            let mut changed = false;
            for &n in nodes.iter().rev() {
                let now = self.back(n, ret, live, &mut |_, _| ());
                changed |= now != live[n];
                live[n] = now;
            }
            if !changed {
                return;
            }
        }
    }

    /// The words node `n` writes on every way to each of its ways out, from `now` at its start.
    fn written(&self, n: usize, mut now: Lanes, out: &mut dyn FnMut(&Go, Lanes)) {
        let (node, mut from) = (&self.nodes[n], 0);
        for g in &node.goes {
            if node.own != 0 {
                now |= node.ops[from..g.op].iter().fold(0, |m, op| m | writes(op));
                from = g.op;
            }
            if let Way::Func(c) = g.way {
                match g.cont {
                    Some(_) => now |= self.funcs[c].must,
                    None => {
                        out(g, now | self.funcs[c].must);
                        continue;
                    }
                }
            }
            out(g, now);
        }
    }

    /// `may` and `must` of `f`, with its callees' as they stand.
    fn writes_of(&self, f: usize) -> (Lanes, Lanes) {
        let nodes = &self.funcs[f].nodes;
        let mut may = 0;
        for &n in nodes {
            let node = &self.nodes[n];
            if node.own != 0 {
                may |= node.ops.iter().fold(0, |m, op| m | writes(op));
            }
            for g in &node.goes {
                may |= match g.way {
                    Way::Func(c) => self.funcs[c].may,
                    Way::Anything => EVERY,
                    _ => 0,
                };
                if g.cont == Some(Way::Anything) {
                    may = EVERY;
                }
            }
        }
        // Written on every path so far. A block no way leads to (a handler's, a table's that
        // wasn't found) starts with nothing.
        let mut have: HashMap<usize, Lanes> = HashMap::new();
        let mut must = EVERY;
        for start in std::iter::once(self.funcs[f].entry).chain(nodes.iter().copied()) {
            if have.contains_key(&start) {
                continue;
            }
            have.insert(start, 0);
            let mut work = BTreeSet::from([start]);
            while let Some(n) = work.pop_first() {
                self.written(n, have[&n], &mut |g, now| match g.cont.unwrap_or(g.way) {
                    Way::Block(t) | Way::Enter(t) => {
                        let new = have.get(&t).map_or(now, |h| h & now);
                        if have.insert(t, new) != Some(new) {
                            work.insert(t);
                        }
                    }
                    Way::Side => {}
                    _ => must &= now,
                });
            }
        }
        (may, must)
    }

    /// The sites of `f`, per node, `live` solved with `need`.
    fn sites(&self, f: usize, live: &[Lanes], sites: &mut [Vec<Site>], words: &mut [Words]) {
        let Whole { nodes, need, .. } = &self.funcs[f];
        let mut after: HashMap<(usize, usize), Lanes> = HashMap::new();
        // The words changed since they were loaded or stored, per node. An entry starts with
        // none, so ways that come in by dispatch add nothing.
        let mut held: HashMap<usize, Lanes> = HashMap::new();
        let mut work: BTreeSet<usize> = nodes.iter().copied().collect();
        for &n in nodes {
            self.back(n, *need, live, &mut |g, a| {
                after.insert((n, g.op), a);
            });
        }
        while let Some(n) = work.pop_first() {
            let node = &self.nodes[n];
            let mut now = held.get(&n).copied().unwrap_or(0);
            let (mut from, mut found) = (0, Vec::new());
            let near = |w: Way| match w {
                Way::Block(t) => Some(t),
                _ => None,
            };
            for g in &node.goes {
                if node.own != 0 {
                    now |= node.ops[from..g.op].iter().fold(0, |m, op| m | writes(op));
                    from = g.op;
                }
                let a = after.get(&(n, g.op)).copied().unwrap_or(*need);
                let (reads, may, must) = match g.way {
                    Way::Func(c) => {
                        let c = &self.funcs[c];
                        (c.reads, c.may, c.must)
                    }
                    Way::Anything => (EVERY, EVERY, 0),
                    _ => (0, 0, 0),
                };
                let (mut kind, mut load) = (Kind::Jump, 0);
                let mut store;
                let to = match g.cont {
                    Some(cont) => {
                        kind = Kind::Call;
                        store = now & (reads | a & may & !must);
                        match near(cont) {
                            Some(_) => load = a & may,
                            // It goes on in another region.
                            None => store = now & (reads | a & !must),
                        }
                        now &= a & !store & !load;
                        let callee = Callee { reads, may, must };
                        let pointer = g.way == Way::Nothing;
                        let hand = Hand::call(callee, a, near(cont).is_some(), pointer);
                        words[node.first].add_call(g.at, hand);
                        near(cont)
                    }
                    None => {
                        let before = match g.way {
                            Way::Side | Way::Return => a,
                            Way::Block(t) | Way::Enter(t) => live[t],
                            _ => reads | a & !must,
                        };
                        if near(g.way).is_none() {
                            words[node.first].add_out(g.at, g.target, before);
                        }
                        if g.way == Way::Side {
                            continue;
                        }
                        if g.way == Way::Return {
                            kind = Kind::Return;
                        }
                        store = now & before;
                        near(g.way)
                    }
                };
                if let Some(t) = to {
                    let h = held.entry(t).or_insert(0);
                    let new = *h | now & live[t];
                    if new != *h {
                        *h = new;
                        work.insert(t);
                    }
                    if g.cont.is_none() {
                        continue;
                    }
                }
                let pointer = g.cont.is_some() && g.way == Way::Nothing;
                found.push(Site {
                    at: g.at,
                    block: (n - node.first) as B,
                    kind,
                    target: g.target,
                    after: a,
                    store,
                    load,
                    lost: if pointer { a } else { 0 },
                });
            }
            sites[n] = found;
        }
    }
}

/// The words of a module's regions, per region. `facts`: theirs, made with the same `outside`;
/// `callers`: as for `return_flags` (what continuations outside the regions read after a call
/// through a pointer isn't used: nothing comes back through one).
pub fn analyze(
    regions: &[&Region],
    facts: &Facts,
    outside: Outside,
    callers: &Callers,
) -> BTreeMap<u32, Func> {
    let mut order: BTreeMap<u32, &Region> = BTreeMap::new();
    for r in regions {
        order.entry(r.pc).or_insert(r);
    }
    // The function a region belongs to; None: a chunk whose first chunk isn't here.
    let whole = |r: &Region| match r.split {
        true => (callers.whole)(r.pc).filter(|w| order.contains_key(w)),
        false => Some(r.pc),
    };
    // Jumps through a pointer at the entry esp: tail calls.
    let tails: BTreeSet<u32> = (facts.funcs.values().flat_map(|f| &f.sites))
        .filter(|s| s.kind == super::SiteKind::Jump && s.target.is_none() && s.esp == Some(0))
        .map(|s| s.at)
        .collect();
    let mut number: HashMap<u32, usize> = HashMap::new();
    let mut funcs: Vec<Whole> = Vec::new();
    // Per region: its function and its first node. Per function: its blocks' nodes.
    let mut base: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    let mut within: HashMap<(usize, u32), usize> = HashMap::new();
    let mut nodes = 0;
    for (&pc, r) in &order {
        let key = whole(r);
        let f = *number.entry(key.unwrap_or(pc)).or_insert_with(|| {
            funcs.push(Whole {
                need: if key.is_none() { EVERY } else { 0 },
                must: EVERY,
                ..Whole::default()
            });
            funcs.len() - 1
        });
        base.insert(pc, (f, nodes));
        for (bi, b) in r.blocks.iter().enumerate() {
            funcs[f].nodes.push(nodes + bi);
            within.entry((f, b.pc)).or_insert(nodes + bi);
        }
        // Block 0 is the entry.
        if key.unwrap_or(pc) == pc {
            funcs[f].entry = nodes;
        }
        nodes += r.blocks.len();
    }
    let entry_of = |t: u32| number.get(&t).copied();
    let mut m = Module {
        nodes: Vec::with_capacity(nodes),
        funcs,
    };
    for (pc, r) in &order {
        let (f, first) = base[pc];
        for b in &r.blocks {
            let konst = |v: V| match b.ops.get(v as usize) {
                Some(Op::Const(c)) => Some(*c),
                _ => None,
            };
            // Code of a function's own, another function's entry, or nothing known.
            let code = |t: u32| match (within.get(&(f, t)), entry_of(t)) {
                (Some(&n), _) if r.split || Some(f) != entry_of(t) => Way::Enter(n),
                (_, Some(c)) => Way::Func(c),
                _ => Way::Anything,
            };
            let out = |x: &Exit| match (x.kind, konst(x.pc)) {
                // The jump to a sibling chunk (front.rs `Formed::with_siblings`, `with_chunks`).
                (EXIT_RET | EXIT_CHUNK, Some(t)) if r.split => code(t),
                // A jump through a pointer leaves a chunk like that too: to a sibling chunk (a
                // table's arm in it), if not out of the function.
                (EXIT_RET, _) if r.split && !pops(x, &b.ops) => Way::Anything,
                (EXIT_RET, _) => Way::Return,
                (EXIT_JUMP | EXIT_NEXT, Some(t)) => match code(t) {
                    Way::Anything if outside(x.at).is_some() => Way::Nothing,
                    w => w,
                },
                (EXIT_JUMP | EXIT_NEXT, None) => {
                    if Walk::table_default(&b.ops, x.pc) {
                        Way::Side
                    } else if outside(x.at).is_some() || tails.contains(&x.at) {
                        Way::Nothing
                    } else {
                        Way::Anything
                    }
                }
                (EXIT_TRAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY, _) => Way::Side,
                _ => Way::Anything,
            };
            let mut goes = Vec::new();
            for (op, o) in b.ops.iter().enumerate() {
                let (way, cont, at, target) = match o {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => {
                        (Way::Block(first + e.to as usize), None, 0, None)
                    }
                    Op::BrIf(_, Target::Out(x)) | Op::Br(Target::Out(x)) => {
                        (out(x), None, x.at, konst(x.pc))
                    }
                    Op::Call(c) => {
                        let target = konst(c.exit.pc);
                        let way = match target.map(entry_of) {
                            Some(Some(f)) => Way::Func(f),
                            Some(None) if outside(c.exit.at).is_none() => Way::Anything,
                            _ => Way::Nothing,
                        };
                        let cont = match (c.cont, within.get(&(f, c.exit.next))) {
                            (Some(b), _) => Way::Block(first + b as usize),
                            (None, Some(&n)) => Way::Enter(n),
                            (None, None) => Way::Anything,
                        };
                        (way, Some(cont), c.exit.at, target)
                    }
                    Op::DivError { at, .. } => (Way::Side, None, *at, None),
                    _ => continue,
                };
                goes.push(Go {
                    op,
                    way,
                    cont,
                    at,
                    target,
                });
            }
            m.nodes.push(Node {
                ops: &b.ops,
                goes,
                own: b.ops.iter().fold(0, |m, op| m | names(op)),
                first,
            });
        }
    }
    // What a function reads, may change and always writes, callees first: the smallest solution
    // over cycles, from "nothing" and (what it always writes) "everything".
    let calls: Vec<Vec<usize>> = (m.funcs.iter())
        .map(|f| {
            let to: BTreeSet<usize> = (f.nodes.iter().flat_map(|&n| &m.nodes[n].goes))
                .filter_map(|g| match g.way {
                    Way::Func(c) => Some(c),
                    _ => None,
                })
                .collect();
            to.into_iter().collect()
        })
        .collect();
    let mut live = vec![0; m.nodes.len()];
    for scc in components(&calls) {
        loop {
            let mut changed = false;
            for &f in &scc {
                m.solve(f, 0, &mut live);
                let (may, must) = m.writes_of(f);
                let new = (live[m.funcs[f].entry], may, must);
                let w = &mut m.funcs[f];
                changed |= new != (w.reads, w.may, w.must);
                (w.reads, w.may, w.must) = new;
            }
            if !changed {
                break;
            }
        }
    }
    // What is read after their returns.
    let of = |pc: u32| facts.func_of(pc).and_then(|p| base.get(&p)).map(|b| b.0);
    let ask = |m: &mut Module, f: usize, bits: Lanes| {
        let w = &mut m.funcs[f];
        let new = w.need | bits & w.may;
        std::mem::replace(&mut w.need, new) != new
    };
    for f in callers.direct.iter().filter_map(|&t| of(t)) {
        ask(&mut m, f, EVERY);
    }
    // `facts.shared`: a return in a's code may end an activation of b.
    let shared: Vec<(usize, usize)> = (facts.shared.iter())
        .filter_map(|(a, b)| Some((base.get(a)?.0, base.get(b)?.0)))
        .collect();
    let mut callers_of: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); m.funcs.len()];
    for (f, to) in calls.iter().enumerate() {
        to.iter().for_each(|&c| _ = callers_of[c].insert(f));
    }
    let mut todo: BTreeSet<usize> = (0..m.funcs.len()).collect();
    while let Some(f) = todo.pop_last() {
        let ret = m.funcs[f].need;
        m.solve(f, ret, &mut live);
        // What it returns, somebody reads: so does it what that is made of.
        let reads = m.funcs[f].reads | live[m.funcs[f].entry];
        if std::mem::replace(&mut m.funcs[f].reads, reads) != reads {
            todo.extend(&callers_of[f]);
        }
        let mut asks: Vec<(usize, Lanes)> = Vec::new();
        for &n in &m.funcs[f].nodes {
            // (Into the middle of another function: that one returns for this one.)
            let to = |g: &Go| match g.way {
                Way::Func(c) => Some(c),
                Way::Anything => g.target.and_then(of),
                _ => None,
            };
            m.back(n, ret, &live, &mut |g, after| {
                asks.extend(to(g).map(|c| (c, after)));
            });
            let jumps = m.nodes[n].goes.iter().filter(|g| g.cont.is_none());
            asks.extend(jumps.filter_map(|g| Some((to(g)?, ret))));
        }
        asks.extend(shared.iter().filter(|s| s.1 == f).map(|s| (s.0, ret)));
        for (c, bits) in asks {
            if ask(&mut m, c, bits) {
                todo.insert(c);
            }
        }
    }
    let mut sites: Vec<Vec<Site>> = vec![Vec::new(); m.nodes.len()];
    // By a region's first node.
    let mut words = vec![Words::default(); m.nodes.len()];
    for f in 0..m.funcs.len() {
        m.sites(f, &live, &mut sites, &mut words);
    }
    (order.iter())
        .map(|(&pc, r)| {
            let (f, first) = base[&pc];
            let w = &m.funcs[f];
            let all = first..first + r.blocks.len();
            let own = m.nodes[all.clone()].iter().fold(0, |o, n| o | n.own);
            let func = Func {
                reads: w.reads,
                may: w.may,
                must: w.must,
                need: w.need,
                own,
                enter: live[first] & own,
                blocks: live[all.clone()].to_vec(),
                sites: sites[all].iter().flatten().copied().collect(),
                words: std::mem::take(&mut words[first]),
            };
            (pc, func)
        })
        .collect()
}

/// The functions `open` names (their address is somewhere) that no direct call or jump in the
/// regions goes to, and that read words they are entered with: their entries and those words.
/// With nothing handed through a pointer these get none.
pub fn unfed(
    lanes: &BTreeMap<u32, Func>,
    facts: &Facts,
    open: &dyn Fn(u32) -> bool,
) -> Vec<(u32, Lanes)> {
    let direct: BTreeSet<u32> = (facts.funcs.values().flat_map(|f| &f.sites))
        .filter_map(|s| facts.func_of(s.target?))
        .collect();
    (lanes.iter())
        .filter(|&(&pc, f)| f.reads != 0 && open(pc) && !direct.contains(&pc))
        .map(|(&pc, f)| (pc, f.reads))
        .collect()
}
