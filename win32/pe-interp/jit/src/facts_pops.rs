//! How many bytes each call takes off the stack beyond its return address (ticket 2972), and
//! which `ret`s pop the return address their function was entered with.
//!
//! `solve` runs the regions' stack arithmetic by itself, before the other facts. A callee whose
//! cleanup is known (a direct callee, by its `ret n`; a Windows function or another module's,
//! by what `Outside` says) moves esp by a constant. After any other callee esp is an unknown of
//! its own, and the function's equations place it: esp agrees where paths meet; a `ret` with
//! an unplaced esp pops the return address; a saved register comes back from the one slot
//! that holds it. Each equation ties two unknowns by a constant, so all of them are one
//! union-find with offsets.
//!
//! - **Proved**: the equations leave one value. That includes a group of calls whose cleanups
//!   sum to 0 (two cdecl calls that share one `add esp, n`): a callee reached through a pointer
//!   doesn't push, so each is 0. Of a group with another sum, only the offset behind the last
//!   call is proved, not how the sum splits.
//! - **Guess**: the equations leave a choice, and one is picked that breaks none: what the
//!   same method (the same pointer's place in memory) pops at its proved calls, 0 where the
//!   caller cleans up right behind the call, else the words pushed since the last call, else
//!   fewer. A sum that fits proves nothing. `a->set(b->get(), x)` has the shape of
//!   `a->set(b->get(x))`.
//!   A caller has to compare a guess when the callee returns, and nothing here lets another
//!   function rest on an offset behind one.
//! - **Unknown**: no choice fits, or the callee moves esp by a value (`_chkstk` with a size
//!   that isn't a constant).
//!
//! A function that returns to its caller with another esp than its own `ret n` gives
//! (`__EH_prolog`, `__SEH_prolog`, `__SEH_epilog`, `_chkstk`: it moves its return address) is
//! `Sum::Moved`. Where it runs straight through on what the caller has in its registers and on
//! its stack, a call to it is run with those, and the caller's registers after it are known.
//!
//! Taken for granted, as compilers do: a callee reached through a pointer keeps ebx, esi, edi
//! and ebp; a direct one does unless its own returns show otherwise; nothing writes the slots of
//! saved registers but a store shown to hit them.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popped {
    Proved(i32),
    Guess(i32),
    Unknown,
    /// The callee doesn't come back.
    NoReturn,
}

impl Popped {
    pub fn known(self) -> Option<i32> {
        match self {
            Popped::Proved(n) | Popped::Guess(n) => Some(n),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Popped::Proved(_) => "proved",
            Popped::Guess(_) => "guess",
            Popped::Unknown => "unknown",
            Popped::NoReturn => "no-return",
        }
    }
}

/// How a function returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sum {
    /// Every `ret` pops the return address from the entry esp and this many bytes more.
    Own(i32),
    /// To the right address, with another esp: this many bytes above the return address
    /// (may be negative), or by the values the function is entered with.
    Moved(Option<i32>),
    NoReturn,
    Unknown,
}

/// What `solve` found for one function.
#[derive(Clone, Debug)]
pub struct Solved {
    pub sum: Sum,
    /// Per call: what it pops, and esp and ebp behind it as offsets from the entry esp, where
    /// proved.
    pub sites: BTreeMap<u32, SiteOut>,
    /// The `ret`s and jumps out (by address) that leave with esp at the return address the
    /// function was entered with.
    pub own: BTreeSet<u32>,
    /// ebx, esi, edi and ebp come back (`kept` bits).
    kept: u8,
    /// Two equations disagreed while solving; diagnostic only (`sum`, `sites`, and `own` are
    /// already cleared internally when equations conflict).
    pub doubt: bool,
    /// May return with a dynamically lowered esp (`Sum::Moved(None)` or `Sum::Unknown` via a
    /// computed exit or dynamic stack move): callers' joins must not place esp behind it.
    moves: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteOut {
    pub popped: Popped,
    pub esp: Option<i32>,
    /// ebp, when the callee set it (`Sum::Moved`).
    pub ebp: Option<i32>,
}

/// What a value counts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Base {
    /// An unknown of the function's stack; 0 is the entry esp.
    Stack(u32),
    /// A register's entry value.
    Reg(u8),
    /// The return address the function was entered with.
    Ret,
    /// A value out of memory (`Syms`).
    Sym(u32),
    /// A register as a helper or an error's handler left it, by block and op.
    State(u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Val {
    Top,
    Const(u32),
    At(Base, i32),
}

const ENTRY: Val = Val::At(Base::Stack(0), 0);
const RET: Val = Val::At(Base::Ret, 0);

/// Where a value was loaded from: the same place gives the same symbol, in every function when
/// the chain starts at a fixed address (a global object's method).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum From {
    Global(u32),
    Sym(u32, i32),
    /// Of the function with this pc.
    Reg(u32, u8, i32),
    Stack(u32, u32, i32),
}

#[derive(Default)]
struct Syms {
    ids: HashMap<From, u32>,
    from: Vec<From>,
}

impl Syms {
    fn load(&mut self, func: u32, addr: Val) -> Val {
        let from = match addr {
            Val::Const(c) => From::Global(c),
            Val::At(Base::Sym(s), d) => From::Sym(s, d),
            Val::At(Base::Reg(k), d) => From::Reg(func, k, d),
            Val::At(Base::Stack(v), d) => From::Stack(func, v, d),
            _ => return Val::Top,
        };
        let from_list = &mut self.from;
        let id = *self.ids.entry(from).or_insert_with(|| {
            from_list.push(from);
            from_list.len() as u32 - 1
        });
        Val::At(Base::Sym(id), 0)
    }

