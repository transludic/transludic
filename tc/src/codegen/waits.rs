//! Which loops may wait for another thread (deusex-web issues 3037, 3050, 3053, 3057). LLVM knows
//! no other thread: it may read memory once and stay in a loop that nothing of its own ends, so
//! such a loop needs a barrier (func.rs barrier_heads), and when threads take turns a hand-over
//! (spin_heads).
//!
//! A loop goes without only on proof that this thread ends it, or that no memory can. It is
//! proof enough if every way round passes a test that leaves the loop and goes by
//! - a count: a value that moves by a constant (or by an amount that stays as it is), always in
//!   the same direction, against one that stays as it is or comes the other way;
//! - a scan: what is read through an address that moves so. Whatever is read there, the way
//!   ends at a page that isn't there.
//! A value stays as it is if it is made from what the loop doesn't change, or is read again from
//! the same place: it changes only if another thread changes memory. Only additions of a constant
//! move a value: one that is masked, or set back, or moves both ways, may come round to where it
//! was (a ring that is polled), and proves nothing. Nor does a list walked from pointer to
//! pointer: it may be a ring too.
//!
//! And a count against anything at all, if every way round also reads or writes memory at an
//! address that moves by the same constant each round (`p != v->end; p += 4`): whatever the bound
//! does, the count gets there, or the access to a page that isn't there. Not so a loop that only
//! a flag ends (`while (!quit) sum += *p++;`): that one counts on the flag being read.
//!
//! Without such an access, what another thread may write counts as any value, and a new one every
//! round if the loop itself stores anything that could hit it. So against a number in memory a
//! count is proof only if it moves by one, is as wide as the number and leaves when the two are
//! equal: then it ends whatever is there. An amount from memory may be 0, and is none.
//!
//! Taken for granted of values that are this thread's own: an amount isn't 0, and no step jumps
//! over the only number that the loop ends at. If one did, the loop wouldn't end natively either,
//! whatever other threads do.
//!
//! What the loop stores says nothing about how it ends (`while (p->state == BUSY) p->seen++;`),
//! nor does it matter how many instructions it has. A block that calls something is left out like
//! the code after the loop: the call has a barrier of its own (func::loops).
//!
//! Every value is an id, made from the operation and the ids of its inputs; where two ways meet
//! with different values the place holds either (`meet`). A way that is shown to end is taken
//! out, and what is left is judged again (`waits`).

use super::func::{Func, Partition, edges, near_target, pieces};
use crate::Block;
use iced_x86::{
    ConditionCode, FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess, OpKind,
    Register,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

/// A value, or a part of one, by what it is made from: the same id is the same value as long as
/// memory doesn't change. LOAD is set if memory another thread may write goes into it.
type Id = u64;
const LOAD: Id = 1;

/// The `part`th byte (for a vector register's lane the first, for all of it) of a value; id 0 is
/// a constant, `part` its value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Cell {
    id: Id,
    part: u8,
}

const fn known(byte: u8) -> Cell {
    Cell { id: 0, part: byte }
}

/// What an id is made from, as far as the proofs ask.
#[derive(Clone)]
enum Made {
    /// The bytes that make up a value.
    Whole(Vec<Cell>),
    /// What holds either of the values that come to block `.0` in place `.1`.
    Meet(u32, usize),
    /// Memory at base + index * scale + a constant.
    Load(Vec<Cell>, Vec<Cell>),
    /// The two added, or the second taken from the first (true).
    Sum(Vec<Cell>, Vec<Cell>, bool),
    /// base + index * scale + displacement.
    Lea(Vec<Cell>, Vec<Cell>, u32, i32),
    /// What a comparison or an addition of the two says.
    Compare(Id, Id),
    /// The sign of this byte, in every bit.
    Sign(Id),
    /// Any other operation on these. A value from before the loop is one on nothing.
    Op(Vec<Id>),
}

/// The places that hold a value: 8 bytes per general register, 4 lanes per xmm register, the mm
/// registers, the x87 stack from its top and the x87 status word, then each byte of the frame
/// that the loop writes.
const XMM: usize = 16 * 8;
const MM: usize = XMM + 16 * 4;
const ST: usize = MM + 8;
const STATUS: usize = ST + 8;
const SLOTS: usize = STATUS + 1;

/// What the flags come from.
#[derive(Clone, PartialEq)]
enum Flags {
    /// `cmp` of the two; `and`, `or`, `xor` and `test` set them as `cmp result,0` does.
    Cmp(Vec<Cell>, Vec<Cell>),
    /// An arithmetic result: zero and sign are its own, the rest is what the id says.
    Result(Vec<Cell>, Id),
    Other(Id),
}

#[derive(Clone, PartialEq)]
struct State {
    at: Vec<Cell>,
    flags: Flags,
}

/// What a branch goes by: two numbers it compares (and whether it is taken when they are equal,
/// if that is known), or an id.
enum Test {
    Compare(Vec<Cell>, Vec<Cell>, Option<bool>),
    Answer(Id),
}

fn reads(a: OpAccess) -> bool {
    matches!(
        a,
        OpAccess::Read | OpAccess::CondRead | OpAccess::ReadWrite | OpAccess::ReadCondWrite
    )
}

fn writes(a: OpAccess) -> bool {
    matches!(
        a,
        OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
    )
}

fn x87(i: &Instruction) -> bool {
    use iced_x86::CpuidFeature::{FPU, FPU287, FPU387};
    i.cpuid_features()
        .iter()
        .any(|f| matches!(f, FPU | FPU287 | FPU387))
}

/// The bytes of `State::at` a general register is.
fn gpr(r: Register) -> Option<std::ops::Range<usize>> {
    if !r.is_gpr() {
        return None;
    }
    let high = matches!(r, Register::AH | Register::BH | Register::CH | Register::DH);
    let at = r.full_register32().number() * 8 + high as usize;
    Some(at..at + r.size())
}

fn constant(v: &[Cell]) -> Option<u64> {
    v.iter().rev().try_fold(0u64, |n, c| {
        (c.id == 0).then_some(n.wrapping_shl(8) | c.part as u64)
    })
}

fn cells(n: u64, size: usize) -> Vec<Cell> {
    (0..size).map(|k| known((n >> (8 * k)) as u8)).collect()
}

/// Makes the ids, and keeps what each is made from.
#[derive(Default)]
struct Ids {
    made: HashMap<Id, Made>,
}

impl Ids {
    fn make(&mut self, what: impl Hash, inputs: &[Id], load: bool, made: Made) -> Id {
        let mut h = DefaultHasher::new();
        (what, inputs).hash(&mut h);
        let load = load || inputs.iter().any(|i| i & LOAD != 0);
        let id = h.finish() << 2 | 2 | load as Id;
        self.made.insert(id, made);
        id
    }

    fn new(&mut self, what: impl Hash, inputs: &[Id], load: bool) -> Id {
        self.make(what, inputs, load, Made::Op(inputs.to_vec()))
    }

    /// The value that `v`'s bytes make up.
    fn whole(&mut self, v: &[Cell]) -> Id {
        let parts: Vec<u8> = v.iter().map(|c| c.part).collect();
        let ids: Vec<Id> = v.iter().map(|c| c.id).collect();
        self.make(("whole", parts), &ids, false, Made::Whole(v.to_vec()))
    }

    /// What comparing the two says, or adding them if `what` says so.
    fn compare(&mut self, what: impl Hash, a: Id, b: Id) -> Id {
        self.make(("compare", what), &[a, b], false, Made::Compare(a, b))
    }

    fn add(&mut self, a: &[Cell], n: u64) -> Vec<Cell> {
        self.sum(Mnemonic::Add, a, &cells(n, a.len()))
    }

    fn sum(&mut self, m: Mnemonic, a: &[Cell], b: &[Cell]) -> Vec<Cell> {
        let (x, y) = (constant(a), constant(b));
        match (x, y) {
            (_, Some(0)) => a.to_vec(),
            (Some(x), Some(y)) => {
                let n = if m == Mnemonic::Add {
                    x.wrapping_add(y)
                } else {
                    x.wrapping_sub(y)
                };
                cells(n, a.len())
            }
            _ => {
                let from = [self.whole(a), self.whole(b)];
                let made = Made::Sum(a.to_vec(), b.to_vec(), m == Mnemonic::Sub);
                whole_of(self.make(m, &from, false, made), a.len())
            }
        }
    }

    /// What holds either of the values that come to block `b` in place `p`.
    fn meet(&mut self, b: u32, p: usize, load: bool) -> Cell {
        let id = self.make(("meet", b, p), &[], load, Made::Meet(b, p));
        Cell { id, part: 0 }
    }

    fn of_flags(&mut self, f: &Flags) -> Id {
        match f {
            Flags::Cmp(a, b) => {
                let (a, b) = (self.whole(a), self.whole(b));
                self.compare("cmp", a, b)
            }
            Flags::Result(_, id) | Flags::Other(id) => *id,
        }
    }

    /// `size` bytes of a new value.
    fn value(&mut self, what: impl Hash, inputs: &[Id], size: usize) -> Vec<Cell> {
        let id = self.new(what, inputs, false);
        whole_of(id, size)
    }

