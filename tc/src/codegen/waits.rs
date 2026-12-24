//! Which loops wait for another thread (deusex-web issues 3050, 3053, 3057). A round of a loop
//! that writes no memory and changes nothing it goes by comes out as the round before it did,
//! unless another thread changes the memory it reads. LLVM knows no other thread: it may read
//! the memory once and leave a loop that nothing ends, so the loop needs a barrier (func.rs
//! barrier_heads), and when threads take turns a hand-over (spin_heads).
//!
//! So a loop waits if there is a way round it that can repeat itself for ever while memory stays
//! as it is. That is tried out: each way round (Waits::ways) is run over and over with every
//! value an id, made from the operation and the ids of its inputs (Way::run). What the loop
//! steps, a scan's address, a count or a walk down a list, has a new id every round. What it
//! only computes again has the same one, and so has, after a few rounds, what it hands on from
//! place to place. The wait of a read lock,
//!
//! ```text
//! again: mov edx,[ebp-20h]; mov dl,[edx+2]; test dl,dl; jne again
//! ```
//!
//! writes the register it addresses with, and loads it again from the same place every round.
//! Then there are three cases:
//! - the tests on the way can't all come out as the way needs (a value compared with itself, or
//!   with two constants): the loop doesn't go round like that twice;
//! - every test goes by the same ids as in the round before: this way repeats itself, and is a
//!   wait if memory it reads can end it;
//! - a test goes by something new each time: in the end it comes out differently. If that leaves
//!   the loop, this way ends by itself. If it only changes to another way round, the ways are
//!   judged together (Waits::together).

use super::func::{Func, Partition, edges, instrs};
use crate::Block;
use iced_x86::{
    ConditionCode, FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess, OpKind,
    Register,
};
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

/// The places that hold a value: 8 bytes per general register, 4 lanes per xmm register, the mm
/// registers, the x87 stack from its top and the x87 status word, then each byte of the frame
/// that the loop writes.
const XMM: usize = 16 * 8;
const MM: usize = XMM + 16 * 4;
const ST: usize = MM + 8;
const STATUS: usize = ST + 8;
const SLOTS: usize = STATUS + 1;

/// The most rounds a way is run for its values to settle: longer than the places a compiler
/// hands a value on through.
const ROUNDS: usize = 12;
/// The most blocks in all the ways round that are looked at one by one, and the most gone
/// through to find them.
const LENGTH: usize = 2048;
const STEPS: usize = 8192;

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

/// How two numbers can compare, unsigned and signed: equal, or below/above and less/greater.
const EQUAL: u8 = 1;
const BELOW_LESS: u8 = 2;
const BELOW_GREATER: u8 = 4;
const ABOVE_LESS: u8 = 8;
const ABOVE_GREATER: u8 = 16;
const BELOW: u8 = BELOW_LESS | BELOW_GREATER;
const LESS: u8 = BELOW_LESS | ABOVE_LESS;
const ANY: u8 = 31;

/// What a branch goes by, and what has to hold for the way it takes.
#[derive(Clone)]
struct Test {
    id: Id,
    holds: Holds,
}