    fn origin(&self, v: Val) -> Option<From> {
        match v {
            Val::At(Base::Sym(s), 0) => self.from.get(s as usize).copied(),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Entry,
    /// esp behind the call at this address.
    After(u32),
    /// A stack address where paths with different ones meet: block and register.
    Phi(u32, u8),
    /// One moved by a value: block and op.
    Moved(u32, u32),
}

/// The unknowns, each with a parent it is a constant above.
#[derive(Clone)]
struct Vars {
    ids: HashMap<Key, u32>,
    up: Vec<(u32, i32)>,
    keys: Vec<Key>,
}

impl Vars {
    fn new() -> Vars {
        Vars {
            ids: HashMap::from([(Key::Entry, 0)]),
            up: vec![(0, 0)],
            keys: vec![Key::Entry],
        }
    }

    fn var(&mut self, k: Key) -> Val {
        let (up, keys) = (&mut self.up, &mut self.keys);
        let v = *self.ids.entry(k).or_insert_with(|| {
            let id = up.len() as u32;
            up.push((id, 0));
            keys.push(k);
            id
        });
        self.norm(Val::At(Base::Stack(v), 0))
    }

    fn root(&self, mut v: u32) -> u32 {
        while self.up[v as usize].0 != v {
            v = self.up[v as usize].0;
        }
        v
    }

    fn norm(&self, v: Val) -> Val {
        let Val::At(Base::Stack(mut v), mut d) = v else {
            return v;
        };
        while self.up[v as usize].0 != v {
            let (p, e) = self.up[v as usize];
            d = d.wrapping_add(e);
            v = p;
        }
        Val::At(Base::Stack(v), d)
    }

    fn stack(&self, v: Val) -> Option<(u32, i32)> {
        match self.norm(v) {
            Val::At(Base::Stack(v), d) => Some((v, d)),
            _ => None,
        }
    }

    /// The offset from the entry esp.
    fn placed(&self, v: Val) -> Option<i32> {
        self.stack(v).filter(|x| x.0 == 0).map(|x| x.1)
    }

    /// `b - a`, when both count from one unknown.
    fn between(&self, a: Val, b: Val) -> Option<i32> {
        let (a, b) = (self.stack(a)?, self.stack(b)?);
        (a.0 == b.0).then(|| b.1.wrapping_sub(a.1))
    }

    /// The two stack addresses are the same: whether that says something new, or an error when
    /// it can't be.
    fn equal(&mut self, a: Val, b: Val) -> Result<bool, ()> {
        let (Some(mut a), Some(mut b)) = (self.stack(a), self.stack(b)) else {
            return Ok(false);
        };
        if a.0 == b.0 {
            return if a.1 == b.1 { Ok(false) } else { Err(()) };
        }
        if a.0 > b.0 {
            std::mem::swap(&mut a, &mut b);
        }
        self.up[b.0 as usize] = (a.0, a.1.wrapping_sub(b.1));
        Ok(true)
    }
}

#[derive(Clone, PartialEq)]
struct Regs {
    regs: [Val; 8],
    /// Words of the stack by unknown and offset: what the code stored there.
    mem: BTreeMap<(u32, i32), Val>,
}

impl Regs {
    fn write(&mut self, at: (u32, i32), size: i32, val: Val) {
        let hit: Vec<_> = self
            .mem
            .range((at.0, at.1.saturating_sub(3))..(at.0, at.1.saturating_add(size)))
            .map(|x| *x.0)
            .collect();
        for k in hit {
            self.mem.remove(&k);
        }
        for w in 0..size / 4 {
            let v = if size == 4 { val } else { Val::Top };
            self.mem.insert((at.0, at.1.wrapping_add(4 * w)), v);
        }
    }

    /// What is below esp belongs to nobody.
    fn drop_below(&mut self, esp: (u32, i32)) {
        self.mem.retain(|&(v, d), _| v != esp.0 || d >= esp.1);
    }
}

fn fold(b: Bin, x: u32, y: u32) -> Val {
    let (sx, sy) = (x as i32, y as i32);
    Val::Const(match b {
        Bin::Add => x.wrapping_add(y),
        Bin::Sub => x.wrapping_sub(y),
        Bin::And => x & y,
        Bin::Or => x | y,
        Bin::Xor => x ^ y,
        Bin::Shl => x.wrapping_shl(y),
        Bin::ShrU => x.wrapping_shr(y),
        Bin::ShrS => sx.wrapping_shr(y) as u32,
        Bin::Mul => x.wrapping_mul(y),
        Bin::Eq => (x == y) as u32,
        Bin::Ne => (x != y) as u32,
        Bin::LtU => (x < y) as u32,
        Bin::LeU => (x <= y) as u32,
        Bin::GtU => (x > y) as u32,
        Bin::GeU => (x >= y) as u32,
        Bin::LtS => (sx < sy) as u32,
        Bin::LeS => (sx <= sy) as u32,
        Bin::GtS => (sx > sy) as u32,
        Bin::GeS => (sx >= sy) as u32,
        _ => return Val::Top,
    })
}

/// A call whose cleanup isn't told: esp at it and behind it, and what a guess goes by.
struct Open {
    at: u32,
    before: Val,
    after: Val,
    /// Bytes stored in a row from esp up since the last call.
    pushed: i32,
    /// The bytes the caller takes off right behind the call.
    caller: Option<i32>,
    /// The method, by where its pointer is.
    method: Option<u32>,
    /// It takes off 0 bytes or more: a callee through a pointer, not one that moves esp.
    pops: bool,
}

/// A `ret`.
struct Ret {
    at: u32,
    /// Where the return address is popped from, and the word the function stored there.
    from: Val,
    word: Option<Val>,
    /// esp and the registers after it.
    esp: Val,
    regs: [Val; 8],
    /// The slots that hold a saved register's entry value.
    saved: Vec<((u32, i32), u8)>,
}

/// One pass over a function with every value settled.
#[derive(Default)]
struct Pass {
    /// esp where paths meet, and on each path.
    joins: Vec<(usize, Val, Val)>,
    /// Calls whose cleanup is told: the address, the cleanup, esp behind it, ebp where the
    /// callee was run in place.
    calls: Vec<(u32, Option<i32>, Val, Option<Val>)>,
    open: Vec<Open>,
    rets: Vec<Ret>,
    /// Jumps out: the address, esp, the target's sum, and whether the exit may return with a
    /// dynamically lowered esp.
    tails: Vec<(u32, Val, Sum, bool)>,
    kept: u8,
}

struct Func<'a> {
    r: &'a Region,
    vars: Vars,
    syms: &'a mut Syms,
    outside: Outside<'a>,
    sums: &'a dyn Fn(u32) -> (Sum, u8, bool),
    at: &'a HashMap<u32, usize>,
    regions: &'a [&'a Region],
}

/// How a callee comes back.
enum Back {
    Gone,
    To(Regs),
}

/// `Outside`'s word for what a callee pops beyond its return address, and whether it comes back.
pub fn out_pops(n: u32) -> u32 {
    (n / 4 + 1).min(0x1ff) << OUT_POPS_SHIFT
}
pub const OUT_POPS_SHIFT: u32 = 12;
pub const OUT_NO_RETURN: u32 = 1 << 30;

fn told(w: u32) -> Option<Popped> {
    if w & OUT_NO_RETURN != 0 {
        return Some(Popped::NoReturn);
    }
    match w >> OUT_POPS_SHIFT & 0x1ff {
        0 => None,
        n => Some(Popped::Proved(4 * (n as i32 - 1))),
    }
}

impl Func<'_> {
    /// One op's value. `b`: the block, for the unknowns it makes; none in a callee run in
    /// place, which makes none.
    fn op(&mut self, op: &Op, i: usize, b: Option<u32>, vals: &[Val], st: &mut Regs) -> Val {
        let at = |v: V| vals[v as usize];
        if let (Some((addr, true)), Some(size)) = (access(op), access_size(op)) {
            if let Some(a) = self.vars.stack(at(addr)) {
                let val = match op {
                    Op::Store { val, .. } => at(*val),
                    _ => Val::Top,
                };
                st.write(a, size, val);
            }
        }
        match op {
            Op::Param(k) if *k < 8 => st.regs[*k as usize],
            Op::Const(c) => Val::Const(*c),
            Op::Bin(o, x, y) => match (o, at(*x), at(*y)) {
                (_, Val::Const(x), Val::Const(y)) => fold(*o, x, y),
                (Bin::Add, Val::At(v, d), Val::Const(c))
                | (Bin::Add, Val::Const(c), Val::At(v, d)) => Val::At(v, d.wrapping_add(c as i32)),
                (Bin::Sub, Val::At(v, d), Val::Const(c)) => Val::At(v, d.wrapping_sub(c as i32)),
                (Bin::Sub, Val::At(v, d), Val::At(w, e)) if v == w => {
                    Val::Const(d.wrapping_sub(e) as u32)
                }
                (Bin::Or, x, y) | (Bin::And, x, y) if x == y => x,
                (Bin::Add | Bin::Sub | Bin::And, Val::At(Base::Stack(_), _), _)
                | (Bin::Add, _, Val::At(Base::Stack(_), _)) => match b {
                    Some(b) => self.vars.var(Key::Moved(b, i as u32)),
                    None => Val::Top,
                },
                _ => Val::Top,
            },
            Op::Eqz(x) => match at(*x) {
                Val::Const(c) => Val::Const((c == 0) as u32),
                _ => Val::Top,
            },
            Op::Select(c, x, y) => match (at(*c), at(*x), at(*y)) {
                (Val::Const(c), x, y) => {
                    if c != 0 {
                        x
                    } else {
                        y
                    }
                }
                (_, x, y) if x == y => x,
                // The handler's registers on one side (a divide error): the other's go on.
                (_, Val::At(Base::State(..), _), y) => y,
                (_, x, Val::At(Base::State(..), _)) => x,
                _ => Val::Top,
            },
            Op::LoadState(_) => match b {
                Some(b) => Val::At(Base::State(b, i as u32), 0),
                None => Val::Top,
            },
            Op::Load { size: 4, addr, .. } => {
                let a = self.vars.norm(at(*addr));
                let had = self.vars.stack(a).and_then(|a| st.mem.get(&a).copied());
                match had {
                    Some(v) if v != Val::Top => self.vars.norm(v),
                    _ => self.syms.load(self.r.pc, a),
                }
            }
            _ => Val::Top,
        }
    }