    /// Four bytes as a vector register's lane, and any number as an x87 register.
    fn lane(&mut self, v: &[Cell]) -> Cell {
        if constant(v) == Some(0) {
            return known(0);
        }
        let id = v[0].id;
        if id != 0
            && v.iter()
                .enumerate()
                .all(|(k, c)| c.id == id && c.part == k as u8)
        {
            return Cell { id, part: 0 };
        }
        Cell {
            id: self.whole(v),
            part: 0,
        }
    }
}

/// `mov` between general registers, memory and constants, not of a segment register.
fn gpr_or_memory(i: &Instruction) -> Option<()> {
    (i.op0_kind() == OpKind::Memory || i.op0_register().is_gpr()).then_some(())
}

fn imm(i: &Instruction) -> u64 {
    (0..i.op_count())
        .filter(|&n| {
            matches!(
                i.op_kind(n),
                OpKind::Immediate8
                    | OpKind::Immediate16
                    | OpKind::Immediate32
                    | OpKind::Immediate64
                    | OpKind::Immediate8to16
                    | OpKind::Immediate8to32
                    | OpKind::Immediate8to64
                    | OpKind::Immediate32to64
            )
        })
        .fold(0, |v, n| v << 8 ^ i.immediate(n))
}

/// The `size` bytes of value `id`.
fn whole_of(id: Id, size: usize) -> Vec<Cell> {
    (0..size as u8).map(|part| Cell { id, part }).collect()
}

/// The bytes of a lane or of an x87 register, as stored.
fn unlane(c: Cell, size: usize) -> Vec<Cell> {
    (0..size as u8)
        .map(|part| {
            if c.id == 0 {
                c
            } else {
                Cell { id: c.id, part }
            }
        })
        .collect()
}

/// Whether ebp holds the frame in a function: it is taken from esp, and nothing but a `pop` or
/// `leave` writes it otherwise. (Else [ebp+d] is memory like any other.)
fn ebp_is_frame(info: &mut InstructionInfoFactory, code: &[&Instruction]) -> bool {
    use Mnemonic::{Enter, Lea, Leave, Mov, Pop, Popa, Popad};
    let esp = |r: Register| r.full_register32() == Register::ESP;
    let ebp = |r: Register| r.full_register32() == Register::EBP;
    let mut taken = false;
    for i in code {
        let from_esp = match i.mnemonic() {
            Mov => i.op1_kind() == OpKind::Register && esp(i.op1_register()),
            Lea => esp(i.memory_base()) && i.memory_index() == Register::None,
            Enter => true,
            Pop | Popa | Popad | Leave => continue,
            _ => false,
        };
        let used = info.info(i).used_registers();
        if used.iter().any(|u| writes(u.access()) && ebp(u.register())) {
            if !from_esp {
                return false;
            }
            taken = true;
        }
    }
    taken
}

/// A byte of the frame: its base register and displacement.
type Slot = (Register, u64);

/// What a proof may take for granted besides, only to say what a loop lacks (`Waits::why`).
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Loose {
    /// Less than `Nothing`: a moving access proves nothing.
    Strict,
    Nothing,
    /// A number in memory holds still, whatever this loop stores, and no count misses it.
    Bounds,
    /// And every list ends.
    Lists,
}

/// One function's loops, judged one at a time (`waits`).
pub(super) struct Waits<'a> {
    module: &'a crate::Module,
    code: BTreeMap<u32, &'a [crate::Instr]>,
    part: &'a Partition,
    info: InstructionInfoFactory,
    /// Whether ebp holds the frame (ebp_is_frame), once asked for.
    frame: Option<bool>,
    ids: Ids,
    /// The frame registers the loop writes: what they address is no slot then.
    moved: Vec<Register>,
    /// The frame bytes the loop writes, by their place in State::at after SLOTS.
    slots: HashMap<Slot, usize>,
}

type Edge = (u32, u32);

/// The base, the index and its scale.
type Address = (Vec<Cell>, Vec<Cell>, i64);

/// The blocks of `edges` that lie on a way from `head` back to it.
fn round(head: u32, edges: &BTreeSet<Edge>) -> BTreeSet<u32> {
    let reach = |back: bool| {
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &(a, b) in edges {
            let (a, b) = if back { (b, a) } else { (a, b) };
            next.entry(a).or_default().push(b);
        }
        let mut seen = BTreeSet::new();
        let mut todo = next.get(&head).cloned().unwrap_or_default();
        while let Some(b) = todo.pop() {
            if seen.insert(b) {
                todo.extend(next.get(&b).into_iter().flatten());
            }
        }
        seen
    };
    &reach(false) & &reach(true)
}

/// The blocks that come before each.
fn back(edges: &BTreeSet<Edge>) -> BTreeMap<u32, Vec<u32>> {
    let mut from: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(a, b) in edges {
        from.entry(b).or_default().push(a);
    }
    from
}

