//! Which loops wait for another thread (deusex-web issue 3050). A round of a loop that writes no
//! memory and changes nothing it goes by comes out as the round before it did, unless another
//! thread changes the memory it reads. LLVM knows no other thread: it may read the memory once
//! and leave a loop that nothing ends, so the loop needs a barrier (func.rs barrier_heads), and
//! when threads take turns a hand-over (spin_heads).
//!
//! A scan (strlen, memchr) reads memory too, but its address moves from round to round, so it
//! ends by itself; so does a count, or a walk down a list. What tells them apart is whether
//! something the loop goes by is carried from one round to the next and changed on the way. A
//! register alone doesn't show it: the wait of a read lock,
//!
//! ```text
//! again: mov edx,[ebp-20h]; mov dl,[edx+2]; test dl,dl; jne again
//! ```
//!
//! writes the register it addresses with, and loads it again from the same place every round.

use super::func::{Func, Partition, edges, instrs};
use crate::Block;
use iced_x86::{FlowControl, Instruction, InstructionInfoFactory, OpAccess, OpKind, Register};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A set of places, a bit each: three per general register (bits 0-7, 8-15 and the rest, since
/// `mov dl,[m]` leaves the rest of edx as it was), the six flags, the vector registers, the x87
/// stack as one, and the frame slots the loop writes.
type Set = u128;

const FLAGS: usize = 48;
const FLAG_BITS: [u32; 6] = [
    iced_x86::RflagsBits::CF,
    iced_x86::RflagsBits::PF,
    iced_x86::RflagsBits::AF,
    iced_x86::RflagsBits::ZF,
    iced_x86::RflagsBits::SF,
    iced_x86::RflagsBits::OF,
];
const XMM: usize = FLAGS + 6;
const MM: usize = XMM + 16;
const FPU: usize = MM + 8;
const SLOTS: usize = FPU + 1;

/// What a value comes from, in terms of the places as the round began.
#[derive(Clone, Copy, Default, PartialEq)]
struct Value {
    /// It may be what one of these held, unchanged.
    copy: Set,
    /// It is computed from these.
    uses: Set,
    /// Memory it reads goes into it.
    load: bool,
}

impl Value {
    fn or(self, o: Value) -> Value {
        Value {
            copy: self.copy | o.copy,
            uses: self.uses | o.uses,
            load: self.load || o.load,
        }
    }

    /// A value computed from this one.
    fn computed(self) -> Value {
        Value {
            copy: 0,
            uses: self.uses | self.copy,
            load: self.load,
        }
    }
}

/// A frame slot: the base register, the displacement and the size.
type Slot = (Register, u32, usize);

fn places(r: Register) -> Set {
    if r.is_gpr() {
        let n = r.full_register32().number() * 3;
        return match r.size() {
            1 if matches!(r, Register::AH | Register::BH | Register::CH | Register::DH) => 2 << n,
            1 => 1 << n,
            2 => 3 << n,
            _ => 7 << n,
        };
    }
    if r.is_vector_register() {
        return 1 << (XMM + r.number() % 16);
    }
    if r.is_mm() {
        return 1 << (MM + r.number());
    }
    if r.is_st() { 1 << FPU } else { 0 }
}

fn bits(mut s: Set) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (s != 0).then(|| {
            let p = s.trailing_zeros() as usize;
            s &= s - 1;
            p
        })
    })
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
    i.cpuid_features().iter().any(|f| {
        matches!(
            f,
            iced_x86::CpuidFeature::FPU | iced_x86::CpuidFeature::FPU387
        )
    })
}

/// The frame slot `i`'s memory operand is, if it is one: [esp+d] or [ebp+d]. (That ebp may
/// address something other than the frame doesn't matter: it is a fixed place while ebp stays.)
fn slot(i: &Instruction) -> Option<Slot> {
    let base = i.memory_base();
    (matches!(base, Register::ESP | Register::EBP)
        && i.memory_index() == Register::None
        && i.memory_size().size() > 0
        && (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory))
    .then(|| (base, i.memory_displacement32(), i.memory_size().size()))
}

/// One function's loops, judged one at a time (`waits`).
pub(super) struct Waits<'a> {
    f: &'a Func,
    part: &'a Partition,
    blocks: &'a HashMap<u32, Block>,
    info: InstructionInfoFactory,
    /// Whether a block's instructions write no memory but frame slots, and call nothing.
    quiet: HashMap<u32, bool>,
}