    /// Where the `ret` leaving with `x` pops from, and the word it finds there; no word when it
    /// loads one that nothing in the function is known to have stored.
    ///
    /// The place is the esp that `ret` adds its bytes to. The address it goes to needn't be its
    /// own load: behind `push eax` it is eax, which may be an earlier load of the return
    /// address from another slot (`__EH_prolog`), and that slot may hold something else by now.
    fn popped_from(&self, x: &Exit, ops: &[Op], vals: &[Val], st: &Regs) -> (Val, Option<Val>) {
        let op = |v: V| ops.get(v as usize);
        let Some(Op::Bin(Bin::Add, esp, _)) = op(x.state[ESP]) else {
            return (Val::Top, Some(vals[x.pc as usize]));
        };
        let from = self.vars.norm(vals[*esp as usize]);
        let word = match op(x.pc) {
            Some(Op::Load { size: 4, addr, .. }) if addr == esp => {
                self.vars.stack(from).and_then(|a| st.mem.get(&a).copied())
            }
            _ => Some(vals[x.pc as usize]),
        };
        (from, word)
    }

    fn state(vals: &[Val], args: &[V; NP]) -> [Val; 8] {
        std::array::from_fn(|k| vals[args[k] as usize])
    }

    /// The callee run in place on the caller's state: esp and the registers behind the call.
    fn run(&mut self, t: u32, next: u32, st: &Regs) -> Option<Regs> {
        let r = self.regions[*self.at.get(&t)?];
        let esp = self.vars.stack(st.regs[ESP])?;
        let mut st = st.clone();
        st.regs[ESP] = Val::At(Base::Stack(esp.0), esp.1.wrapping_sub(4));
        st.write((esp.0, esp.1.wrapping_sub(4)), 4, Val::Const(next));
        let (mut b, mut left) = (0usize, 200_000usize);
        'block: loop {
            let ops = &r.blocks.get(b)?.ops;
            left = left.checked_sub(ops.len())?;
            let mut vals = Vec::with_capacity(ops.len());
            for (i, op) in ops.iter().enumerate() {
                let t = match op {
                    Op::BrIf(c, t) => match vals[*c as usize] {
                        Val::Const(0) => None,
                        Val::Const(_) => Some(t),
                        // A way out that says nothing (a divide error, a guard).
                        _ => match t {
                            Target::Out(x)
                                if !matches!(x.kind, EXIT_JUMP | EXIT_NEXT | EXIT_RET) =>
                            {
                                None
                            }
                            _ => return None,
                        },
                    },
                    Op::Br(t) => Some(t),
                    Op::Call(_) | Op::Fallback { .. } | Op::Ext { .. } | Op::Dos { .. } => {
                        return None;
                    }
                    _ => None,
                };
                match t {
                    Some(Target::Block(e)) => {
                        st.regs = Self::state(&vals, &e.args);
                        b = e.to as usize;
                        continue 'block;
                    }
                    Some(Target::Out(x)) => {
                        let (_, word) = self.popped_from(x, ops, &vals, &st);
                        if x.kind != EXIT_RET || word != Some(Val::Const(next)) {
                            return None;
                        }
                        st.regs = Self::state(&vals, &x.state);
                        let esp = self.vars.stack(st.regs[ESP])?;
                        st.drop_below(esp);
                        return Some(st);
                    }
                    None => {}
                }
                let v = self.op(op, i, None, &vals, &mut st);
                vals.push(v);
            }
            return None;
        }
    }

    fn sum_of(&self, at: u32, pc: Val) -> (Option<Popped>, Option<u32>, u8, bool) {
        let slot = match self.syms.origin(pc) {
            Some(From::Global(c)) => (self.outside)(c),
            _ => None,
        };
        if let Some(p) = (self.outside)(at).and_then(told).or(slot.and_then(told)) {
            return (Some(p), None, SAVED, false);
        }
        let Val::Const(t) = pc else {
            return (None, None, SAVED, false);
        };
        let (sum, kept, moves) = (self.sums)(t);
        match sum {
            Sum::Own(n) => (Some(Popped::Proved(n)), None, kept, false),
            Sum::NoReturn => (Some(Popped::NoReturn), None, kept, false),
            Sum::Moved(n) => (n.map(Popped::Proved), Some(t), kept, n.is_none()),
            Sum::Unknown => (None, None, kept, moves),
        }
    }

    fn call(&mut self, c: &Call, vals: &[Val], st: &Regs, out: Option<&mut Pass>) -> Back {
        let mut st = Regs {
            regs: Self::state(vals, &c.exit.state),
            mem: st.mem.clone(),
        };
        let (at, before) = (c.exit.at, self.vars.norm(st.regs[ESP]));
        let pc = self.vars.norm(vals[c.exit.pc as usize]);
        let (known, moved, kept, moves) = self.sum_of(at, pc);
        if known == Some(Popped::NoReturn) {
            return Back::Gone;
        }
        if let Some(t) = moved {
            if let Some(back) = self.run(t, c.exit.next, &st) {
                if let Some(out) = out {
                    let esp = back.regs[ESP];
                    let n = self.vars.between(before, esp);
                    out.calls.push((at, n, esp, Some(back.regs[EBP])));
                }
                return Back::To(back);
            }
        }
        let after = match (known, before) {
            (Some(Popped::Proved(n)), Val::At(v, d)) => Val::At(v, d.wrapping_add(n)),
            _ => self.vars.var(Key::After(at)),
        };
        if let Some(out) = out {
            if let Some(Popped::Proved(n)) = known {
                out.calls.push((at, Some(n), after, None));
            } else {
                let mut pushed = 0;
                if let Some((v, d)) = self.vars.stack(before) {
                    while st.mem.get(&(v, d + pushed)).is_some_and(|w| {
                        *w != RET && !matches!(w, Val::At(Base::Reg(k), 0) if SAVED & 1 << k != 0)
                    }) {
                        pushed += 4;
                    }
                }
                out.open.push(Open {
                    at,
                    before,
                    after,
                    pushed,
                    caller: c.cont.and_then(|b| self.caller_pops(b as usize)),
                    method: match pc {
                        Val::At(Base::Sym(s), 0) => Some(s),
                        _ => None,
                    },
                    pops: moved.is_none() && !moves,
                });
            }
        }
        st.regs[ESP] = after;
        for k in (0..8).filter(|&k| k != ESP && kept & 1 << k == 0) {
            st.regs[k] = Val::Top;
        }
        if let Some(esp) = self.vars.stack(before) {
            st.drop_below(esp);
        }
        if let Some(esp) = self.vars.stack(after) {
            st.drop_below(esp);
        }
        Back::To(st)
    }

    /// The bytes the block takes off the stack before it uses it (`add esp, n`; `pop ecx` of a
    /// word nothing else has).
    fn caller_pops(&self, b: usize) -> Option<i32> {
        let ops = &self.r.blocks[b].ops;
        let esp = ops
            .iter()
            .position(|o| matches!(o, Op::Param(k) if *k as usize == ESP))? as V;
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::Bin(Bin::Add, x, y) if *x == esp => {
                    if let Some(Op::Const(c)) = ops.get(*y as usize) {
                        return (0 < *c as i32 && *c < 0x1000).then_some(*c as i32);
                    }
                }
                Op::Load { size: 4, addr, .. } if *addr == esp => {
                    let ecx = |args: &[V; NP]| {
                        args[1] == i as V && args.iter().filter(|&&a| a == i as V).count() == 1
                    };
                    let only = ops.iter().all(|o| match o {
                        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => ecx(&e.args),
                        Op::Br(Target::Out(x)) => ecx(&x.state),
                        Op::Call(c) => ecx(&c.exit.state),
                        _ => true,
                    });
                    return only.then_some(4);
                }
                _ => {}
            }
        }
        None
    }

    /// A block with `st` at its entry: the states on its edges; with `out`, what the function's
    /// equations are made of.
    fn block(&mut self, b: usize, st: &Regs, mut out: Option<&mut Pass>) -> Vec<(usize, Regs)> {
        let r = self.r;
        let ops = &r.blocks[b].ops;
        let mut st = st.clone();
        let mut vals: Vec<Val> = Vec::with_capacity(ops.len());
        let mut to = Vec::new();
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::Br(t) | Op::BrIf(_, t) => match t {
                    Target::Block(e) => to.push((
                        e.to as usize,
                        Regs {
                            regs: Self::state(&vals, &e.args),
                            mem: st.mem.clone(),
                        },
                    )),
                    Target::Out(x) => {
                        if let Some(out) = out.as_deref_mut() {
                            self.leave(x, ops, &vals, &st, out);
                        }
                    }
                },
                Op::Call(c) => {
                    if let Back::To(s) = self.call(c, &vals, &st, out.as_deref_mut()) {
                        if let Some(cont) = c.cont {
                            to.push((cont as usize, s));
                        } else if let Some(out) = out.as_deref_mut() {
                            out.tails.push((c.exit.at, Val::Top, Sum::Unknown, true));
                        }
                    }
                }
                _ => {}
            }
            let v = self.op(op, i, Some(b as u32), &vals, &mut st);
            vals.push(v);
        }
        to
    }

    fn leave(&mut self, x: &Exit, ops: &[Op], vals: &[Val], st: &Regs, out: &mut Pass) {
        let regs = Self::state(vals, &x.state);
        match x.kind {
            EXIT_RET => {
                let (from, word) = self.popped_from(x, ops, vals, st);
                let mut saved: Vec<_> = st
                    .mem
                    .iter()
                    .filter_map(|(&a, v)| match v {
                        Val::At(Base::Reg(k), 0) if SAVED & 1 << k != 0 => Some((a, *k)),
                        _ => None,
                    })
                    .collect();
                saved.sort_by_key(|x| x.1);
                out.kept &= self.back(&regs);
                out.rets.push(Ret {
                    at: x.at,
                    from,
                    word,
                    esp: regs[ESP],
                    regs,
                    saved,
                });
            }
            EXIT_JUMP | EXIT_NEXT => {
                let pc = vals[x.pc as usize];
                if !matches!(pc, Val::Const(_)) && Walk::table_default(x, ops) {
                    return;
                }
                let (known, moved, kept, tail_moves) = self.sum_of(x.at, pc);
                let sum = match known {
                    Some(Popped::Proved(n)) if moved.is_none() => Sum::Own(n),
                    Some(Popped::NoReturn) => return,
                    _ => Sum::Unknown,
                };
                // A computed exit (e.g. `jmp eax` in a stack probe) may return to the caller with
                // a lowered esp; an IAT jump thunk (`From::Global`) behaves as an ordinary callee.
                let computed = known.is_none()
                    && !matches!(pc, Val::Const(_))
                    && !matches!(self.syms.origin(pc), Some(From::Global(_)));
                let lowers = computed || tail_moves || moved.is_some();
                out.kept &= kept & self.back(&regs);
                out.tails.push((x.at, regs[ESP], sum, lowers));
            }
            _ => {}
        }
    }

    /// The registers that hold their entry value, or come from a slot of the frame whose place
    /// isn't known: a saved register.
    fn back(&self, regs: &[Val; 8]) -> u8 {
        (0..8).filter(|&k| k != ESP).fold(0, |m, k| {
            let v = self.vars.norm(regs[k]);
            let slot = SAVED & 1 << k != 0
                && match self.syms.origin(v) {
                    Some(From::Stack(_, v, d)) => self
                        .vars
                        .placed(Val::At(Base::Stack(v), d))
                        .is_none_or(|d| d < 0),
                    _ => false,
                };
            m | ((v == Val::At(Base::Reg(k as u8), 0) || slot) as u8) << k
        })
    }

    /// The states at the blocks' entries, settled.
    fn states(&mut self) -> Vec<Option<Regs>> {
        let mut regs: [Val; 8] = std::array::from_fn(|k| Val::At(Base::Reg(k as u8), 0));
        regs[ESP] = ENTRY;
        let mut at: Vec<Option<Regs>> = vec![None; self.r.blocks.len()];
        at[0] = Some(Regs {
            regs,
            mem: BTreeMap::from([((0, 0), RET)]),
        });
        let mut work = BTreeSet::from([0usize]);
        while let Some(b) = work.pop_first() {
            let st = at[b].clone().unwrap();
            for (to, new) in self.block(b, &st, None) {
                let changed = match &mut at[to] {
                    None => {
                        at[to] = Some(new);
                        true
                    }
                    Some(had) => Self::join(&mut self.vars, to as u32, had, &new),
                };
                if changed {
                    work.insert(to);
                }
            }
        }
        at
    }

    fn join(vars: &mut Vars, to: u32, had: &mut Regs, new: &Regs) -> bool {
        let mut changed = false;
        for k in 0..8 {
            let (a, b) = (vars.norm(had.regs[k]), vars.norm(new.regs[k]));
            if a == b {
                continue;
            }
            let v = if vars.stack(a).is_some() && vars.stack(b).is_some() {
                vars.var(Key::Phi(to, k as u8))
            } else {
                Val::Top
            };
            changed |= v != a;
            had.regs[k] = v;
        }
        let n = had.mem.len();
        had.mem.retain(|k, _| new.mem.contains_key(k));
        changed |= had.mem.len() != n;
        for (k, v) in had.mem.iter_mut() {
            if *v != Val::Top && vars.norm(*v) != vars.norm(new.mem[k]) {
                *v = Val::Top;
                changed = true;
            }
        }
        changed
    }

    fn pass(&mut self) -> Pass {
        let at = self.states();
        let mut out = Pass {
            kept: ALL,
            ..Pass::default()
        };
        for b in 0..at.len() {
            let Some(st) = &at[b] else { continue };
            for (to, s) in self.block(b, st, Some(&mut out)) {
                let into = at[to].as_ref().map_or(Val::Top, |x| x.regs[ESP]);
                out.joins.push((to, into, s.regs[ESP]));
            }
        }
        out
    }
}