impl<'a> Waits<'a> {
    pub(super) fn new(
        module: &'a crate::Module,
        f: &Func,
        part: &'a Partition,
        blocks: &'a HashMap<u32, Block>,
    ) -> Waits<'a> {
        Waits {
            module,
            code: pieces(f, blocks),
            part,
            info: InstructionInfoFactory::new(),
            frame: None,
            ids: Ids::default(),
            moved: Vec::new(),
            slots: HashMap::new(),
        }
    }

    fn code(&self, b: u32) -> &'a [crate::Instr] {
        self.code.get(&b).copied().unwrap_or(&[])
    }

    fn next(&self, b: u32) -> Vec<u32> {
        let mut to = edges(self.code(b), &self.part.jump_targets).0;
        to.sort();
        to.dedup();
        to
    }

    /// Whether block `b` calls nothing.
    fn quiet(&self, b: u32) -> bool {
        let calls = |i: &crate::Instr| {
            matches!(
                i.iced.flow_control(),
                FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
            )
        };
        !self.code(b).is_empty() && !self.code(b).iter().any(calls)
    }

    fn is_frame(&mut self, r: Register) -> bool {
        let r = r.full_register32();
        let holds = match r {
            Register::ESP => true,
            Register::EBP => {
                if self.frame.is_none() {
                    let code = self.code.values().flat_map(|is| is.iter());
                    let code: Vec<&Instruction> = code.map(|i| &i.iced).collect();
                    self.frame = Some(ebp_is_frame(&mut self.info, &code));
                }
                self.frame == Some(true)
            }
            _ => false,
        };
        holds && !self.moved.contains(&r)
    }

    /// The frame slot that `i`'s memory operand is, if it is one: [esp+d], or [ebp+d] where ebp
    /// holds the frame.
    fn slot(&mut self, i: &Instruction) -> Option<Slot> {
        (self.is_frame(i.memory_base())
            && i.memory_index() == Register::None
            && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory))
        .then(|| (i.memory_base().full_register32(), i.memory_displacement64()))
    }

    /// Whether `i`'s memory operand is a constant: at an address of its own, in a section no
    /// thread writes.
    fn fixed(&self, i: &Instruction) -> bool {
        let crate::Module::Windows(m) = self.module else {
            return false;
        };
        let at = i.memory_displacement32();
        i.memory_base() == Register::None
            && i.memory_index() == Register::None
            && !matches!(i.memory_segment(), Register::FS | Register::GS)
            && at.wrapping_sub(m.image_base) < m.image_size
            && !m.writable.iter().any(|r| r.contains(&at))
    }

    /// Whether the loop at `head` may wait for another thread: nothing shows that this thread
    /// ends it, or that no memory can.
    pub(super) fn waits(&mut self, head: u32) -> bool {
        self.judge(head, Loose::Nothing)
    }

    /// Whether only an access that moves shows that the loop ends (`Proof::ends`).
    pub(super) fn by_access(&mut self, head: u32) -> bool {
        self.judge(head, Loose::Strict) && !self.judge(head, Loose::Nothing)
    }

    /// What a loop that may wait would need to be shown to end, for the list of loops: that what
    /// its count goes to holds still (`bound`), that the list it walks ends (`list`), or more.
    pub(super) fn why(&mut self, head: u32) -> &'static str {
        if !self.judge(head, Loose::Bounds) {
            "wait_bound"
        } else if !self.judge(head, Loose::Lists) {
            "wait_list"
        } else {
            "wait"
        }
    }

    fn judge(&mut self, head: u32, loose: Loose) -> bool {
        // The ways round: the blocks from `head` on that lie between it and a jump back to it.
        let mut edges = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo = vec![head];
        while let Some(b) = todo.pop() {
            if b < head || !seen.insert(b) || !self.code.contains_key(&b) || !self.quiet(b) {
                continue;
            }
            for t in self.next(b) {
                edges.insert((b, t));
                todo.push(t);
            }
        }
        self.ids.made.clear();
        self.slots.clear();
        self.moved.clear();
        let code: Vec<&Instruction> = round(head, &edges)
            .iter()
            .flat_map(|&b| self.code(b))
            .map(|i| &i.iced)
            .collect();
        for i in &code {
            let used = self.info.info(i).used_registers();
            for r in used.iter().filter(|u| writes(u.access())) {
                let r = r.register().full_register32();
                if matches!(r, Register::ESP | Register::EBP) && !self.moved.contains(&r) {
                    self.moved.push(r);
                }
            }
        }
        // Whether it stores anything but frame slots.
        let mut stores = false;
        for i in code {
            let Some((base, at)) = self.slot(i) else {
                let memory = self.info.info(i).used_memory();
                stores |= !i.is_stack_instruction() && memory.iter().any(|m| writes(m.access()));
                continue;
            };
            for m in self.info.info(i).used_memory() {
                for k in 0..m.memory_size().size() as u64 {
                    if writes(m.access()) {
                        let n = self.slots.len();
                        self.slots.entry((base, at.wrapping_add(k))).or_insert(n);
                    }
                }
            }
        }
        // The ways that are left after those shown to end. A loop that goes on for ever stays on
        // them from some round on.
        loop {
            let on = round(head, &edges);
            edges.retain(|(a, b)| on.contains(a) && on.contains(b));
            if edges.is_empty() {
                return false;
            }
            let from = back(&edges);
            let (before, after) = self.settle(head, &edges, &from);
            // Whether every way round has an access that moves, once it is asked for.
            let mut access = (loose == Loose::Strict).then_some(false);
            let (mut load, mut exits) = (false, false);
            let mut ends = BTreeSet::new();
            let parts = (head, &from, &after, stores, loose);
            for &b in &on {
                let to = self.next(b);
                let Some(last) = self.code(b).last().filter(|_| to.len() != 1) else {
                    continue;
                };
                let test = self.test(&last.iced, &after[&b]);
                load |= match &test {
                    Test::Compare(x, y, _) => x.iter().chain(y).any(|c| c.id & LOAD != 0),
                    Test::Answer(id) => id & LOAD != 0,
                };
                if to.iter().all(|&t| edges.contains(&(b, t))) && !to.is_empty() {
                    continue;
                }
                exits = true;
                // Whether it leaves when the two are equal.
                let taken = near_target(&last.iced);
                let equal = match &test {
                    Test::Compare(_, _, Some(e)) if to.len() == 2 => to
                        .iter()
                        .any(|&t| (Some(t) == taken) == *e && !edges.contains(&(b, t))),
                    _ => false,
                };
                let proof = Proof::new(parts, &self.ids.made);
                let mut ends_here = proof.ends(&test, equal);
                if !ends_here
                    && let Test::Compare(x, y, _) = &test
                    && [x, y]
                        .iter()
                        .any(|v| proof.moves(&proof.narrow(v)).is_some())
                {
                    ends_here = access.unwrap_or_else(|| {
                        let memory = self.accesses(&on, &before);
                        let proof = Proof::new(parts, &self.ids.made);
                        let still: BTreeSet<Edge> = edges
                            .iter()
                            .copied()
                            .filter(|(b, _)| !memory[b].iter().any(|at| proof.runs(at)))
                            .collect();
                        round(head, &still).is_empty()
                    });
                    access = Some(ends_here);
                }
                if ends_here {
                    ends.insert(b);
                }
            }
            if ends.is_empty() {
                // Only memory, or what another thread does to this one, ends it.
                return load || !exits;
            }
            edges.retain(|(a, b)| !ends.contains(a) && !ends.contains(b));
        }
    }

    /// The base, index and scale of each access to memory that each block always makes.
    fn accesses(
        &mut self,
        on: &BTreeSet<u32>,
        before: &BTreeMap<u32, State>,
    ) -> BTreeMap<u32, Vec<Address>> {
        let mut all = BTreeMap::new();
        for &b in on {
            let mut state = before[&b].clone();
            let mut here = Vec::new();
            for i in self.code(b) {
                for m in self.info.info(&i.iced).used_memory() {
                    if matches!(
                        m.access(),
                        OpAccess::Read
                            | OpAccess::Write
                            | OpAccess::ReadWrite
                            | OpAccess::ReadCondWrite
                    ) {
                        let [base, index] = [m.base(), m.index()].map(|r| match gpr(r) {
                            Some(at) => state.at[at].to_vec(),
                            None => Vec::new(),
                        });
                        here.push((base, index, m.scale() as i64));
                    }
                }
                self.step(&i.iced, &mut state);
            }
            all.insert(b, here);
        }
        all
    }

    /// The state before and after each block of the loop that `edges` make, after any number of
    /// rounds. LOAD goes with what meets.
    fn settle(
        &mut self,
        head: u32,
        edges: &BTreeSet<Edge>,
        from: &BTreeMap<u32, Vec<u32>>,
    ) -> (BTreeMap<u32, State>, BTreeMap<u32, State>) {
        let start = self.start();
        let flags = start.at.len();
        let mut first = start;
        for (p, c) in first.at.iter_mut().enumerate() {
            *c = self.ids.meet(head, p, c.id & LOAD != 0);
        }
        first.flags = Flags::Other(self.ids.meet(head, flags, false).id);
        let mut before = BTreeMap::from([(head, first)]);
        let mut after: BTreeMap<u32, State> = BTreeMap::new();
        let mut todo = BTreeSet::from([head]);
        while let Some(b) = todo.pop_first() {
            let mut state = before[&b].clone();
            for i in self.code(b) {
                self.step(&i.iced, &mut state);
            }
            for &(_, t) in edges.range((b, 0)..=(b, u32::MAX)) {
                let Some(to) = before.get_mut(&t) else {
                    before.insert(t, state.clone());
                    todo.insert(t);
                    continue;
                };
                if t != head && from[&t].len() == 1 {
                    if *to != state {
                        *to = state.clone();
                        todo.insert(t);
                    }
                    continue;
                }
                let mut changed = false;
                for (p, (to, from)) in to.at.iter_mut().zip(&state.at).enumerate() {
                    if to != from {
                        let load = (to.id | from.id) & LOAD != 0;
                        let met = self.ids.meet(t, p, load);
                        changed |= *to != met;
                        *to = met;
                    }
                }
                if to.flags != state.flags {
                    let from = [
                        self.ids.of_flags(&to.flags),
                        self.ids.of_flags(&state.flags),
                    ];
                    let load = (from[0] | from[1]) & LOAD != 0;
                    let met = Flags::Other(self.ids.meet(t, flags, load).id);
                    changed |= to.flags != met;
                    to.flags = met;
                }
                if changed {
                    todo.insert(t);
                }
            }
            after.insert(b, state);
        }
        (before, after)
    }

    fn start(&mut self) -> State {
        let ids = &mut self.ids;
        let mut at: Vec<Cell> = (0..SLOTS + self.slots.len())
            .map(|p| Cell {
                id: ids.new(("start", p), &[], false),
                part: 0,
            })
            .collect();
        for (&(base, d), &n) in &self.slots {
            let base = gpr(base).unwrap();
            let base = ids.whole(&at[base]);
            at[SLOTS + n] = Cell {
                id: ids.new(("load", Register::None, d, 1u32), &[base, 0], true),
                part: 0,
            };
        }
        State {
            at,
            flags: Flags::Other(ids.new("start flags", &[], false)),
        }
    }

    /// The base and the index of `i`'s memory operand.
    fn address(&self, i: &Instruction, s: &State) -> [Vec<Cell>; 2] {
        [i.memory_base(), i.memory_index()].map(|r| match gpr(r) {
            Some(at) => s.at[at].to_vec(),
            None => Vec::new(),
        })
    }

    /// `size` bytes at `i`'s memory operand.
    fn memory(&mut self, i: &Instruction, size: usize, s: &State) -> Vec<Cell> {
        let slot = self.slot(i);
        let [base, index] = self.address(i, s);
        let address = [self.ids.whole(&base), self.ids.whole(&index)];
        let segment = match i.memory_segment() {
            r @ (Register::FS | Register::GS) => r,
            _ => Register::None,
        };
        let load = !self.fixed(i);
        let at = match i.memory_displacement64() {
            d if i.is_ip_rel_memory_operand() => (d, 0),
            d => (d, i.memory_index_scale()),
        };
        (0..size as u64)
            .map(|k| {
                let d = at.0.wrapping_add(k);
                if let Some((r, _)) = slot
                    && let Some(n) = self.slots.get(&(r, d))
                {
                    return s.at[SLOTS + n];
                }
                Cell {
                    id: self.ids.make(
                        ("load", segment, d, at.1),
                        &address,
                        load,
                        Made::Load(base.clone(), index.clone()),
                    ),
                    part: 0,
                }
            })
            .collect()
    }

    /// Operand `n` of up to 8 bytes: a general register, memory or a constant, as `size` bytes.
    fn operand(&mut self, i: &Instruction, n: u32, size: usize, s: &State) -> Option<Vec<Cell>> {
        Some(match i.op_kind(n) {
            OpKind::Register => s.at[gpr(i.op_register(n))?].to_vec(),
            OpKind::Memory => {
                let size = i.memory_size().size();
                if !(1..=8).contains(&size) {
                    return None;
                }
                self.memory(i, size, s)
            }
            OpKind::Immediate8
            | OpKind::Immediate16
            | OpKind::Immediate32
            | OpKind::Immediate64
            | OpKind::Immediate8to16
            | OpKind::Immediate8to32
            | OpKind::Immediate8to64
            | OpKind::Immediate32to64 => cells(i.immediate(n), size),
            _ => return None,
        })
    }

    /// Writes operand `n`. Memory that isn't a slot of the loop's is not kept: read again, it is
    /// what another thread left there.
    fn put(&mut self, i: &Instruction, n: u32, v: &[Cell], s: &mut State) {
        match i.op_kind(n) {
            OpKind::Register => {
                if let Some(at) = gpr(i.op_register(n)) {
                    s.at[at.clone()].copy_from_slice(v);
                    if v.len() == 4 {
                        s.at[at.end..at.end + 4].fill(known(0));
                    }
                }
            }
            OpKind::Memory => self.store(i, v, s),
            _ => {}
        }
    }

    fn store(&mut self, i: &Instruction, v: &[Cell], s: &mut State) {
        if let Some((r, d)) = self.slot(i) {
            for (k, c) in v.iter().enumerate() {
                if let Some(n) = self.slots.get(&(r, d.wrapping_add(k as u64))) {
                    s.at[SLOTS + n] = *c;
                }
            }
        }
    }

    /// The state after `i`.
    fn step(&mut self, i: &Instruction, s: &mut State) {
        if matches!(
            i.mnemonic(),
            Mnemonic::Loop | Mnemonic::Loope | Mnemonic::Loopne
        ) {
            let count = gpr(Register::ECX).unwrap();
            let v = self.sum(Mnemonic::Sub, &s.at[count.clone()], &cells(1, count.len()));
            s.at[count].copy_from_slice(&v);
            return;
        }
        if i.flow_control() != FlowControl::Next {
            return;
        }
        if x87(i) {
            return self.float(i, s);
        }
        if self.string(i, s).is_none()
            && self.integer(i, s).is_none()
            && self.vector(i, s).is_none()
        {
            self.other(i, s);
        }
    }

    /// A string instruction that isn't repeated: esi and edi move by the size of what is there.
    /// (Backwards if the direction flag is set, which no loop changes on its way.)
    fn string(&mut self, i: &Instruction, s: &mut State) -> Option<()> {
        use Mnemonic::*;
        if !i.is_string_instruction() || i.has_rep_prefix() || i.has_repne_prefix() {
            return None;
        }
        let size = i.memory_size().size();
        let (si, di) = match i.mnemonic() {
            Lodsb | Lodsw | Lodsd | Lodsq => (true, false),
            Stosb | Stosw | Stosd | Stosq | Scasb | Scasw | Scasd | Scasq => (false, true),
            Movsb | Movsw | Movsd | Movsq | Cmpsb | Cmpsw | Cmpsd | Cmpsq => (true, true),
            _ => return None,
        };
        let mut read = |r: Register, ids: &mut Ids| -> Vec<Cell> {
            let at = gpr(r).unwrap();
            let base = s.at[at.clone()].to_vec();
            let address = [ids.whole(&base)];
            let made = Made::Load(base.clone(), Vec::new());
            let v = ids.make(("string", size), &address, true, made);
            let next = ids.add(&base, size as u64);
            s.at[at].copy_from_slice(&next);
            whole_of(v, size)
        };
        let a = si.then(|| read(Register::ESI, &mut self.ids));
        let b = di.then(|| read(Register::EDI, &mut self.ids));
        match (i.mnemonic(), a, b) {
            (Lodsb | Lodsw | Lodsd | Lodsq, Some(a), _) => s.at[..size].copy_from_slice(&a),
            (Scasb | Scasw | Scasd | Scasq, _, Some(b)) => {
                s.flags = Flags::Cmp(s.at[..size].to_vec(), b);
            }
            (Cmpsb | Cmpsw | Cmpsd | Cmpsq, Some(a), Some(b)) => s.flags = Flags::Cmp(a, b),
            _ => {}
        }
        Some(())
    }

    /// The integer instructions whose result says more than that it is a new value.
    fn integer(&mut self, i: &Instruction, s: &mut State) -> Option<()> {
        use Mnemonic::*;
        let m = i.mnemonic();
        let size = match i.op_count() {
            0 => return if m == Nop { Some(()) } else { None },
            _ if i.op0_kind() == OpKind::Register => i.op0_register().size(),
            _ => i.memory_size().size(),
        };
        match m {
            Nop | Pause => {}
            Mov => {
                let v = self.operand(i, 1, size, s)?;
                gpr_or_memory(i)?;
                self.put(i, 0, &v, s);
            }
            Movzx | Movsx | Movsxd => {
                let mut v = self.operand(i, 1, size, s)?;
                let top = *v.last()?;
                let sign = match top.id {
                    _ if m == Movzx => known(0),
                    0 => known(if top.part >= 0x80 { 0xff } else { 0 }),
                    id => Cell {
                        id: self
                            .ids
                            .make(("sign", top.part), &[id], false, Made::Sign(id)),
                        part: 0,
                    },
                };
                v.resize(size, sign);
                self.put(i, 0, &v, s);
            }
            Lea => {
                let base = gpr(i.memory_base());
                let v = if i.memory_index() == Register::None
                    && i.memory_displacement64() == 0
                    && base.as_ref().is_some_and(|b| b.len() == size)
                {
                    s.at[base?].to_vec()
                } else {
                    let [base, index] = self.address(i, s);
                    let from = [self.ids.whole(&base), self.ids.whole(&index)];
                    let (d, scale) = (i.memory_displacement64(), i.memory_index_scale());
                    let made = Made::Lea(base, index, scale, d as i32);
                    let id = self.ids.make(("lea", d, scale), &from, false, made);
                    whole_of(id, size)
                };
                self.put(i, 0, &v, s);
            }
            Xchg => {
                let (a, b) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                self.put(i, 0, &b, s);
                self.put(i, 1, &a, s);
            }
            Cmpxchg => {
                // Either way the accumulator then holds what was there.
                let (old, new) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                let acc = s.at[..size].to_vec();
                s.flags = Flags::Cmp(acc.clone(), old.clone());
                let from = [&acc, &old, &new].map(|v| self.ids.whole(v));
                let kept = self.ids.value("cmpxchg", &from, size);
                self.put(i, 0, &kept, s);
                s.at[..size].copy_from_slice(&old);
            }
            And | Or | Xor | Test => {
                let (a, b) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                let v: Vec<Cell> = a
                    .iter()
                    .zip(&b)
                    .map(|(&a, &b)| self.bits(m, a, b))
                    .collect();
                s.flags = Flags::Cmp(v.clone(), cells(0, size));
                if m != Test {
                    self.put(i, 0, &v, s);
                }
            }
            Cmp | Sub => {
                let (a, b) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                if m == Sub {
                    let v = if a == b {
                        cells(0, size)
                    } else {
                        self.sum(m, &a, &b)
                    };
                    self.put(i, 0, &v, s);
                }
                s.flags = Flags::Cmp(a, b);
            }
            Neg => {
                let a = self.operand(i, 0, size, s)?;
                let v = self.sum(Sub, &cells(0, size), &a);
                self.put(i, 0, &v, s);
                s.flags = Flags::Cmp(cells(0, size), a);
            }
            Add | Inc | Dec => {
                let a = self.operand(i, 0, size, s)?;
                let (how, b) = match m {
                    Add => (Add, self.operand(i, 1, size, s)?),
                    Inc => (Add, cells(1, size)),
                    _ => (Sub, cells(1, size)),
                };
                let v = self.sum(how, &a, &b);
                // `inc` and `dec` leave the carry as it was.
                let (x, y) = (self.ids.whole(&a), self.ids.whole(&b));
                let carry = match m {
                    Add => 0,
                    _ => self.ids.of_flags(&s.flags),
                };
                let id = self.ids.compare((how, carry), x, y);
                self.put(i, 0, &v, s);
                s.flags = Flags::Result(v, id);
            }
            Shl | Imul
                if i.op0_kind() == OpKind::Register
                    && i.op_count() > 1
                    && constant(&self.operand(i, i.op_count() - 1, size, s)?).is_some() =>
            {
                let n = constant(&self.operand(i, i.op_count() - 1, size, s)?)? as i32;
                let by = match m {
                    Shl => 1i32.wrapping_shl(n as u32),
                    _ => n,
                };
                let a = self.operand(i, i.op_count() - 2, size, s)?;
                let from = self.ids.whole(&a);
                let made = Made::Lea(Vec::new(), a, by.max(0) as u32, 0);
                let id = self.ids.make((m, by), &[from], false, made);
                let v = whole_of(id, size);
                self.put(i, 0, &v, s);
                s.flags = Flags::Result(v, self.ids.new("flags", &[id], false));
            }
            Sbb if i.op0_kind() == OpKind::Register
                && i.op1_kind() == OpKind::Register
                && i.op0_register() == i.op1_register() =>
            {
                // The carry in every bit.
                let byte = match &s.flags {
                    Flags::Cmp(a, b) if constant(b) == Some(0) || a == b => known(0),
                    f => {
                        let f = f.clone();
                        let from = self.ids.of_flags(&f);
                        Cell {
                            id: self.ids.new("carry", &[from], false),
                            part: 0,
                        }
                    }
                };
                let v = vec![byte; size];
                let id = self.ids.whole(&v);
                self.put(i, 0, &v, s);
                s.flags = Flags::Result(v, id);
            }
            Sahf => {
                let id = self.ids.new("sahf", &[s.at[1].id], false);
                let id = self.ids.new(("part", s.at[1].part), &[id], false);
                s.flags = Flags::Other(id);
            }
            _ if i.condition_code() != ConditionCode::None && i.op_count() == 2 => {
                // cmov
                let (a, b) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                let flags = self.ids.of_flags(&s.flags);
                let cc = i.condition_code() as u32;
                let v: Vec<Cell> = a
                    .iter()
                    .zip(&b)
                    .map(|(a, b)| {
                        let what = ("cmov", cc, a.part, b.part);
                        Cell {
                            id: self.ids.new(what, &[a.id, b.id, flags], false),
                            part: 0,
                        }
                    })
                    .collect();
                self.put(i, 0, &v, s);
            }
            _ => return None,
        }
        Some(())
    }

    fn bits(&mut self, m: Mnemonic, a: Cell, b: Cell) -> Cell {
        use Mnemonic::{Or, Xor};
        let (a, b) = if a.id == 0 { (b, a) } else { (a, b) };
        match (m, a, b) {
            (Xor, a, b) if a == b => known(0),
            (_, a, b) if a == b => a,
            (Xor, Cell { id: 0, part: a }, Cell { id: 0, part: b }) => known(a ^ b),
            (Or, Cell { id: 0, part: a }, Cell { id: 0, part: b }) => known(a | b),
            (_, Cell { id: 0, part: a }, Cell { id: 0, part: b }) => known(a & b),
            (Or | Xor, a, Cell { id: 0, part: 0 }) => a,
            (Or, _, Cell { id: 0, part: 0xff }) => known(0xff),
            (Xor, ..) | (Or, ..) => self.byte(m, a, b),
            (_, _, Cell { id: 0, part: 0 }) => known(0),
            (_, a, Cell { id: 0, part: 0xff }) => a,
            _ => self.byte(Mnemonic::And, a, b),
        }
    }

    fn byte(&mut self, m: Mnemonic, a: Cell, b: Cell) -> Cell {
        Cell {
            id: self.ids.new((m, a.part, b.part), &[a.id, b.id], false),
            part: 0,
        }
    }

    fn sum(&mut self, m: Mnemonic, a: &[Cell], b: &[Cell]) -> Vec<Cell> {
        self.ids.sum(m, a, b)
    }

    /// SSE moves and scalar arithmetic: what they leave of the old value, they leave.
    fn vector(&mut self, i: &Instruction, s: &mut State) -> Option<()> {
        use Mnemonic::*;
        let m = i.mnemonic();
        if i.op_count() == 0 {
            return None;
        }
        let xmm = |n: u32| {
            let r = i.op_register(n);
            (i.op_kind(n) == OpKind::Register && r.is_xmm()).then(|| XMM + r.number() % 16 * 4)
        };
        let memory = |n: u32| i.op_kind(n) == OpKind::Memory;
        let lanes = i.memory_size().size() / 4;
        let moves = matches!(
            m,
            Movss | Movsd | Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Movd | Movq
        );
        if moves && xmm(0).is_some() && memory(1) {
            let v = self.memory(i, lanes * 4, s);
            let mut to: Vec<Cell> = v.chunks(4).map(|v| self.ids.lane(v)).collect();
            to.resize(4, known(0));
            s.at[xmm(0)?..][..4].copy_from_slice(&to);
            return Some(());
        }
        if moves && xmm(1).is_some() && memory(0) {
            let v: Vec<Cell> = s.at[xmm(1)?..][..lanes]
                .iter()
                .flat_map(|&c| unlane(c, 4))
                .collect();
            self.store(i, &v, s);
            return Some(());
        }
        if matches!(m, Comiss | Ucomiss | Comisd | Ucomisd) {
            let n = if matches!(m, Comiss | Ucomiss) { 1 } else { 2 };
            let (a, b) = (self.lanes(i, 0, n, s)?, self.lanes(i, 1, n, s)?);
            s.flags = Flags::Other(self.ids.compare("comis", a, b));
            return Some(());
        }
        let to = xmm(0)?;
        if moves && let Some(of) = xmm(1) {
            let n = match m {
                Movss => 1,
                Movsd | Movq => 2,
                _ => 4,
            };
            s.at.copy_within(of..of + n, to);
            if m == Movq {
                s.at[to + 2..to + 4].fill(known(0));
            }
            return Some(());
        }
        if matches!(m, Xorps | Xorpd | Pxor) && xmm(0) == xmm(1) {
            s.at[to..to + 4].fill(known(0));
            return Some(());
        }
        // (lanes of the result, lanes of the source, whether the old value goes into it)
        let (n, of, old) = match m {
            Addss | Subss | Mulss | Divss | Minss | Maxss | Cmpss => (1, 1, true),
            Addsd | Subsd | Mulsd | Divsd | Minsd | Maxsd => (2, 2, true),
            Sqrtss | Rcpss | Rsqrtss => (1, 1, false),
            Sqrtsd => (2, 2, false),
            Cvtss2sd => (2, 1, false),
            Cvtsd2ss => (1, 2, false),
            Cvtsi2ss => (1, 0, false),
            Cvtsi2sd => (2, 0, false),
            _ => return None,
        };
        let from = if of == 0 {
            let v = self.operand(i, 1, 4, s)?;
            self.ids.whole(&v)
        } else {
            self.lanes(i, 1, of, s)?
        };
        let before = if old { self.lanes(i, 0, n, s)? } else { 0 };
        let what = (i.code(), i.op_count() > 2 && m == Cmpss, imm(i));
        let v = self.ids.value(what, &[before, from], n);
        for (k, c) in v.iter().enumerate() {
            s.at[to + k] = Cell {
                id: self.ids.new(("lane", c.part), &[c.id], false),
                part: 0,
            };
        }
        Some(())
    }

    /// The first `n` lanes of operand `op`, an xmm register or memory.
    fn lanes(&mut self, i: &Instruction, op: u32, n: usize, s: &State) -> Option<Id> {
        let v: Vec<Cell> = match i.op_kind(op) {
            OpKind::Register if i.op_register(op).is_xmm() => {
                s.at[XMM + i.op_register(op).number() % 16 * 4..][..n].to_vec()
            }
            OpKind::Memory => {
                let v = self.memory(i, n * 4, s);
                v.chunks(4).map(|v| self.ids.lane(v)).collect()
            }
            _ => return None,
        };
        Some(self.ids.whole(&v))
    }

    /// x87 code: the stack from its top. What is pushed out at the bottom is lost.
    fn float(&mut self, i: &Instruction, s: &mut State) {
        use Mnemonic::*;
        let m = i.mnemonic();
        let st = |n: u32| {
            (n < i.op_count() && i.op_kind(n) == OpKind::Register && i.op_register(n).is_st())
                .then(|| ST + i.op_register(n).number())
        };
        let memory = (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory);
        let from = if memory {
            let v = self.memory(i, i.memory_size().size(), s);
            if v.is_empty() {
                known(0)
            } else {
                self.ids.lane(&v)
            }
        } else {
            known(0)
        };
        let moved = i.fpu_stack_increment_info().increment();
        match m {
            Fxch => s.at.swap(ST, st(1).or(st(0)).unwrap_or(ST + 1)),
            Fst | Fstp if memory => {
                let v = unlane(s.at[ST], i.memory_size().size());
                self.store(i, &v, s);
            }
            Fst | Fstp => s.at[st(0).unwrap_or(ST)] = s.at[ST],
            Fist | Fistp | Fisttp | Fbstp | Fnstcw | Fstcw => {
                let top = if matches!(m, Fnstcw | Fstcw) {
                    0
                } else {
                    s.at[ST].id
                };
                let v = self.ids.value(i.code(), &[top], i.memory_size().size());
                self.store(i, &v, s);
            }
            Fnstsw | Fstsw => {
                let v = unlane(s.at[STATUS], 2);
                if memory {
                    self.store(i, &v, s);
                } else {
                    s.at[..2].copy_from_slice(&v);
                }
            }
            Fcom | Fcomp | Fcompp | Fucom | Fucomp | Fucompp | Ficom | Ficomp | Ftst | Fxam
            | Fcomi | Fcomip | Fucomi | Fucomip => {
                let other = match m {
                    Ftst | Fxam => known(0),
                    _ if memory => from,
                    _ => s.at[st(1).or(st(0)).unwrap_or(ST + 1)],
                };
                let kind = match m {
                    Ftst => 1,
                    Fxam => 2,
                    _ => 0,
                };
                let id = self.ids.compare(("fcom", kind), s.at[ST].id, other.id);
                if matches!(m, Fcomi | Fcomip | Fucomi | Fucomip) {
                    s.flags = Flags::Other(id);
                } else {
                    s.at[STATUS] = Cell { id, part: 0 };
                }
            }
            Fnclex | Fclex | Fldcw | Fnop | Wait | Ffree | Fincstp | Fdecstp => {}
            _ if moved < 0 => {
                // A push: the value loaded, a copy, or a result with one more.
                let v = match m {
                    Fld if memory => from,
                    Fld => s.at[st(0).unwrap_or(ST)],
                    Fsincos | Fptan | Fxtract => {
                        let top = s.at[ST].id;
                        s.at[ST].id = self.ids.new((i.code(), 1), &[top], false);
                        Cell {
                            id: self.ids.new((i.code(), 0), &[top], false),
                            part: 0,
                        }
                    }
                    _ => Cell {
                        id: self.ids.new(i.code(), &[from.id], false),
                        part: 0,
                    },
                };
                s.at.copy_within(ST..ST + 7, ST + 1);
                s.at[ST] = v;
                return;
            }
            _ => {
                // Arithmetic, on the stack's top and the operand, the next one if there is none.
                let to = st(0).unwrap_or(if moved > 0 { ST + 1 } else { ST });
                let other = match (memory, st(1)) {
                    (true, _) => from,
                    (_, Some(n)) if n != to => s.at[n],
                    _ if to != ST => s.at[ST],
                    _ => s.at[ST + 1],
                };
                let inputs = [s.at[to].id, other.id];
                s.at[to] = Cell {
                    id: self.ids.new(i.code(), &inputs, false),
                    part: 0,
                };
                if matches!(m, Fprem | Fprem1) {
                    s.at[STATUS] = Cell {
                        id: self.ids.new(("status", i.code()), &inputs, false),
                        part: 0,
                    };
                }
            }
        }
        for _ in 0..moved.max(0) {
            s.at.copy_within(ST + 1..ST + 8, ST);
            s.at[ST + 7] = known(0);
        }
    }

    /// Any other instruction: a new value, made from all it reads, wherever it writes.
    fn other(&mut self, i: &Instruction, s: &mut State) {
        let info = self.info.info(i);
        let used: Vec<(Register, OpAccess)> = info
            .used_registers()
            .iter()
            .map(|u| (u.register(), u.access()))
            .collect();
        let memory: Vec<(usize, OpAccess)> = info
            .used_memory()
            .iter()
            .map(|m| (m.memory_size().size(), m.access()))
            .collect();
        let place = |r: Register| {
            if r.is_xmm() {
                let at = XMM + r.number() % 16 * 4;
                Some(at..at + 4)
            } else if r.is_mm() {
                let at = MM + r.number();
                Some(at..at + 1)
            } else {
                gpr(r)
            }
        };
        let mut from: Vec<Id> = Vec::new();
        for (r, a) in &used {
            if reads(*a)
                && let Some(at) = place(*r)
            {
                from.push(self.ids.whole(&s.at[at]));
            }
        }
        if i.rflags_read() != 0 {
            from.push(self.ids.of_flags(&s.flags));
        }
        let mut load = false;
        for (size, a) in &memory {
            if reads(*a) {
                if (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory) {
                    let v = self.memory(i, *size, s);
                    from.push(self.ids.whole(&v));
                } else {
                    // A string instruction: its addresses are among the registers.
                    load = true;
                }
            }
        }
        let id = self.ids.new((i.code(), imm(i)), &from, load);
        for (r, a) in &used {
            let Some(at) = place(*r).filter(|_| writes(*a)) else {
                continue;
            };
            let maybe = matches!(a, OpAccess::CondWrite | OpAccess::ReadCondWrite);
            for (k, p) in at.clone().enumerate() {
                let old = s.at[p];
                let what = ("part", *r as u32, k, maybe, old.part);
                let kept = if maybe { old.id } else { 0 };
                s.at[p] = Cell {
                    id: self.ids.new(what, &[kept, id], false),
                    part: 0,
                };
            }
            if r.is_gpr32() {
                s.at[at.end..at.end + 4].fill(known(0));
            }
        }
        if i.rflags_modified() != 0 {
            s.flags = Flags::Other(self.ids.new("flags", &[id], false));
        }
        for (size, a) in &memory {
            if writes(*a) && self.slot(i).is_some() {
                let v = self.ids.value("stored", &[id], *size);
                self.store(i, &v, s);
            }
        }
    }

    /// Test helper: the `equal` direction reported by `test` for a branch instruction.
    #[cfg(test)]
    pub(super) fn test_equal(&mut self, i: &Instruction) -> Option<bool> {
        let s = State {
            at: vec![known(0); SLOTS],
            flags: Flags::Other(0),
        };
        match self.test(i, &s) {
            Test::Compare(_, _, eq) => eq,
            Test::Answer(_) => None,
        }
    }

    /// What block end `i` goes by.
    fn test(&mut self, i: &Instruction, s: &State) -> Test {
        if i.flow_control() == FlowControl::IndirectBranch {
            return Test::Answer(match i.op0_kind() {
                // A complete jump table, whose entries tc has taken for constants (func::edges).
                OpKind::Memory
                    if self.part.jump_targets.contains_key(&i.ip32())
                        && !self.part.incomplete_jumps.contains(&i.ip32()) =>
                {
                    let [base, index] = self.address(i, s);
                    self.ids.whole(&[base, index].concat())
                }
                OpKind::Memory => {
                    let v = self.memory(i, i.memory_size().size(), s);
                    self.ids.whole(&v)
                }
                _ => match gpr(i.op0_register()) {
                    Some(at) => self.ids.whole(&s.at[at]),
                    None => 0,
                },
            });
        }
        // The counting ones leave at 0, whatever else they go by.
        let count = match i.mnemonic() {
            Mnemonic::Jcxz => Some(2),
            Mnemonic::Jecxz | Mnemonic::Loop | Mnemonic::Loope | Mnemonic::Loopne => Some(4),
            Mnemonic::Jrcxz => Some(8),
            _ => None,
        };
        if let Some(size) = count {
            let at = gpr(Register::ECX).unwrap().start;
            // `jcxz`/`jecxz`/`jrcxz` jump if they are equal, `loop`/`loope`/`loopne` if they
            // aren't.
            let equal = matches!(
                i.mnemonic(),
                Mnemonic::Jcxz | Mnemonic::Jecxz | Mnemonic::Jrcxz
            );
            return Test::Compare(s.at[at..at + size].to_vec(), cells(0, size), Some(equal));
        }
        use ConditionCode as C;
        let equal = match i.condition_code() {
            C::e | C::ae | C::be | C::ge | C::le | C::ns | C::no | C::p => Some(true),
            C::ne | C::b | C::a | C::l | C::g | C::s | C::o | C::np => Some(false),
            _ => None,
        };
        match &s.flags {
            Flags::Cmp(a, b) => Test::Compare(a.clone(), b.clone(), equal),
            Flags::Result(a, _) if matches!(i.condition_code(), C::e | C::ne | C::s | C::ns) => {
                Test::Compare(a.clone(), cells(0, a.len()), equal)
            }
            f => {
                let f = f.clone();
                Test::Answer(self.ids.of_flags(&f))
            }
        }
    }
}