#[derive(Clone)]
enum Holds {
    /// The two compare in one of these ways.
    Compare(Vec<Cell>, Vec<Cell>, u8),
    /// The test with this id has this answer.
    Answer(Id, u64),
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

/// A locked exchange or compare-and-exchange (`xchg` with memory locks by itself): how a loop
/// asks for a lock, writing what is there already for as long as it doesn't get it.
fn asks(i: &Instruction) -> bool {
    match i.mnemonic() {
        Mnemonic::Xchg => true,
        Mnemonic::Cmpxchg => i.has_lock_prefix(),
        _ => false,
    }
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

/// Makes the ids, and keeps what each is made from if `made` is there: the ids, and whether by
/// an operation (true) or just handed on.
#[derive(Default)]
struct Ids {
    made: Option<HashMap<Id, Vec<(Id, bool)>>>,
}

impl Ids {
    fn new(&mut self, what: impl Hash, copies: &[Id], inputs: &[Id], load: bool) -> Id {
        let mut h = DefaultHasher::new();
        (what, copies, inputs).hash(&mut h);
        let load = load || copies.iter().chain(inputs).any(|i| i & LOAD != 0);
        let id = h.finish() << 2 | 2 | load as Id;
        if let Some(made) = &mut self.made {
            let from = copies.iter().map(|&i| (i, false));
            let from = from.chain(inputs.iter().map(|&i| (i, true)));
            made.insert(id, from.filter(|f| f.0 != 0).collect());
        }
        id
    }

    /// The value that `v`'s bytes make up.
    fn whole(&mut self, v: &[Cell]) -> Id {
        let parts: Vec<u8> = v.iter().map(|c| c.part).collect();
        let ids: Vec<Id> = v.iter().map(|c| c.id).collect();
        self.new(("whole", parts), &ids, &[], false)
    }

    /// `size` bytes of a new value.
    fn value(&mut self, what: impl Hash, inputs: &[Id], size: usize) -> Vec<Cell> {
        let id = self.new(what, &[], inputs, false);
        (0..size as u8).map(|part| Cell { id, part }).collect()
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

/// Whether ebp holds the frame in a function: unless nothing takes it from esp and something
/// other than a `pop` writes it. (Then [ebp+d] is memory like any other.)
fn ebp_is_frame(info: &mut InstructionInfoFactory, code: &[&Instruction]) -> bool {
    use Mnemonic::{Enter, Lea, Leave, Mov, Pop, Popa, Popad};
    let esp = |r: Register| r.full_register32() == Register::ESP;
    let ebp = |r: Register| r.full_register32() == Register::EBP;
    let mut other = false;
    for i in code {
        let from_esp = match i.mnemonic() {
            Mov => i.op1_kind() == OpKind::Register && esp(i.op1_register()),
            Lea => esp(i.memory_base()),
            Enter => return true,
            _ => false,
        };
        if from_esp && i.op0_kind() == OpKind::Register && ebp(i.op0_register()) {
            return true;
        }
        other |= !matches!(i.mnemonic(), Pop | Popa | Popad | Leave)
            && info
                .info(i)
                .used_registers()
                .iter()
                .any(|u| writes(u.access()) && ebp(u.register()));
    }
    !other
}

/// A byte of the frame: its base register and displacement.
type Slot = (Register, u64);

/// One function's loops, judged one at a time (`waits`).
pub(super) struct Waits<'a> {
    module: &'a crate::Module,
    f: &'a Func,
    part: &'a Partition,
    blocks: &'a HashMap<u32, Block>,
    info: InstructionInfoFactory,
    /// Whether ebp holds the frame (ebp_is_frame), once asked for.
    frame: Option<bool>,
    /// Whether a block's instructions write no memory but frame slots, and call nothing.
    quiet: HashMap<u32, bool>,
    ids: Ids,
    /// The frame bytes the loop writes, by their place in State::at after SLOTS.
    slots: HashMap<Slot, usize>,
}

type Edge = (u32, u32);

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

impl<'a> Waits<'a> {
    pub(super) fn new(
        module: &'a crate::Module,
        f: &'a Func,
        part: &'a Partition,
        blocks: &'a HashMap<u32, Block>,
    ) -> Waits<'a> {
        Waits {
            module,
            f,
            part,
            blocks,
            info: InstructionInfoFactory::new(),
            frame: None,
            quiet: HashMap::new(),
            ids: Ids::default(),
            slots: HashMap::new(),
        }
    }

    fn code(&self, b: u32) -> &'a [crate::Instr] {
        self.blocks.get(&b).and_then(instrs).unwrap_or(&[])
    }

    fn next(&self, b: u32) -> Vec<u32> {
        let mut to = edges(self.code(b), &self.part.jump_targets).0;
        to.sort();
        to.dedup();
        to
    }

    fn quiet(&mut self, b: u32) -> bool {
        if let Some(&q) = self.quiet.get(&b) {
            return q;
        }
        if self.frame.is_none() {
            let blocks = self.f.blocks.iter();
            let code: Vec<&Instruction> = blocks
                .flat_map(|&b| self.code(b))
                .map(|i| &i.iced)
                .collect();
            self.frame = Some(ebp_is_frame(&mut self.info, &code));
        }
        let code = self.code(b);
        let mut q = !code.is_empty();
        for i in code.iter().map(|i| &i.iced) {
            let kept = self.slot(i).is_some() || asks(i);
            let info = self.info.info(i);
            let moved: Vec<Register> = info
                .used_registers()
                .iter()
                .filter(|u| writes(u.access()))
                .map(|u| u.register())
                .collect();
            let stores = info.used_memory().iter().any(|m| writes(m.access()));
            let calls = matches!(
                i.flow_control(),
                FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
            );
            // The slots move with their base registers.
            q &= !calls && (kept || !stores) && !moved.iter().any(|&r| self.is_frame(r));
        }
        self.quiet.insert(b, q);
        q
    }

    fn is_frame(&self, r: Register) -> bool {
        match r.full_register32() {
            Register::ESP => true,
            Register::EBP => self.frame != Some(false),
            _ => false,
        }
    }

    /// The frame slot that `i`'s memory operand is, if it is one: [esp+d], or [ebp+d] where ebp
    /// holds the frame.
    fn slot(&self, i: &Instruction) -> Option<Slot> {
        (self.is_frame(i.memory_base())
            && i.memory_index() == Register::None
            && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory))
        .then(|| (i.memory_base().full_register32(), i.memory_displacement64()))
    }