/// The unknowns that the calls' cleanups being 0 or more leaves one value for. An error when it
/// leaves none.
fn bounds(vars: &mut Vars, open: &[Open]) -> Result<bool, ()> {
    let mut range: BTreeMap<u32, (i64, i64)> = BTreeMap::from([(0, (0, 0))]);
    let any = (i64::MIN / 4, i64::MAX / 4);
    let mut changed = true;
    for _ in 0..=open.len().min(64) {
        if !changed {
            break;
        }
        changed = false;
        for o in open.iter().filter(|o| o.pops) {
            let (Some((a, x)), Some((b, y))) = (vars.stack(o.before), vars.stack(o.after)) else {
                continue;
            };
            let (x, y) = (x as i64, y as i64);
            if a == b {
                if y < x {
                    return Err(());
                }
                continue;
            }
            let lo = range.get(&a).unwrap_or(&any).0 + x - y;
            let hi = range.get(&b).unwrap_or(&any).1 + y - x;
            let rb = range.entry(b).or_insert(any);
            if lo > rb.0 && lo > any.0 / 2 {
                rb.0 = lo;
                changed = true;
            }
            let ra = range.entry(a).or_insert(any);
            if hi < ra.1 && hi < any.1 / 2 {
                ra.1 = hi;
                changed = true;
            }
        }
    }
    let mut new = false;
    for (v, (lo, hi)) in range {
        if lo > hi {
            return Err(());
        }
        if lo == hi && v != 0 {
            new |= vars.equal(
                Val::At(Base::Stack(v), 0),
                Val::At(Base::Stack(0), lo as i32),
            )?;
        }
    }
    Ok(new)
}