/// What one round says about the next.
struct Proof<'a> {
    head: u32,
    from: &'a BTreeMap<u32, Vec<u32>>,
    /// Whether the loop stores anything but frame slots.
    stores: bool,
    loose: Loose,
    after: &'a BTreeMap<u32, State>,
    made: &'a HashMap<Id, Made>,
    /// What was shown before, and how much may still be looked at.
    going: RefCell<BTreeSet<Id>>,
    staying: RefCell<BTreeSet<Id>>,
    left: std::cell::Cell<u32>,
    /// By what a value moves (PLUS, MINUS).
    amounts: RefCell<Vec<Vec<Cell>>>,
}

/// The most steps for one test. What takes more isn't shown.
const STEPS: u32 = 1 << 16;

/// Where a value can lie against another: the same, above or below it.
const SAME: u8 = 1;
const UP: u8 = 2;
const DOWN: u8 = 4;
/// The same amount further each time, added or taken off, whichever way that is.
const PLUS: u8 = 8;
const MINUS: u8 = 16;
/// Anywhere.
const LOST: u8 = 32;

/// The places `.1` on, `.2` of them, before block `.0`.
type Place = (u32, usize, usize);

/// What judge() hands on: the head, the ways round, the states, `stores` and `loose`.
type Parts<'a> = (
    u32,
    &'a BTreeMap<u32, Vec<u32>>,
    &'a BTreeMap<u32, State>,
    bool,
    Loose,
);