impl<'a> Waits<'a> {
    pub(super) fn new(
        f: &'a Func,
        part: &'a Partition,
        blocks: &'a HashMap<u32, Block>,
    ) -> Waits<'a> {
        Waits {
            f,
            part,
            blocks,
            info: InstructionInfoFactory::new(),
            quiet: HashMap::new(),
        }
    }

    fn code(&self, b: u32) -> &'a [crate::Instr] {
        self.blocks.get(&b).and_then(instrs).unwrap_or(&[])
    }

    fn quiet(&mut self, b: u32) -> bool {
        if let Some(&q) = self.quiet.get(&b) {
            return q;
        }
        let code = self.code(b);
        let q = !code.is_empty()
            && code.iter().map(|i| &i.iced).all(|i| {
                let info = self.info.info(i);
                !matches!(
                    i.flow_control(),
                    FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
                ) && !info.used_registers().iter().any(|u| {
                    // The slots move with their base registers.
                    let r = u.register().full_register32();
                    writes(u.access()) && matches!(r, Register::ESP | Register::EBP)
                }) && (slot(i).is_some() || !info.used_memory().iter().any(|m| writes(m.access())))
            });
        self.quiet.insert(b, q);
        q
    }

    /// Whether a way round the loop at `head` waits for another thread: it writes no memory
    /// (its own frame slots aside, which are registers in memory), a test that leaves it reads
    /// memory, and nothing such a test goes by is changed from round to round.
    pub(super) fn waits(&mut self, head: u32) -> bool {
        // The quiet ways round: the blocks from `head` on that lie between it and a jump back
        // to it. A block that isn't quiet is outside, like the code after the loop.
        let mut succ: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut todo = vec![head];
        while let Some(b) = todo.pop() {
            if b < head || succ.contains_key(&b) || !self.f.blocks.contains(&b) || !self.quiet(b) {
                continue;
            }
            let to = edges(self.code(b), &self.part.jump_targets).0;
            todo.extend(&to);
            succ.insert(b, to);
        }
        let mut pred: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (&b, to) in &succ {
            for &t in to {
                pred.entry(t).or_default().push(b);
            }
        }
        let mut body = BTreeSet::new();
        let mut todo = pred.get(&head).cloned().unwrap_or_default();
        while let Some(b) = todo.pop() {
            if body.insert(b) && b != head {
                todo.extend(pred.get(&b).into_iter().flatten());
            }
        }
        if !body.contains(&head) {
            return false;
        }
        // A test that leaves the loop: a branch with a way out, or a jump through a table.
        let leaves = |w: &Self, b: u32| {
            let last = w.code(b).last()?.iced;
            (matches!(
                last.flow_control(),
                FlowControl::ConditionalBranch | FlowControl::IndirectBranch
            ) && (succ[&b].is_empty() || succ[&b].iter().any(|t| !body.contains(t))))
            .then_some(last)
        };
        if !body.iter().any(|&b| leaves(self, b).is_some()) {
            return false;
        }
        // The slots it writes; it isn't judged if one overlaps another it uses.
        let mut slots: Vec<Slot> = Vec::new();
        let mut used: Vec<Slot> = Vec::new();
        for &b in &body {
            for i in self.code(b).iter().map(|i| &i.iced) {
                let Some(s) = slot(i) else { continue };
                let stores = self
                    .info
                    .info(i)
                    .used_memory()
                    .iter()
                    .any(|m| writes(m.access()));
                if stores && !slots.contains(&s) {
                    slots.push(s);
                }
                if !used.contains(&s) {
                    used.push(s);
                }
            }
        }
        let overlap = |a: &Slot, b: &Slot| {
            a != b
                && a.0 == b.0
                && (a.1.wrapping_sub(b.1) < b.2 as u32 || b.1.wrapping_sub(a.1) < a.2 as u32)
        };
        if slots.len() > Set::BITS as usize - SLOTS
            || slots.iter().any(|a| used.iter().any(|b| overlap(a, b)))
        {
            return false;
        }
        // Each place's value at the start of each block, in terms of the round's start.
        let start: Vec<Value> = (0..SLOTS + slots.len())
            .map(|p| Value {
                copy: 1 << p,
                ..Value::default()
            })
            .collect();
        let none = vec![Value::default(); start.len()];
        let mut before = BTreeMap::from([(head, start)]);
        let mut round = none.clone();
        let mut todo = BTreeSet::from([head]);
        while let Some(b) = todo.pop_first() {
            let mut at = before[&b].clone();
            for i in self.code(b).iter().map(|i| &i.iced) {
                self.step(i, &slots, &mut at);
            }
            for t in &succ[&b] {
                if *t == head {
                    merge(&mut round, &at);
                } else if body.contains(t)
                    && merge(before.entry(*t).or_insert_with(|| none.clone()), &at)
                {
                    todo.insert(*t);
                }
            }
        }
        // What each place's value is made from, any number of rounds back; one made from
        // itself, and not just kept, is changed from round to round.
        let mut from: Vec<Set> = round
            .iter()
            .enumerate()
            .map(|(p, v)| v.uses | v.copy & !(1 << p))
            .collect();
        for k in 0..from.len() {
            for p in 0..from.len() {
                if from[p] >> k & 1 != 0 {
                    from[p] |= from[k];
                }
            }
        }
        let mut waits = false;
        for &b in &body {
            let Some(last) = leaves(self, b) else {
                continue;
            };
            let code = self.code(b);
            let mut at = before[&b].clone();
            for i in &code[..code.len() - 1] {
                self.step(&i.iced, &slots, &mut at);
            }
            let test = self.inputs(&last, &slots, &at).computed();
            let made = bits(test.uses).fold(test.uses, |s, p| s | from[p]);
            if bits(made).any(|p| from[p] >> p & 1 != 0) {
                return false;
            }
            waits |= test.load || bits(made).any(|p| round[p].load);
        }
        waits
    }

    /// What `i` reads: registers, flags and memory.
    fn inputs(&mut self, i: &Instruction, slots: &[Slot], at: &[Value]) -> Value {
        let mut v = Value::default();
        let info = self.info.info(i);
        for u in info.used_registers() {
            if reads(u.access()) {
                for p in bits(places(u.register()) & !(1 << FPU)) {
                    v = v.or(at[p]);
                }
            }
        }
        for (n, bit) in FLAG_BITS.iter().enumerate() {
            if i.rflags_read() & bit != 0 {
                v = v.or(at[FLAGS + n]);
            }
        }
        if x87(i) && !fresh(i) {
            v = v.or(at[FPU]);
        }
        if info.used_memory().iter().any(|m| reads(m.access())) {
            match written_slot(i, slots) {
                Some(p) => v = v.or(at[p]),
                None => v.load = true,
            }
        }
        v
    }

    /// The places after `i`.
    fn step(&mut self, i: &Instruction, slots: &[Slot], at: &mut [Value]) {
        // A move of a whole register, or of a slot the loop writes, keeps the value as it is.
        if i.mnemonic() == iced_x86::Mnemonic::Mov {
            let place = |n: u32| match i.op_kind(n) {
                OpKind::Register => places(i.op_register(n)),
                OpKind::Memory => written_slot(i, slots).map_or(0, |p| 1 << p),
                _ => 0,
            };
            let (to, of) = (place(0), place(1));
            if to != 0 && of != 0 {
                let of: Vec<Value> = bits(of).map(|p| at[p]).collect();
                let whole = of.iter().fold(Value::default(), |a, b| a.or(*b));
                let parts = to.count_ones() as usize == of.len();
                for (n, p) in bits(to).enumerate() {
                    // A slot's one place stands for all the parts of a register.
                    at[p] = if parts { of[n] } else { whole };
                }
                return;
            }
        }
        let v = self.inputs(i, slots, at).computed();
        let info = self.info.info(i);
        let mut set = |p: usize, maybe: bool| at[p] = if maybe { at[p].or(v) } else { v };
        for u in info.used_registers() {
            if writes(u.access()) {
                let maybe = matches!(u.access(), OpAccess::CondWrite | OpAccess::ReadCondWrite);
                for p in bits(places(u.register()) & !(1 << FPU)) {
                    set(p, maybe);
                }
            }
        }
        for (n, bit) in FLAG_BITS.iter().enumerate() {
            if i.rflags_modified() & bit != 0 {
                set(FLAGS + n, false);
            }
        }
        if x87(i) {
            set(FPU, false);
        }
        if info.used_memory().iter().any(|m| writes(m.access()))
            && let Some(p) = written_slot(i, slots)
        {
            set(p, false);
        }
    }
}

/// An x87 instruction that puts a new value on the stack: what it leaves there is taken to come
/// from its operand alone. (A sum that lies deeper is lost sight of: such a loop may get a
/// barrier it doesn't need.)
fn fresh(i: &Instruction) -> bool {
    i.fpu_stack_increment_info().increment() < 0
        && (0..i.op_count()).all(|n| i.op_kind(n) == OpKind::Memory)
}

fn written_slot(i: &Instruction, slots: &[Slot]) -> Option<usize> {
    let s = slot(i)?;
    slots.iter().position(|x| *x == s).map(|n| SLOTS + n)
}

/// `to` or `from`, into `to`; whether that changed it.
fn merge(to: &mut [Value], from: &[Value]) -> bool {
    let mut changed = false;
    for (t, f) in to.iter_mut().zip(from) {
        let v = t.or(*f);
        changed |= v != *t;
        *t = v;
    }
    changed
}