/// The cleanups the equations leave open, picked one by one so that none breaks what is known.
fn guess(vars: &mut Vars, open: &[Open], votes: &HashMap<u32, BTreeMap<i32, u32>>) {
    // Where the pushed words of the calls start: nothing a call pops, and no call, is above it.
    let floor = open
        .iter()
        .filter_map(|o| Some(vars.placed(o.before)? + o.pushed))
        .max();
    let fits = |vars: &Vars, floor: Option<i32>| {
        open.iter().filter(|o| o.pops).all(|o| {
            let above = |v: Val| matches!((vars.placed(v), floor), (Some(d), Some(f)) if d > f);
            vars.between(o.before, o.after).is_none_or(|n| n >= 0)
                && !above(o.before)
                && !above(o.after)
        })
    };
    for floor in [floor, None] {
        for o in open.iter().filter(|o| o.pops) {
            if vars.between(o.before, o.after).is_some() || vars.stack(o.before).is_none() {
                continue;
            }
            let voted = o.method.and_then(|m| votes.get(&m)).and_then(|v| {
                let n = v.iter().max_by_key(|x| (*x.1, -*x.0))?;
                Some(*n.0)
            });
            let caller = o.caller.map(|_| 0);
            let mut tries: Vec<i32> = voted.into_iter().chain(caller).collect();
            tries.extend((0..=o.pushed / 4).rev().map(|w| 4 * w));
            for n in tries {
                let Some((v, d)) = vars.stack(o.before) else {
                    break;
                };
                let mut with = vars.clone();
                let to = Val::At(Base::Stack(v), d.wrapping_add(n));
                if with.equal(o.after, to).is_ok() && fits(&with, floor) {
                    *vars = with;
                    break;
                }
            }
        }
    }
}