impl<'a> Proof<'a> {
    fn new((head, from, after, stores, loose): Parts<'a>, made: &'a HashMap<Id, Made>) -> Self {
        Proof {
            head,
            from,
            stores,
            loose,
            after,
            made,
            going: RefCell::default(),
            staying: RefCell::default(),
            amounts: RefCell::default(),
            left: std::cell::Cell::new(STEPS),
        }
    }

    /// Whether a test shows that this thread leaves the loop by it in the end, if every round
    /// comes to it.
    fn ends(&self, test: &Test, equal: bool) -> bool {
        match test {
            Test::Compare(a, b, _) => {
                let (a, b) = (self.narrow(a), self.narrow(b));
                self.compares(&a, &b, equal) || self.scans(&a) || self.scans(&b)
            }
            Test::Answer(id) => self.decides(*id),
        }
    }

    /// A count against what stays, or against one that comes the other way. `equal`: the loop is
    /// left when they are equal.
    fn compares(&self, a: &[Cell], b: &[Cell], equal: bool) -> bool {
        match (self.moves(a), self.moves(b)) {
            (Some(x), Some(y)) => matches!((x, y), (UP, DOWN) | (DOWN, UP)),
            (Some(_), None) => self.reaches(a, b, equal),
            (None, Some(_)) => self.reaches(b, a, equal),
            (None, None) => false,
        }
    }