    /// Whether `i`'s memory operand lies in a section no thread writes: a table of constants, or
    /// the targets of a jump.
    fn fixed(&self, i: &Instruction) -> bool {
        let crate::Module::Windows(m) = self.module else {
            return false;
        };
        let at = i.memory_displacement32();
        at.wrapping_sub(m.image_base) < m.image_size && !m.writable.iter().any(|r| r.contains(&at))
    }

    /// Whether the loop at `head` waits for another thread.
    pub(super) fn waits(&mut self, head: u32) -> bool {
        // The quiet ways round: the blocks from `head` on that lie between it and a jump back
        // to it. A block that isn't quiet is outside, like the code after the loop.
        let mut body = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut todo = vec![head];
        while let Some(b) = todo.pop() {
            if b < head || !seen.insert(b) || !self.f.blocks.contains(&b) || !self.quiet(b) {
                continue;
            }
            for t in self.next(b) {
                body.insert((b, t));
                todo.push(t);
            }
        }
        let on = round(head, &body);
        body.retain(|(a, b)| on.contains(a) && on.contains(b));
        if body.is_empty() {
            return false;
        }
        self.slots.clear();
        for &b in &on {
            for i in self.code(b).iter().map(|i| &i.iced) {
                let Some((base, at)) = self.slot(i) else {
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
        }
        // The loops inside this one: a way goes through one once, or twice, since a loop that
        // tests first has done nothing after its first test.
        let inner: BTreeSet<Edge> = body.iter().copied().filter(|e| e.0 != head).collect();
        let Some(once) = ways(head, &body, &BTreeSet::new()) else {
            return self.together(head, body);
        };
        let inner: BTreeSet<u32> = on
            .iter()
            .copied()
            .filter(|&b| b != head && !round(b, &inner).is_empty())
            .collect();
        let twice = if inner.is_empty() {
            Some(Vec::new())
        } else {
            ways(head, &body, &inner)
        };
        let all = twice.is_some();
        let mut stay = BTreeSet::new();
        for way in once.iter().chain(twice.iter().flatten()) {
            match self.run(way, &inner, &body) {
                Way::Waits => return true,
                Way::Changes => {
                    let to = way.iter().copied().skip(1).chain([head]);
                    stay.extend(way.iter().copied().zip(to));
                }
                Way::Ends => {}
            }
        }
        if !all {
            return self.together(head, body);
        }
        self.together(head, stay)
    }

    /// Runs one way round until nothing more settles. `inner` are the blocks of loops inside.
    fn run(&mut self, way: &[u32], inner: &BTreeSet<u32>, body: &BTreeSet<Edge>) -> Way {
        self.ids.made = None;
        let mut state = self.start();
        let mut tests: Vec<Test> = Vec::new();
        let mut before: Vec<Test> = Vec::new();
        for _ in 0..ROUNDS {
            let old = state.clone();
            before = std::mem::take(&mut tests);
            for (n, &b) in way.iter().enumerate() {
                let to = way.get(n + 1).copied().unwrap_or(way[0]);
                for i in self.code(b) {
                    self.step(&i.iced, !inner.contains(&b), &mut state);
                }
                if self.next(b).len() != 1
                    && let Some(last) = self.code(b).last()
                {
                    tests.push(self.test(&last.iced, to, &state));
                }
            }
            if state == old && before.len() == tests.len() {
                break;
            }
        }
        if !possible(&mut self.ids, &tests) {
            return Way::Ends;
        }
        // Where the ways part that a test decides about, by the block it ends.
        let parts = way.iter().filter(|&&b| self.next(b).len() != 1);
        let mut settled = true;
        for ((test, before), &b) in tests.iter().zip(&before).zip(parts) {
            if test.id != before.id {
                settled = false;
                if !self.next(b).iter().all(|&t| body.contains(&(b, t))) {
                    return Way::Ends;
                }
            }
        }
        if !settled {
            Way::Changes
        } else if tests.iter().any(|t| t.id & LOAD != 0) {
            Way::Waits
        } else {
            Way::Ends
        }
    }

    /// Whether the loop that these jumps make waits, judged as one: where two ways meet with
    /// different values, the place holds either (`meet`), and it is stepped if what it holds is
    /// computed from what it held. A test that goes by a stepped place comes out differently in
    /// the end, so if it leaves, the ways through it don't go on for ever and are left out.
    fn together(&mut self, head: u32, mut edges: BTreeSet<Edge>) -> bool {
        loop {
            let on = round(head, &edges);
            edges.retain(|(a, b)| on.contains(a) && on.contains(b));
            if edges.is_empty() {
                return false;
            }
            self.ids.made = Some(HashMap::new());
            let meet = |b: u32, p: usize| Cell {
                id: {
                    let mut h = DefaultHasher::new();
                    ("meet", b, p).hash(&mut h);
                    h.finish() << 2 | 2
                },
                part: 0,
            };
            let start = self.start();
            let flags = start.at.len();
            let mut first = start.clone();
            for (p, c) in first.at.iter_mut().enumerate() {
                *c = meet(head, p);
            }
            first.flags = Flags::Other(meet(head, flags).id);
            let mut before = BTreeMap::from([(head, first)]);
            let mut after: BTreeMap<u32, State> = BTreeMap::new();
            let mut todo = BTreeSet::from([head]);
            while let Some(b) = todo.pop_first() {
                let mut state = before[&b].clone();
                for i in self.code(b) {
                    self.step(&i.iced, false, &mut state);
                }
                for &(_, t) in edges.range((b, 0)..=(b, u32::MAX)) {
                    let Some(to) = before.get_mut(&t) else {
                        before.insert(t, state.clone());
                        todo.insert(t);
                        continue;
                    };
                    let mut changed = false;
                    for (p, (to, from)) in to.at.iter_mut().zip(&state.at).enumerate() {
                        if to != from && *to != meet(t, p) {
                            *to = meet(t, p);
                            changed = true;
                        }
                    }
                    let other = Flags::Other(meet(t, flags).id);
                    if to.flags != state.flags && to.flags != other {
                        to.flags = other;
                        changed = true;
                    }
                    if changed {
                        todo.insert(t);
                    }
                }
                after.insert(b, state);
            }
            // What meets at each block. Whatever is made from itself is so by way of one of these.
            let mut meets = BTreeSet::new();
            for &(b, t) in &edges {
                for (p, from) in after[&b].at.iter().enumerate() {
                    let at = meet(t, p);
                    if before[&t].at[p] == at && from.id != 0 {
                        meets.insert(at.id);
                        let made = self.ids.made.as_mut().unwrap();
                        made.entry(at.id).or_default().push((from.id, false));
                    }
                }
                let at = meet(t, flags).id;
                if before[&t].flags == Flags::Other(at) {
                    meets.insert(at);
                    let from = self.flags(&after[&b].flags);
                    let made = self.ids.made.as_mut().unwrap();
                    made.entry(at).or_default().push((from, false));
                }
            }
            let mut load = false;
            let mut stepped = BTreeSet::new();
            let mut known = HashMap::new();
            for &b in &on {
                let to = self.next(b);
                if to.len() == 1 || to.iter().all(|&t| edges.contains(&(b, t))) && !to.is_empty() {
                    continue;
                }
                let Some(last) = self.code(b).last() else {
                    continue;
                };
                let id = self.test(&last.iced, to.first().copied().unwrap_or(0), &after[&b]);
                let made = self.ids.made.as_ref().unwrap();
                let from = comes_from(made, id.id);
                load |= from.keys().any(|i| i & LOAD != 0);
                if from
                    .keys()
                    .filter(|i| meets.contains(i))
                    .any(|&i| *known.entry(i).or_insert_with(|| is_stepped(made, i)))
                {
                    stepped.insert(b);
                }
            }
            if stepped.is_empty() {
                return load;
            }
            edges.retain(|(a, b)| !stepped.contains(a) && !stepped.contains(b));
        }
    }

    fn start(&mut self) -> State {
        let ids = &mut self.ids;
        let mut at: Vec<Cell> = (0..SLOTS + self.slots.len())
            .map(|p| Cell {
                id: ids.new(("start", p), &[], &[], false),
                part: 0,
            })
            .collect();
        for (&(base, d), &n) in &self.slots {
            let base = gpr(base).unwrap();
            let base = ids.whole(&at[base]);
            at[SLOTS + n] = Cell {
                id: ids.new(("load", Register::None, d, 1u32), &[], &[base, 0], true),
                part: 0,
            };
        }
        State {
            at,
            flags: Flags::Other(ids.new("start flags", &[], &[], false)),
        }
    }

    /// The address `i`'s memory operand has, less the displacement: base and index.
    fn address(&mut self, i: &Instruction, s: &State) -> [Id; 2] {
        [i.memory_base(), i.memory_index()].map(|r| match gpr(r) {
            Some(at) => self.ids.whole(&s.at[at]),
            None => 0,
        })
    }

    /// `size` bytes at `i`'s memory operand.
    fn memory(&mut self, i: &Instruction, size: usize, s: &State) -> Vec<Cell> {
        let slot = self.slot(i);
        let address = self.address(i, s);
        let segment = match i.memory_segment() {
            r @ (Register::FS | Register::GS) => r,
            _ => Register::None,
        };
        let load = !self.fixed(i);
        let base = match i.memory_displacement64() {
            d if i.is_ip_rel_memory_operand() => (d, 0),
            d => (d, i.memory_index_scale()),
        };
        (0..size as u64)
            .map(|k| {
                let d = base.0.wrapping_add(k);
                if let Some((r, _)) = slot
                    && let Some(n) = self.slots.get(&(r, d))
                {
                    return s.at[SLOTS + n];
                }
                Cell {
                    id: self
                        .ids
                        .new(("load", segment, d, base.1), &[], &address, load),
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

    /// Writes operand `n`. Memory that isn't a slot of the loop's is not kept (`asks`).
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

    fn flags(&mut self, f: &Flags) -> Id {
        match f {
            Flags::Cmp(a, b) => {
                let from = [self.ids.whole(a), self.ids.whole(b)];
                self.ids.new("cmp", &[], &from, false)
            }
            Flags::Result(_, id) | Flags::Other(id) => *id,
        }
    }

    /// The state after `i`. Arithmetic on constants is carried out only if `fold`: not in a
    /// loop inside the one judged, which has gone round any number of times.
    fn step(&mut self, i: &Instruction, fold: bool, s: &mut State) {
        if i.flow_control() != FlowControl::Next && !matches!(i.mnemonic(), Mnemonic::Loop) {
            if matches!(i.mnemonic(), Mnemonic::Loope | Mnemonic::Loopne) {
                self.other(i, s);
            }
            return;
        }
        if x87(i) {
            return self.float(i, s);
        }
        if self.integer(i, fold, s).is_none() && self.vector(i, s).is_none() {
            self.other(i, s);
        }
    }

    /// The integer instructions whose result says more than that it is a new value.
    fn integer(&mut self, i: &Instruction, fold: bool, s: &mut State) -> Option<()> {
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
                        id: self.ids.new(("sign", top.part), &[], &[id], false),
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
                    let from = self.address(i, s);
                    let what = ("lea", i.memory_displacement64(), i.memory_index_scale());
                    self.ids.value(what, &from, size)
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
                        self.sum(m, &a, &b, fold)
                    };
                    self.put(i, 0, &v, s);
                }
                s.flags = Flags::Cmp(a, b);
            }
            Neg => {
                let a = self.operand(i, 0, size, s)?;
                let v = self.sum(Sub, &cells(0, size), &a, fold);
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
                let v = self.sum(how, &a, &b, fold);
                // `inc` and `dec` leave the carry as it was.
                let from = [self.ids.whole(&a), self.ids.whole(&b), self.flags(&s.flags)];
                let from = &from[..if m == Add { 2 } else { 3 }];
                let id = self.ids.new(("flags", how), &[], from, false);
                self.put(i, 0, &v, s);
                s.flags = Flags::Result(v, id);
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
                        let from = self.flags(&f);
                        Cell {
                            id: self.ids.new("carry", &[], &[from], false),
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
                let id = self.ids.new("sahf", &[], &[s.at[1].id], false);
                let id = self.ids.new(("part", s.at[1].part), &[], &[id], false);
                s.flags = Flags::Other(id);
            }
            _ if i.condition_code() != ConditionCode::None && i.op_count() == 2 => {
                // cmov
                let (a, b) = (self.operand(i, 0, size, s)?, self.operand(i, 1, size, s)?);
                let flags = self.flags(&s.flags);
                let cc = i.condition_code() as u32;
                let v: Vec<Cell> = a
                    .iter()
                    .zip(&b)
                    .map(|(a, b)| {
                        let what = ("cmov", cc, a.part, b.part);
                        Cell {
                            id: self.ids.new(what, &[a.id, b.id], &[flags], false),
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
            id: self.ids.new((m, a.part, b.part), &[], &[a.id, b.id], false),
            part: 0,
        }
    }

    fn sum(&mut self, m: Mnemonic, a: &[Cell], b: &[Cell], fold: bool) -> Vec<Cell> {
        let (x, y) = (constant(a), constant(b));
        match (x, y) {
            (_, Some(0)) => a.to_vec(),
            (Some(x), Some(y)) if fold => {
                let n = if m == Mnemonic::Add {
                    x.wrapping_add(y)
                } else {
                    x.wrapping_sub(y)
                };
                cells(n, a.len())
            }
            _ => {
                let from = [self.ids.whole(a), self.ids.whole(b)];
                self.ids.value(m, &from, a.len())
            }
        }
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
            s.flags = Flags::Other(self.ids.new("comis", &[], &[a, b], false));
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
                id: self.ids.new(("lane", c.part), &[], &[c.id], false),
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
                let id = self
                    .ids
                    .new(("fcom", kind), &[], &[s.at[ST].id, other.id], false);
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
                        s.at[ST].id = self.ids.new((i.code(), 1), &[], &[top], false);
                        Cell {
                            id: self.ids.new((i.code(), 0), &[], &[top], false),
                            part: 0,
                        }
                    }
                    _ => Cell {
                        id: self.ids.new(i.code(), &[], &[from.id], false),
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
                    id: self.ids.new(i.code(), &[], &inputs, false),
                    part: 0,
                };
                if matches!(m, Fprem | Fprem1) {
                    s.at[STATUS] = Cell {
                        id: self.ids.new(("status", i.code()), &[], &inputs, false),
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
            from.push(self.flags(&s.flags));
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
        let id = self.ids.new((i.code(), imm(i)), &[], &from, load);
        for (r, a) in &used {
            let Some(at) = place(*r).filter(|_| writes(*a)) else {
                continue;
            };
            let maybe = matches!(a, OpAccess::CondWrite | OpAccess::ReadCondWrite);
            for (k, p) in at.clone().enumerate() {
                let old = s.at[p];
                let what = ("part", *r as u32, k, maybe, old.part);
                let kept = [if maybe { old.id } else { 0 }];
                s.at[p] = Cell {
                    id: self.ids.new(what, &kept, &[id], false),
                    part: 0,
                };
            }
            if r.is_gpr32() {
                s.at[at.end..at.end + 4].fill(known(0));
            }
        }
        if i.rflags_modified() != 0 {
            s.flags = Flags::Other(self.ids.new("flags", &[], &[id], false));
        }
        for (size, a) in &memory {
            if writes(*a) && self.slot(i).is_some() {
                let v = self.ids.value("stored", &[id], *size);
                self.store(i, &v, s);
            }
        }
    }

    /// What block end `i` goes by, and what has to hold for it to go to `to`.
    fn test(&mut self, i: &Instruction, to: u32, s: &State) -> Test {
        if i.flow_control() == FlowControl::IndirectBranch {
            let from = match i.op0_kind() {
                OpKind::Memory => {
                    let v = self.memory(i, i.memory_size().size(), s);
                    self.ids.whole(&v)
                }
                _ => match gpr(i.op0_register()) {
                    Some(at) => self.ids.whole(&s.at[at]),
                    None => 0,
                },
            };
            return Test {
                id: from,
                holds: Holds::Answer(from, to as u64),
            };
        }
        let taken = i.near_branch64() as u32 == to;
        let compare = |ids: &mut Ids, a: &[Cell], b: &[Cell], ways: u8| {
            let from = [ids.whole(a), ids.whole(b)];
            Test {
                id: ids.new("cmp", &[], &from, false),
                holds: Holds::Compare(
                    a.to_vec(),
                    b.to_vec(),
                    if taken { ways } else { ANY & !ways },
                ),
            }
        };
        if matches!(
            i.mnemonic(),
            Mnemonic::Jcxz | Mnemonic::Jecxz | Mnemonic::Jrcxz
        ) {
            let size = match i.mnemonic() {
                Mnemonic::Jcxz => 2,
                Mnemonic::Jecxz => 4,
                _ => 8,
            };
            let count = gpr(Register::ECX).unwrap().start;
            return compare(
                &mut self.ids,
                &s.at[count..count + size],
                &cells(0, size),
                EQUAL,
            );
        }
        use ConditionCode as C;
        let zero = |v: &[Cell]| constant(v) == Some(0);
        let cc = i.condition_code();
        // (the condition, and whether it is its opposite that the branch goes by)
        let (cc, not) = match cc {
            C::no => (C::o, true),
            C::ae => (C::b, true),
            C::ne => (C::e, true),
            C::a => (C::be, true),
            C::ns => (C::s, true),
            C::np => (C::p, true),
            C::ge => (C::l, true),
            C::g => (C::le, true),
            _ => (cc, false),
        };
        let ways = match (&s.flags, cc) {
            (Flags::Cmp(..) | Flags::Result(..), C::e) => Some(EQUAL),
            (Flags::Cmp(..), C::b) => Some(BELOW),
            (Flags::Cmp(..), C::be) => Some(BELOW | EQUAL),
            (Flags::Cmp(..), C::l) => Some(LESS),
            (Flags::Cmp(..), C::le) => Some(LESS | EQUAL),
            (Flags::Cmp(_, b), C::s) if zero(b) => Some(LESS),
            (Flags::Result(..), C::s) => Some(LESS),
            _ => None,
        };
        if let Some(ways) = ways {
            let ways = if not { ANY & !ways } else { ways };
            return match &s.flags {
                Flags::Cmp(a, b) => compare(&mut self.ids, a, b, ways),
                Flags::Result(a, _) => compare(&mut self.ids, a, &cells(0, a.len()), ways),
                Flags::Other(_) => unreachable!(),
            };
        }
        let count = match i.mnemonic() {
            Mnemonic::Loop | Mnemonic::Loope | Mnemonic::Loopne => {
                let count = gpr(Register::ECX).unwrap();
                self.ids.whole(&s.at[count])
            }
            _ => 0,
        };
        let from = [self.flags(&s.flags), count];
        let id = self.ids.new(("flag", cc as u32), &[], &from, false);
        Test {
            id,
            holds: Holds::Answer(id, (taken != not) as u64),
        }
    }
}

/// What running a way round comes to.
enum Way {
    /// It can repeat itself, and memory it reads can end it.
    Waits,
    /// It goes over to another way round in the end.
    Changes,
    /// It leaves the loop in the end, or can't be gone twice, or no memory can end it.
    Ends,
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

/// The ways round from `head` along `edges`, each block at most once, and those of `inner` at
/// most twice (then only the ways where one is). None if there are too many to look at.
fn ways(head: u32, edges: &BTreeSet<Edge>, inner: &BTreeSet<u32>) -> Option<Vec<Vec<u32>>> {
    let next = |b: u32| edges.range((b, 0)..=(b, u32::MAX)).map(|e| e.1);
    let mut found: Vec<Vec<u32>> = Vec::new();
    let mut length = 0;
    let mut way = vec![head];
    let mut todo: Vec<Vec<u32>> = vec![next(head).collect()];
    let mut steps = 0;
    while let Some(top) = todo.last_mut() {
        let Some(b) = top.pop() else {
            todo.pop();
            way.pop();
            continue;
        };
        steps += 1;
        if steps > STEPS {
            return None;
        }
        if b == head {
            let twice = way.iter().enumerate().any(|(n, b)| way[..n].contains(b));
            if twice == !inner.is_empty() {
                length += way.len();
                if length > LENGTH {
                    return None;
                }
                found.push(way.clone());
            }
            continue;
        }
        let been = way.iter().filter(|&&w| w == b).count();
        if been < 1 + inner.contains(&b) as usize {
            way.push(b);
            todo.push(next(b).collect());
        }
    }
    Some(found)
}

/// Everything `id` is made from, itself included, and whether an operation lies between.
fn comes_from(made: &HashMap<Id, Vec<(Id, bool)>>, id: Id) -> HashMap<Id, bool> {
    let mut seen = HashMap::new();
    let mut todo = vec![(id, false)];
    while let Some((id, by)) = todo.pop() {
        match seen.get(&id) {
            Some(&old) if old || !by => continue,
            _ => {
                seen.insert(id, by);
            }
        }
        for &(from, op) in made.get(&id).into_iter().flatten() {
            todo.push((from, by || op));
        }
    }
    seen
}

/// Whether `id` is computed from itself, a round earlier.
fn is_stepped(made: &HashMap<Id, Vec<(Id, bool)>>, id: Id) -> bool {
    made.get(&id)
        .into_iter()
        .flatten()
        .any(|&(from, op)| comes_from(made, from).get(&id).is_some_and(|&by| by || op))
}

/// Whether tests that go by the same round's values can all hold.
fn possible(ids: &mut Ids, tests: &[Test]) -> bool {
    let mut answers: HashMap<Id, u64> = HashMap::new();
    let mut pairs: HashMap<(Id, Id), u8> = HashMap::new();
    // What each value is compared with: the constant, the size, and the ways that go.
    let mut values: HashMap<(Id, usize), Vec<(u64, usize, u8)>> = HashMap::new();
    for t in tests {
        let (a, b, ways) = match &t.holds {
            Holds::Answer(id, is) => {
                if *answers.entry(*id).or_insert(*is) != *is {
                    return false;
                }
                continue;
            }
            Holds::Compare(a, b, ways) => (a, b, *ways),
        };
        let turned = swap(ways);
        let (a, b, ways) = match (constant(a), constant(b)) {
            (Some(_), None) => (b, a, turned),
            _ => (a, b, ways),
        };
        let size = a.len();
        match (constant(a), constant(b)) {
            (Some(a), Some(b)) => {
                if order(a, b, size) & ways == 0 {
                    return false;
                }
            }
            (None, Some(k)) => {
                // Bytes known to be zero at the top are left out, so that a byte and the same
                // byte in a register's whole width are one value.
                let low = size - a.iter().rev().take_while(|c| **c == known(0)).count();
                let id = ids.whole(&a[..low]);
                values.entry((id, low)).or_default().push((k, size, ways));
            }
            _ => {
                let (x, y) = (ids.whole(a), ids.whole(b));
                let (pair, ways) = if x <= y {
                    ((x, y), ways)
                } else {
                    ((y, x), swap(ways))
                };
                let left = pairs
                    .entry(pair)
                    .or_insert(if x == y { EQUAL } else { ANY });
                *left &= ways;
                if *left == 0 {
                    return false;
                }
            }
        }
    }
    // The ways are ranges with their ends at the constants: if any value goes, one of these does.
    values.iter().all(|(&(_, low), with)| {
        let max = u64::MAX >> (64 - 8 * low);
        let mut tries = vec![0, max];
        for &(k, size, _) in with {
            let half = 1u64 << (8 * size - 1);
            tries.extend([k, k.wrapping_add(1), k.wrapping_sub(1), half, half - 1]);
        }
        tries
            .iter()
            .any(|&v| v <= max && with.iter().all(|&(k, size, w)| order(v, k, size) & w != 0))
    })
}

/// How two numbers of `size` bytes compare.
fn order(a: u64, b: u64, size: usize) -> u8 {
    let up = 64 - 8 * size as u32;
    let (sa, sb) = ((a << up) as i64, (b << up) as i64);
    match (a.cmp(&b), sa < sb) {
        (std::cmp::Ordering::Equal, _) => EQUAL,
        (std::cmp::Ordering::Less, true) => BELOW_LESS,
        (std::cmp::Ordering::Less, false) => BELOW_GREATER,
        (_, true) => ABOVE_LESS,
        (_, false) => ABOVE_GREATER,
    }
}

/// The same ways with the two numbers swapped.
fn swap(ways: u8) -> u8 {
    let has = |w: u8, to: u8| if ways & w != 0 { to } else { 0 };
    ways & EQUAL
        | has(BELOW_LESS, ABOVE_GREATER)
        | has(ABOVE_GREATER, BELOW_LESS)
        | has(BELOW_GREATER, ABOVE_LESS)
        | has(ABOVE_LESS, BELOW_GREATER)
}