/// Which dynamic stack base a `Vars` root counts from. A join only equates two stack addresses
/// that share one base: paths behind a dynamic move (`Key::Moved`, `Sum::Moved(None)`, or a
/// `Sum::Unknown` callee with a computed exit) get their own base and cannot be placed by a join
/// against a path that skipped them, while ordinary unknown/pointer calls preserve their base.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Bot,
    One(u32),
    Many,
}

fn join_anchor(dst: &mut Anchor, src: Anchor) -> bool {
    let next = match (*dst, src) {
        (Anchor::Bot, x) | (x, Anchor::Bot) => x,
        (Anchor::One(a), Anchor::One(b)) if a == b => Anchor::One(a),
        _ => Anchor::Many,
    };
    let changed = next != *dst;
    *dst = next;
    changed
}

fn anchors(vars: &Vars, pass: &Pass, apart: &BTreeSet<usize>) -> Vec<Anchor> {
    let n = vars.up.len();
    let ordinary_after: BTreeSet<u32> = pass
        .open
        .iter()
        .filter(|o| o.pops && vars.stack(o.before).is_some())
        .map(|o| o.at)
        .collect();
    let mut a = vec![Anchor::Bot; n];
    for (v, &k) in vars.keys.iter().enumerate() {
        let r = vars.root(v as u32) as usize;
        let seed = match k {
            Key::Entry => Anchor::One(0),
            Key::Phi(to, reg) if reg as usize == ESP && !apart.contains(&(to as usize)) => {
                Anchor::Bot
            }
            Key::After(at) if ordinary_after.contains(&at) => Anchor::Bot,
            _ => Anchor::One(v as u32),
        };
        join_anchor(&mut a[r], seed);
    }
    let mut changed = true;
    while std::mem::take(&mut changed) {
        for o in pass.open.iter().filter(|o| o.pops) {
            let Some((after, _)) = vars.stack(o.after) else {
                continue;
            };
            let src = vars
                .stack(o.before)
                .map_or(Anchor::Many, |(b, _)| a[b as usize]);
            changed |= join_anchor(&mut a[after as usize], src);
        }
        for &(_to, into, inc) in pass.joins.iter().filter(|j| !apart.contains(&j.0)) {
            let Some((i, _)) = vars.stack(into) else {
                continue;
            };
            let src = vars.stack(inc).map_or(Anchor::Many, |(b, _)| a[b as usize]);
            changed |= join_anchor(&mut a[i as usize], src);
        }
    }
    a
}