    /// Whether count `a` gets to `b`: another thread may write any number there.
    fn reaches(&self, a: &[Cell], b: &[Cell], equal: bool) -> bool {
        self.stays(b) && (!self.shared(b) || equal && a.len() >= b.len() && self.by_one(a))
    }

    /// Whether another thread may write what `v` is made from.
    fn shared(&self, v: &[Cell]) -> bool {
        self.loose <= Loose::Nothing && v.iter().any(|c| c.id & LOAD != 0)
    }

    /// Whether `v` moves by one every round.
    fn by_one(&self, v: &[Cell]) -> bool {
        matches!(self.step(v), Some(1 | -1))
    }

    /// By how much `v` moves every round, if that is always the same.
    fn step(&self, v: &[Cell]) -> Option<i64> {
        let mut found = Vec::new();
        self.roots(v, &mut BTreeSet::new(), &mut found);
        found.into_iter().find_map(|root| {
            let mut by: Vec<Option<i64>> = Vec::new();
            for a in &self.from[&self.head] {
                let to = &self.after[a].at[root.1..root.1 + root.2];
                by.push(self.apart(to, root, &mut BTreeSet::new()));
            }
            by.dedup();
            self.apart(v, root, &mut BTreeSet::new())?;
            match by[..] {
                [by] => by,
                _ => None,
            }
        })
    }