/// One function; `votes`: what each method popped at the calls that prove it, to guess by. With
/// the result, what its own calls prove.
fn function(
    f: &mut Func,
    votes: Option<&HashMap<u32, BTreeMap<i32, u32>>>,
) -> (Solved, Vec<(u32, i32)>) {
    let mut doubt = false;
    // True when the solver failed to reach a consistent equation system (round cap, >8
    // disagreeing joins, or `bounds` contradiction). Benign `doubt` (where `apart` set aside a
    // disagreeing join, reset `Vars::new()`, and re-solved cleanly with `Val::Top` at the join)
    // still proves returning-path `sum`/`own` soundly, while `failed` discards `sum`/`own`
    // uniformly for every consumer (H388).
    let mut failed = false;
    // The blocks whose paths disagree about esp: one comes from a callee that doesn't return
    // and isn't known not to.
    let mut apart: BTreeSet<usize> = BTreeSet::new();
    let mut pass;
    let mut anchor;
    let mut rounds = 0;
    loop {
        pass = f.pass();
        anchor = anchors(&f.vars, &pass, &apart);
        rounds += 1;
        if rounds > 64 {
            doubt = true;
            failed = true;
            break;
        }
        let mut new = false;
        let mut wrong = None;
        for &(to, a, b) in pass.joins.iter().filter(|j| !apart.contains(&j.0)) {
            let same = match (f.vars.stack(a), f.vars.stack(b)) {
                (Some((ra, _)), Some((rb, _))) => matches!(
                    (anchor[ra as usize], anchor[rb as usize]),
                    (Anchor::One(x), Anchor::One(y)) if x == y
                ),
                _ => false,
            };
            if !same {
                continue;
            }
            match f.vars.equal(a, b) {
                Ok(n) => new |= n,
                Err(()) => wrong = wrong.or(Some(to)),
            }
        }
        if let Some(to) = wrong {
            doubt = true;
            if apart.len() < 8 {
                apart.insert(to);
                f.vars = Vars::new();
                continue;
            }
            failed = true;
        }
        // A word the function put there itself isn't the return address's.
        let unplaced = pass
            .rets
            .iter()
            .filter(|r| r.word.is_none())
            .map(|r| r.from);
        let jumps = pass.tails.iter().filter(|t| matches!(t.2, Sum::Own(_)));
        for esp in unplaced.chain(jumps.map(|t| t.1)) {
            if f.vars
                .stack(esp)
                .is_some_and(|x| x.0 != 0 && anchor[x.0 as usize] == Anchor::One(0))
            {
                new |= f.vars.equal(esp, ENTRY).unwrap_or(false);
            }
        }
        // A saved register back from a slot behind an unplaced esp: the one that holds it.
        let settled = !new;
        for r in pass.rets.iter().filter(|_| settled) {
            for k in (0..8).filter(|&k| SAVED & 1 << k != 0) {
                let Some(From::Stack(_, v, d)) = f.syms.origin(r.regs[k]) else {
                    continue;
                };
                let mut slots = r.saved.iter().filter(|s| s.1 as usize == k && s.0.0 == 0);
                let from = Val::At(Base::Stack(v), d);
                if let (Some(s), None) = (slots.next(), slots.next())
                    && f.vars
                        .stack(from)
                        .is_some_and(|x| x.0 != 0 && anchor[x.0 as usize] == Anchor::One(0))
                {
                    let to = Val::At(Base::Stack(0), s.0.1);
                    new |= f.vars.equal(from, to).unwrap_or(false);
                }
            }
        }
        if !new {
            match bounds(&mut f.vars, &pass.open) {
                Ok(n) => new = n,
                Err(()) => {
                    doubt = true;
                    failed = true;
                }
            }
        }
        if !new {
            break;
        }
    }
    let vars = &f.vars;
    let mut own = BTreeSet::new();
    let mut sum: Option<Sum> = None;
    let mut saw_moved = false;
    let mut tail_lowers = false;
    let mut ret_lowers = false;
    let mut add = |s: Sum| {
        sum = Some(match (sum, s) {
            (None, s) => s,
            (Some(a), b) if a == b => a,
            (Some(Sum::Moved(_)), Sum::Moved(_)) => Sum::Moved(None),
            _ => Sum::Unknown,
        })
    };
    for r in &pass.rets {
        if vars.placed(r.from) == Some(0) && r.word.is_none_or(|w| w == RET) {
            own.insert(r.at);
            add(match vars.placed(r.esp) {
                Some(d) => Sum::Own(d.wrapping_sub(4)),
                None => {
                    saw_moved = true;
                    Sum::Moved(None)
                }
            });
        } else if r.word == Some(RET) {
            saw_moved = true;
            add(Sum::Moved(vars.placed(r.esp).map(|d| d.wrapping_sub(4))));
        } else {
            add(Sum::Unknown);
            if r.word.is_some()
                || vars
                    .stack(r.from)
                    .is_none_or(|(v, _)| anchor[v as usize] != Anchor::One(0))
            {
                ret_lowers = true;
            }
        }
    }
    for &(at, esp, s, lowers) in &pass.tails {
        if vars.placed(esp) == Some(0) {
            own.insert(at);
            add(s);
            tail_lowers |= lowers;
        } else {
            add(Sum::Unknown);
            tail_lowers = true;
        }
    }
    if failed {
        own.clear();
        sum = Some(Sum::Unknown);
    }
    let place = |v: Val| vars.placed(v).filter(|_| !doubt);
    let mut sites = BTreeMap::new();
    for &(at, n, esp, ebp) in &pass.calls {
        let popped = n.map_or(Popped::Unknown, Popped::Proved);
        let (esp, ebp) = (place(esp), ebp.and_then(place));
        sites.insert(at, SiteOut { popped, esp, ebp });
    }
    let mut picked = vars.clone();
    if let Some(votes) = votes {
        guess(&mut picked, &pass.open, votes);
    }
    let mut shown = Vec::new();
    for o in &pass.open {
        let sure = vars.between(o.before, o.after).filter(|_| !doubt);
        if let (Some(n), Some(m)) = (sure, o.method) {
            shown.push((m, n));
        }
        let popped = match (sure, picked.between(o.before, o.after)) {
            (Some(n), _) => Popped::Proved(n),
            (_, Some(n)) if o.pops && n >= 0 => Popped::Guess(n),
            _ => Popped::Unknown,
        };
        let esp = place(o.after);
        sites.insert(
            o.at,
            SiteOut {
                popped,
                esp,
                ebp: None,
            },
        );
    }
    let sum = sum.unwrap_or(Sum::NoReturn);
    let moves = matches!(sum, Sum::Moved(None))
        || (sum == Sum::Unknown && (failed || saw_moved || tail_lowers || ret_lowers));
    let solved = Solved {
        sum,
        sites,
        own,
        kept: pass.kept,
        doubt,
        moves,
    };
    (solved, shown)
}