    /// How far `v` is from what `root` held when the round began, if that is always the same.
    fn apart(&self, v: &[Cell], root: Place, seen: &mut BTreeSet<Place>) -> Option<i64> {
        if !self.on() {
            return None;
        }
        if let Some(at) = self.place(v) {
            if at == root {
                return Some(0);
            }
            if at.0 == self.head || !seen.insert(at) {
                return None;
            }
            let mut by = self
                .come(at)
                .into_iter()
                .map(|v| self.apart(&v, root, seen));
            let first = by.next()??;
            let same = by.all(|b| b == Some(first));
            seen.remove(&at);
            return same.then_some(first);
        }
        let n = v.len();
        let signed = |n: u64, size: usize| (n << (64 - 8 * size)) as i64 >> (64 - 8 * size);
        match self.value(v)? {
            Made::Sum(a, b, less) => {
                let b = signed(constant(&b[..n.min(b.len())])?, n);
                let a = self.apart(&a[..n.min(a.len())], root, seen)?;
                Some(if *less { a - b } else { a + b })
            }
            Made::Lea(a, b, 1, d) if a.is_empty() != b.is_empty() => {
                let a = if a.is_empty() { b } else { a };
                Some(self.apart(&a[..n.min(a.len())], root, seen)? + *d as i64)
            }
            _ => None,
        }
    }

    /// Whether `id` is made from a comparison that ends the loop, or from what a scan reads.
    fn decides(&self, id: Id) -> bool {
        self.goes(id, &mut BTreeSet::new())
    }

    fn scans(&self, v: &[Cell]) -> bool {
        self.any_goes(v, &mut BTreeSet::new())
    }

    fn any_goes(&self, v: &[Cell], seen: &mut BTreeSet<Id>) -> bool {
        // Every byte that isn't read by the scan stays.
        let mut any = false;
        for c in v {
            if self.goes(c.id, seen) {
                any = true;
            } else if !self.stays(&[*c]) {
                return false;
            }
        }
        any
    }

    fn goes(&self, id: Id, seen: &mut BTreeSet<Id>) -> bool {
        if self.going.borrow().contains(&id) {
            return true;
        }
        if id == 0 || !self.on() || !seen.insert(id) {
            return false;
        }
        let goes = match self.made.get(&id) {
            None => false,
            Some(Made::Whole(v)) => self.any_goes(v, seen),
            Some(Made::Load(base, index)) => {
                self.travels(base, index)
                    || self.any_goes(base, seen)
                    || self.any_goes(index, seen)
                    || self.loose == Loose::Lists && self.walks(base)
            }
            Some(Made::Compare(a, b)) => {
                let v = |id: Id| match self.made.get(&id) {
                    Some(Made::Whole(v)) => self.narrow(v),
                    _ => vec![Cell { id, part: 0 }],
                };
                self.compares(&v(*a), &v(*b), false) || self.goes(*a, seen) || self.goes(*b, seen)
            }
            Some(Made::Sum(a, b, _)) => self.any_goes(a, seen) || self.any_goes(b, seen),
            Some(Made::Lea(a, b, ..)) => self.any_goes(a, seen) || self.any_goes(b, seen),
            Some(&Made::Sign(a)) => self.goes(a, seen),
            // The others stay, or it could be the same for ever.
            Some(Made::Op(from)) => {
                let mut any = false;
                for &f in from {
                    if self.goes(f, seen) {
                        any = true;
                    } else if !self.still(f, &mut BTreeSet::new()) {
                        any = false;
                        break;
                    }
                }
                any
            }
            Some(&Made::Meet(b, p)) => {
                let from: Vec<Id> = self.comes(b, p);
                !from.is_empty() && from.iter().all(|&f| self.goes(f, seen))
            }
        };
        seen.remove(&id);
        if goes {
            self.going.borrow_mut().insert(id);
        }
        goes
    }

    /// Whether an address goes through memory in one direction. (Not by a count of one byte or
    /// two, which comes round.)
    fn travels(&self, base: &[Cell], index: &[Cell]) -> bool {
        let (base, index) = (self.narrow(base), self.narrow(index));
        let by = |v: &[Cell]| (v.len() >= 4).then(|| self.moves(v)).flatten();
        match (by(&base), by(&index)) {
            (Some(a), Some(b)) => a == b && matches!(a, UP | DOWN),
            (Some(_), None) => self.stays(&index),
            (None, Some(_)) => self.stays(&base),
            (None, None) => false,
        }
    }

    /// Whether address `v` goes on through what is read at it: a list.
    fn walks(&self, v: &[Cell]) -> bool {
        // The place before the head that `v` is read through, and by how many loads.
        let behind = |v: &[Cell]| -> Option<(Place, bool)> {
            let mut loads = false;
            let mut v = v.to_vec();
            for _ in 0..16 {
                if let Some(at) = self.place(&v) {
                    if at.0 == self.head {
                        return Some((at, loads));
                    }
                    v = self.come(at).into_iter().next()?;
                    continue;
                }
                match self.made.get(&v.first()?.id)? {
                    Made::Load(base, _) => {
                        loads = true;
                        v = base.clone();
                    }
                    Made::Sum(a, b, _) if constant(b).is_some() => v = a.clone(),
                    Made::Lea(a, _, ..) => v = a.clone(),
                    _ => return None,
                }
            }
            None
        };
        let Some((root, _)) = behind(v) else {
            return false;
        };
        self.from[&self.head]
            .iter()
            .all(|a| behind(&self.after[a].at[root.1..root.1 + root.2]) == Some((root, true)))
    }

    /// Whether an access at this address moves by the same constant every round, one that can't
    /// step over what is never there (the first 64 KB).
    fn runs(&self, (base, index, scale): &Address) -> bool {
        let by = |v: &[Cell]| {
            let v = self.narrow(v);
            if self.stays(&v) && !self.shared(&v) {
                return Some(0);
            }
            (v.len() >= 4).then(|| self.step(&v)).flatten()
        };
        let sum = by(base).zip(by(index)).map(|(a, b)| a + b * scale);
        sum.is_some_and(|n| n != 0 && n.unsigned_abs() < 1 << 16)
    }

    /// What place `p` before block `b` holds on the ways that come to it.
    fn comes(&self, b: u32, p: usize) -> Vec<Id> {
        let from = self.from.get(&b).into_iter().flatten();
        from.filter_map(|a| self.after.get(a))
            .map(|s| match s.at.get(p) {
                Some(c) => c.id,
                None => match &s.flags {
                    Flags::Result(_, id) | Flags::Other(id) => *id,
                    // Not worth a proof.
                    Flags::Cmp(..) => LOAD,
                },
            })
            .collect()
    }

    /// `v` without what widens a smaller value: zeros or its sign.
    fn narrow(&self, v: &[Cell]) -> Vec<Cell> {
        if constant(v).is_some() {
            return v.to_vec();
        }
        let wide =
            |c: &&Cell| **c == known(0) || matches!(self.made.get(&c.id), Some(Made::Sign(_)));
        let top = v.iter().rev().take_while(wide).count();
        v[..v.len() - top].to_vec()
    }

    /// Whether there is enough left to look further; without, nothing is shown.
    fn on(&self) -> bool {
        self.left.set(self.left.get().saturating_sub(1));
        self.left.get() > 0
    }

    /// The place `v` was handed on from, if all of it was.
    fn place(&self, v: &[Cell]) -> Option<Place> {
        let mut at = None;
        for (k, c) in v.iter().enumerate() {
            let Some(&Made::Meet(b, p)) = self.made.get(&c.id) else {
                return None;
            };
            let (b0, p0) = *at.get_or_insert((b, p));
            if (b, p) != (b0, p0 + k) {
                return None;
            }
        }
        at.map(|(b, p)| (b, p, v.len()))
    }

    /// The direction `v` moves in every round, if there is one.
    fn moves(&self, v: &[Cell]) -> Option<u8> {
        let mut found = Vec::new();
        self.roots(v, &mut BTreeSet::new(), &mut found);
        found.into_iter().find_map(|root| {
            self.amounts.borrow_mut().clear();
            let mut by = 0;
            for a in &self.from[&self.head] {
                let to = &self.after.get(a)?.at[root.1..root.1 + root.2];
                by |= match self.against(to, root, true).0 {
                    0 => LOST,
                    by => by,
                };
            }
            if by & (PLUS | MINUS) != 0 && self.amounts.borrow().len() != 1 {
                return None;
            }
            // What an inner loop does to `v` before it is looked at must not undo it.
            let (at, inner) = self.against(v, root, false);
            let shown = at & LOST == 0 && inner & !(SAME | by) == 0;
            (shown && matches!(by, UP | DOWN | PLUS | MINUS)).then_some(by)
        })
    }

    /// The places before the head that `v` is counted on from.
    fn roots(&self, v: &[Cell], seen: &mut BTreeSet<Place>, found: &mut Vec<Place>) {
        // Both halves of a sum may be the same value: `add eax,eax` n times has 2^n ways back.
        if !self.on() {
            return;
        }
        if let Some(at) = self.place(v) {
            if at.0 == self.head {
                found.push(at);
            } else if seen.insert(at) {
                for from in self.come(at) {
                    self.roots(&from, seen, found);
                }
            }
            return;
        }
        match self.value(v) {
            Some(Made::Sum(a, b, _)) | Some(Made::Lea(a, b, ..)) => {
                self.roots(&self.narrow(&a[..a.len().min(v.len())]), seen, found);
                self.roots(&self.narrow(&b[..b.len().min(v.len())]), seen, found);
            }
            _ => {}
        }
    }

    /// What `at` holds on the ways that come to it.
    fn come(&self, at: Place) -> Vec<Vec<Cell>> {
        let from = self.from.get(&at.0).into_iter().flatten();
        from.filter_map(|a| self.after.get(a))
            .map(|s| s.at[at.1..at.1 + at.2].to_vec())
            .collect()
    }

    /// What `v` is made from, if it is the low bytes of one value.
    fn value(&self, v: &[Cell]) -> Option<&Made> {
        let id = v.first()?.id;
        let whole = v.iter().enumerate();
        let whole = whole.map(|(k, c)| c.id == id && c.part == k as u8);
        whole
            .fold(id != 0, |a, b| a && b)
            .then(|| self.made.get(&id))?
    }

    /// Where `v` lies against what `root` held when the round began. A multiple of it is only an
    /// address or a number to compare with (not `whole`): doubled every round, it moves nowhere.
    /// Then where inner loops move it.
    fn against(&self, v: &[Cell], root: Place, whole: bool) -> (u8, u8) {
        // What an inner loop does is found out by going round it: the places on its way start
        // from nothing.
        let mut known: BTreeMap<Place, u8> = BTreeMap::new();
        loop {
            let was = known.clone();
            let by = self.lies(v, (root, whole), &mut known, &mut BTreeSet::new());
            if known == was {
                return (by, known.values().fold(0, |a, b| a | b));
            }
        }
    }

    fn lies(
        &self,
        v: &[Cell],
        (root, whole): (Place, bool),
        known: &mut BTreeMap<Place, u8>,
        seen: &mut BTreeSet<Place>,
    ) -> u8 {
        if !self.on() {
            return LOST;
        }
        if let Some(at) = self.place(v) {
            if at == root {
                return SAME;
            }
            if at.0 == self.head {
                return LOST;
            }
            if seen.insert(at) {
                let mut by = 0;
                for from in self.come(at) {
                    by |= self.lies(&from, (root, whole), known, seen);
                }
                *known.entry(at).or_default() |= by;
            }
            return known.get(&at).copied().unwrap_or(0);
        }
        let low = |v: &[Cell], n: usize| v[..v.len().min(n)].to_vec();
        let (from, by) = match self.value(v) {
            Some(Made::Sum(a, b, less)) => {
                let (a, b) = (low(a, v.len()), low(b, v.len()));
                let by_what = |b: &Vec<Cell>| {
                    let mut all = self.amounts.borrow_mut();
                    if !all.contains(b) {
                        all.push(b.clone());
                    }
                    PLUS
                };
                let turn = |by: u8| match by {
                    UP if *less => DOWN,
                    DOWN if *less => UP,
                    PLUS if *less => MINUS,
                    by => by,
                };
                match (constant(&a), constant(&b)) {
                    (_, Some(n)) => (a, turn(sign(n, b.len()))),
                    (Some(n), _) if !less => (b, sign(n, a.len())),
                    _ if self.stays(&b) && !self.shared(&b) => {
                        let by = turn(by_what(&b));
                        (a, by)
                    }
                    _ if !less && self.stays(&a) && !self.shared(&a) => {
                        let by = by_what(&a);
                        (b, by)
                    }
                    _ => return LOST,
                }
            }
            Some(&Made::Lea(ref a, ref b, scale @ 1.., d)) => {
                let (a, b) = (low(a, v.len()), low(b, v.len()));
                let (one, two) = match () {
                    _ if !a.is_empty() && self.stays(&b) => (a, b),
                    _ if whole && scale > 1 => return LOST,
                    _ if a.is_empty() || self.stays(&a) => (b, a),
                    _ => return LOST,
                };
                let by = match (two.is_empty(), d) {
                    (true, 0) => SAME,
                    (true, d) if d < 0 => DOWN,
                    (true, _) => UP,
                    _ if whole || self.shared(&two) => return LOST,
                    _ => PLUS,
                };
                (one, by)
            }
            _ => return LOST,
        };
        let from = self.lies(&from, (root, whole), known, seen);
        match (from & !SAME, by) {
            _ if from == 0 => 0,
            _ if from & LOST != 0 => LOST,
            (_, SAME) => from,
            (past, by) if past & !by != 0 => match whole {
                true => LOST,
                false => past | by,
            },
            (_, by) => by,
        }
    }

    /// Whether `v` stays as it is while memory does.
    fn stays(&self, v: &[Cell]) -> bool {
        v.iter().all(|c| self.still(c.id, &mut BTreeSet::new()))
    }

    fn still(&self, id: Id, seen: &mut BTreeSet<Id>) -> bool {
        if id == 0 || self.staying.borrow().contains(&id) {
            return true;
        }
        if !self.on() || !seen.insert(id) {
            return false;
        }
        let still = match self.made.get(&id) {
            None => false,
            Some(Made::Meet(..)) => {
                // Only handed on, or something else that stays.
                let (mut been, mut todo) = (BTreeSet::from([id]), vec![id]);
                let mut all = true;
                while let Some(m) = todo.pop() {
                    match self.made.get(&m) {
                        Some(&Made::Meet(b, p)) => {
                            let from = self.comes(b, p).into_iter();
                            todo.extend(from.filter(|&f| been.insert(f)));
                        }
                        _ => all &= self.still(m, seen),
                    }
                }
                all
            }
            Some(Made::Whole(v)) => v.iter().all(|c| self.still(c.id, seen)),
            // The loop may store there.
            Some(Made::Load(..))
                if self.stores && id & LOAD != 0 && self.loose <= Loose::Nothing =>
            {
                false
            }
            Some(Made::Load(a, b)) | Some(Made::Sum(a, b, _)) | Some(Made::Lea(a, b, ..)) => {
                a.iter().chain(b).all(|c| self.still(c.id, seen))
            }
            Some(&Made::Compare(a, b)) => self.still(a, seen) && self.still(b, seen),
            Some(&Made::Sign(a)) => self.still(a, seen),
            Some(Made::Op(from)) => from.iter().all(|&f| self.still(f, seen)),
        };
        seen.remove(&id);
        if still {
            self.staying.borrow_mut().insert(id);
        }
        still
    }
}

/// The direction of a constant of `size` bytes.
fn sign(n: u64, size: usize) -> u8 {
    if n >> (8 * size - 1) & 1 != 0 {
        DOWN
    } else {
        UP
    }
}