/// How a function in a cycle returns if its `ret`s pop its own return address: by their
/// operands.
fn by_operand(f: &mut Func) -> Sum {
    let mut out = Pass::default();
    let regs = std::array::from_fn(|k| if k == ESP { ENTRY } else { Val::Top });
    let st = Regs {
        regs,
        mem: BTreeMap::new(),
    };
    for b in 0..f.r.blocks.len() {
        let returns = f.r.blocks[b].ops.iter().any(
            |o| matches!(o, Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET),
        );
        if returns {
            f.block(b, &st, Some(&mut out));
        }
    }
    // A word the block pushed itself may be anything.
    let mut pops = out.rets.iter().map(|r| match r.word {
        None => f.vars.between(r.from, r.esp),
        Some(_) => None,
    });
    match pops.next() {
        None => Sum::Unknown,
        Some(Some(n)) if pops.all(|m| m == Some(n)) => Sum::Own(n.wrapping_sub(4)),
        _ => Sum::Unknown,
    }
}

/// Every function's cleanups. `regions`: sorted by pc, one of each; `at`: their places;
/// `cycles`: the call graph's components, callees first.
pub(super) fn solve(
    regions: &[&Region],
    at: &HashMap<u32, usize>,
    cycles: &[Vec<usize>],
    edges: &[Vec<usize>],
    outside: Outside,
) -> Vec<Solved> {
    let nothing = Solved {
        sum: Sum::Unknown,
        sites: BTreeMap::new(),
        own: BTreeSet::new(),
        kept: ALL,
        doubt: false,
        moves: false,
    };
    let mut syms = Syms::default();
    let mut sums: Vec<(Sum, u8, bool)> = vec![(Sum::Unknown, ALL, false); regions.len()];
    let mut out: Vec<Solved> = vec![nothing.clone(); regions.len()];
    let mut votes: HashMap<u32, BTreeMap<i32, u32>> = HashMap::new();
    let mut one = |v: usize,
                   sums: &[(Sum, u8, bool)],
                   what: &mut dyn FnMut(&mut Func) -> (Solved, Vec<(u32, i32)>)| {
        what(&mut Func {
            r: regions[v],
            vars: Vars::new(),
            syms: &mut syms,
            outside,
            sums: &|t| {
                at.get(&t)
                    .filter(|&&i| !regions[i].hooked)
                    .map_or((Sum::Unknown, SAVED, false), |&i| sums[i])
            },
            at,
            regions,
        })
    };
    // A chunk of a split function isn't entered at the function's entry esp: nothing is said.
    // A hooked function's replacement may have any cleanup or clobber any register.
    let whole = |v: usize| !regions[v].split && !regions[v].hooked;
    for scc in cycles {
        let cyclic = scc.len() > 1 || edges[scc[0]].contains(&scc[0]);
        for &v in scc.iter().filter(|&&v| cyclic && whole(v)) {
            let mut by = Sum::Unknown;
            one(v, &sums, &mut |f| {
                by = by_operand(f);
                (nothing.clone(), Vec::new())
            });
            sums[v] = (by, ALL, false);
        }
        let mut shown = Vec::new();
        for round in 0.. {
            let mut changed = false;
            shown.clear();
            for &v in scc.iter().filter(|&&v| whole(v)) {
                let (s, n) = one(v, &sums, &mut |f| function(f, None));
                let had = sums[v];
                let now = if round < 4 || s.sum == had.0 {
                    s.sum
                } else {
                    Sum::Unknown
                };
                sums[v] = (now, s.kept & had.1, s.moves || had.2);
                changed |= sums[v] != had;
                out[v] = Solved { sum: now, ..s };
                shown.extend(n);
            }
            if !cyclic || !changed || round > 4 + 8 * scc.len() {
                break;
            }
        }
        for (m, n) in shown {
            *votes.entry(m).or_default().entry(n).or_default() += 1;
        }
    }
    for v in 0..regions.len() {
        if out[v].sites.values().any(|s| s.popped == Popped::Unknown) {
            let (s, _) = one(v, &sums, &mut |f| function(f, Some(&votes)));
            out[v].sites = s.sites;
        }
    }
    out
}
