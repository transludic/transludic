//! `ir/loops.txt`: what tc made of every loop of the functions in IR mode, written when loop
//! barriers are on (func::loop_barriers; deusex-web issue 3037). web/ir_loops.py compares it with
//! the loops of the finished `ir/*.ll`: each one there must pass a barrier every time round, or
//! be one that func::loops left out.
//!
//! A line per function: its entry, then its IR blocks as `<index>:<pc>`; a loop head goes on
//! `:<what>:<from>,<from>`, the blocks (their pcs) whose jump back tc counted. What:
//! - `bar-<why>`: it has a barrier (func::Loop::why; of the waits, waits.rs `Waits::why`);
//! - `left-<why>-<exit>[-mem]`: it has none; see `Exit`; with `+access`, that it goes through
//!   memory is what shows that it ends (waits.rs `Waits::by_access`);
//! - with `+turn` on either: it hands over when threads take turns (func::spin_heads);
//! - `rep`: a repeated string instruction, in a block of its own (front::tcfn, End::Rep);
//! - `rep-short`: a `rep movs` or `rep stos` short-count element loop (front::tcfn, End::RepLoop),
//!   entered only when `1 <= ecx <= front::REP_INLINE`.
//!
//! Then `!<from>><to>` for each jump back in the IR that tc did not count (`unseen`), or
//! `~<from>><to>><head>` when it is one that tc counted, to `head`, led past the head's own test to
//! where that goes (the lowering knows how the test comes out).
//!
//! All numbers but the index are hex.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use iced_x86::{
    FlowControl, InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register, RflagsBits,
};

use super::func::{self, Func, Loop, Partition};
use crate::front::tcfn;
use crate::{Block, Instr, ir};

/// What ends a loop without a barrier, from the tests of its exits. Conservative: `Wait` is every
/// loop not shown to be one of the others.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Exit {
    /// An exit on every way round tests a register or memory cell the loop only steps (a
    /// counter, a pointer walking through memory): it ends on its own.
    Count,
    /// The same with a value the loop follows from pointer to pointer (a linked list).
    Chase,
    /// No test in the loop depends on memory: another thread can't make a difference.
    Calc,
    /// None of these: only what the loop reads from memory ends it.
    Wait,
}

/// Where a value lives between instructions.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
enum Place {
    Reg(Register),
    /// A memory cell, by its operand: base, index, scale, displacement. A place only in a loop
    /// that writes neither register (`exit`).
    Cell(Register, Register, u32, u32),
    Flags,
    X87,
}

/// One instruction's effect on places.
#[derive(Default)]
struct Step {
    reads: BTreeSet<Place>,
    writes: BTreeSet<Place>,
    /// The memory it reads and writes, as cells, and its address registers.
    loads: BTreeSet<Place>,
    stores: BTreeSet<Place>,
    addr: BTreeSet<Place>,
    /// What it writes can go on from what it read; false for a copy or a mask, which can come to
    /// the same value each time round.
    steps: bool,
}

fn step(info: &mut InstructionInfoFactory, i: &iced_x86::Instruction) -> Step {
    let reads = |a: OpAccess| {
        !matches!(
            a,
            OpAccess::None | OpAccess::Write | OpAccess::CondWrite | OpAccess::NoMemAccess
        )
    };
    let writes = |a: OpAccess| {
        matches!(
            a,
            OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
        )
    };
    use Mnemonic::*;
    let mut s = Step {
        steps: !matches!(
            i.mnemonic(),
            Mov | Movzx | Movsx | Movsxd | And | Or | Xchg | Bts | Btr
        ),
        ..Step::default()
    };
    let u = info.info(i);
    for m in u.used_memory() {
        let (b, x) = (m.base().full_register32(), m.index().full_register32());
        let cell = Place::Cell(b, x, m.scale(), m.displacement() as u32);
        if reads(m.access()) {
            s.loads.insert(cell);
        }
        if writes(m.access()) {
            s.stores.insert(cell);
        }
        for r in [b, x] {
            if r != Register::None {
                s.addr.insert(Place::Reg(r));
            }
        }
    }
    for r in u.used_registers() {
        let full = r.register().full_register32();
        let p = Place::Reg(full);
        if full == Register::ESP || full.is_segment_register() {
            // A push moves the cells of the stack.
            if full == Register::ESP && writes(r.access()) {
                s.writes.insert(p);
            }
            continue;
        }
        // An address register is a read of its own only if the access doesn't explain it, or if
        // the instruction steps it (lods).
        if reads(r.access()) && (!s.addr.contains(&p) || writes(r.access())) {
            s.reads.insert(p);
        }
        if writes(r.access()) {
            s.writes.insert(p);
        }
    }
    // An atomic operation (a lock taken, a compare and swap) steps nothing of the loop's own.
    let memory = (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory);
    if i.has_lock_prefix() || i.mnemonic() == Xchg && memory {
        s.stores.clear();
        s.reads.clear();
    }
    // iced's flags include the x87 condition codes.
    const FLAGS: u32 = RflagsBits::OF
        | RflagsBits::SF
        | RflagsBits::ZF
        | RflagsBits::AF
        | RflagsBits::CF
        | RflagsBits::PF;
    if i.rflags_read() & FLAGS != 0 {
        s.reads.insert(Place::Flags);
    }
    if i.rflags_modified() & FLAGS != 0 {
        s.writes.insert(Place::Flags);
    }
    // x87: the stack, the status word and the condition codes as one place.
    if format!("{:?}", i.mnemonic()).starts_with('F') && i.mnemonic() != Femms {
        s.reads.insert(Place::X87);
        s.writes.insert(Place::X87);
    }
    s
}

/// A function's instructions as steps, and each block's predecessors: one for all its loops.
pub(super) struct Steps<'a> {
    part: &'a Partition,
    code: HashMap<u32, &'a [Instr]>,
    steps: HashMap<u32, Vec<Step>>,
    preds: HashMap<u32, Vec<u32>>,
}

impl<'a> Steps<'a> {
    pub(super) fn new(f: &Func, part: &'a Partition, blocks: &'a HashMap<u32, Block>) -> Self {
        let mut info = InstructionInfoFactory::new();
        let (mut code, mut steps) = (HashMap::new(), HashMap::new());
        let mut preds: HashMap<u32, Vec<u32>> = HashMap::new();
        for (b, is) in func::pieces(f, blocks) {
            code.insert(b, is);
            steps.insert(b, is.iter().map(|i| step(&mut info, &i.iced)).collect());
            for t in func::edges(is, &part.jump_targets).0 {
                preds.entry(t).or_default().push(b);
            }
        }
        Self {
            part,
            code,
            steps,
            preds,
        }
    }
}

/// place -> the places its writers read, and the other way round.
#[derive(Default)]
struct Flow {
    from: HashMap<Place, HashSet<Place>>,
    to: HashMap<Place, HashSet<Place>>,
}

impl Flow {
    fn add(&mut self, w: Place, r: Place) {
        self.from.entry(w).or_default().insert(r);
        self.to.entry(r).or_default().insert(w);
    }

    /// The places on a cycle through `p`: those it reaches both forwards and backwards.
    fn cycle(&self, p: Place) -> HashSet<Place> {
        let reach = |g: &HashMap<Place, HashSet<Place>>| {
            let mut seen = HashSet::new();
            let mut todo: Vec<Place> = g.get(&p).into_iter().flatten().copied().collect();
            while let Some(q) = todo.pop() {
                if seen.insert(q) {
                    todo.extend(g.get(&q).into_iter().flatten());
                }
            }
            seen
        };
        let mut v = reach(&self.from);
        if v.contains(&p) {
            let back = reach(&self.to);
            v.retain(|q| back.contains(q));
        } else {
            v.clear();
        }
        v
    }
}

/// What ends the loop at `head` whose jumps back come from `from`: over the blocks on a way from
/// `head` to one of those that never goes below `head`. That is enough: the lowest block of any
/// cycle is a head, so the ways round through a lower block are that one's. (A loop entered at its
/// test would otherwise take in the whole loop around it.) And whether a test in it depends on
/// memory, other than a stack slot the loop itself writes.
pub(super) fn exit(f: &Steps, head: u32, from: &[u32]) -> (Exit, bool) {
    let to = |b: u32| {
        f.code
            .get(&b)
            .map_or(vec![], |is| func::edges(is, &f.part.jump_targets).0)
    };
    let mut after = HashSet::new();
    let mut todo = vec![head];
    while let Some(b) = todo.pop() {
        if after.insert(b) {
            todo.extend(to(b).into_iter().filter(|t| *t >= head));
        }
    }
    let mut body = BTreeSet::from([head]);
    let mut todo = from.to_vec();
    while let Some(b) = todo.pop() {
        if after.contains(&b) && body.insert(b) {
            todo.extend(f.preds.get(&b).into_iter().flatten());
        }
    }
    let code = || {
        body.iter()
            .filter_map(|b| Some((*b, f.code.get(b)?, f.steps.get(b)?)))
    };
    // A cell whose address the loop never changes is a place like a register.
    let moved: HashSet<Place> = code()
        .flat_map(|(_, _, ss)| ss.iter().flat_map(|s| s.writes.iter().copied()))
        .collect();
    let fixed = |c: &&Place| {
        let Place::Cell(b, x, ..) = c else {
            return false;
        };
        !moved.contains(&Place::Reg(*b)) && !moved.contains(&Place::Reg(*x))
    };
    let stack = |c: &Place| matches!(c, Place::Cell(b, ..) if *b == Register::ESP);

    // The instructions that write each place. And the values carried round, the flags and x87
    // left out (every instruction that sets them would tie unrelated registers together).
    let real = |p: &&Place| matches!(p, Place::Reg(_) | Place::Cell(..));
    let mut writers: HashMap<Place, Vec<&Step>> = HashMap::new();
    let (mut plain, mut chased) = (Flow::default(), Flow::default());
    for s in code().flat_map(|(_, _, s)| s) {
        for w in s.writes.iter().chain(s.stores.iter().filter(fixed)) {
            writers.entry(*w).or_default().push(s);
            if !real(&w) {
                continue;
            }
            for r in s
                .reads
                .iter()
                .filter(real)
                .chain(s.loads.iter().filter(fixed))
            {
                plain.add(*w, *r);
                chased.add(*w, *r);
            }
            for r in &s.addr {
                chased.add(*w, *r);
            }
        }
    }
    // `p` is carried: it depends on itself, and each instruction that writes it reads something
    // of the same cycle (`mov eax,[x]; and eax,1` starts afresh each time round).
    // Round the cycle something steps, or for a chase, loads through a value of the cycle.
    let carried = |g: &Flow, chase: bool, p: Place| {
        let cycle = g.cycle(p);
        let on = |s: &&Step| s.reads.iter().chain(&s.loads).any(|r| cycle.contains(r));
        let through = |s: &&Step| s.addr.iter().any(|r| cycle.contains(r));
        cycle.contains(&p)
            && writers[&p].iter().all(|s| on(s) || chase && through(s))
            && cycle.iter().flat_map(|q| &writers[q]).any(|s| {
                if chase {
                    through(s) && !s.loads.is_empty()
                } else {
                    on(s) && s.steps
                }
            })
    };
    // Every way round passes `at`: without it the jumps back are out of the head's reach.
    let always = |at: u32| {
        let (mut seen, mut todo) = (HashSet::from([at]), vec![head]);
        while let Some(b) = todo.pop() {
            if seen.insert(b) {
                if from.contains(&b) {
                    return false;
                }
                todo.extend(to(b).into_iter().filter(|t| *t != head && body.contains(t)));
            }
        }
        true
    };

    let (mut best, mut mem) = (Exit::Wait, false);
    let mut known: HashMap<Place, Exit> = HashMap::new();
    for (at, is, ss) in code() {
        let (Some(last), Some(ls)) = (is.last(), ss.last()) else {
            continue;
        };
        if matches!(
            last.iced.flow_control(),
            FlowControl::Next | FlowControl::UnconditionalBranch
        ) {
            continue;
        }
        let leaves = !func::edges(is, &f.part.jump_targets)
            .0
            .iter()
            .all(|t| body.contains(t));
        // What the block's test depends on: the last instruction of its block that sets the
        // flags, or any of the loop's.
        let mut deps: HashSet<Place> = HashSet::new();
        let mut todo: Vec<Place> = Vec::new();
        let mut take = |s: &Step, todo: &mut Vec<Place>| {
            todo.extend(
                s.reads
                    .iter()
                    .chain(&s.addr)
                    .chain(s.loads.iter().filter(fixed)),
            );
            mem |= s
                .loads
                .iter()
                .any(|c| !(stack(c) && writers.contains_key(c)));
        };
        let own = ss[..ss.len() - 1]
            .iter()
            .rfind(|s| s.writes.contains(&Place::Flags));
        take(ls, &mut todo);
        if let Some(s) = own {
            todo.retain(|p| *p != Place::Flags);
            take(s, &mut todo);
        }
        while let Some(p) = todo.pop() {
            if deps.insert(p) {
                for s in writers.get(&p).into_iter().flatten() {
                    take(s, &mut todo);
                }
            }
        }
        if !leaves || best == Exit::Count || !always(at) {
            continue;
        }
        for &p in deps.iter().filter(real) {
            match *known.entry(p).or_insert_with(|| {
                if carried(&plain, false, p) {
                    Exit::Count
                } else if carried(&chased, true, p) {
                    Exit::Chase
                } else {
                    Exit::Wait
                }
            }) {
                Exit::Count => best = Exit::Count,
                Exit::Chase if best == Exit::Wait => best = Exit::Chase,
                _ => {}
            }
        }
    }
    if best == Exit::Wait && !mem {
        best = Exit::Calc;
    }
    (best, mem)
}

/// A repeated string instruction that front::tcfn gives a self-loop block of its own (both
/// `End::Rep` and `End::RepBulk`'s inline `End::RepLoop`).
fn is_rep(i: &iced_x86::Instruction) -> bool {
    tcfn::is_rep_string(i)
}

/// The blocks whose jumps back tc counted for each head (func::loops).
pub(super) fn jumps_back(
    code: &BTreeMap<u32, &[Instr]>,
    part: &Partition,
) -> BTreeMap<u32, BTreeSet<u32>> {
    let mut v: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (b, t) in func::back_edges(code, part) {
        v.entry(t).or_default().insert(b);
    }
    v
}

/// The jumps back in the lowered region that tc's list of the function's loops lacks, as the pcs
/// of their two blocks: func::pieces has the function's blocks as the front end does
/// (front::tcfn::form), so there should be none; one is a loop that func::loops never judged
/// (issue 3037). A repeated string instruction's own (`End::Rep`, or `End::RepLoop` bounded by
/// `front::REP_INLINE`) is no loop of the function's.
pub(super) fn unseen(
    r: &ir::Region,
    back: &BTreeMap<u32, BTreeSet<u32>>,
    reps: &HashSet<u32>,
) -> BTreeSet<(u32, u32)> {
    let rep_loops: HashSet<ir::B> = r.rep_loops.iter().copied().collect();
    let mut v = BTreeSet::new();
    for b in &r.blocks {
        for op in &b.ops {
            let (ir::Op::Br(ir::Target::Block(e)) | ir::Op::BrIf(_, ir::Target::Block(e))) = op
            else {
                continue;
            };
            let to = r.blocks[e.to as usize].pc;
            if to <= b.pc
                && !(to == b.pc && (reps.contains(&to) || rep_loops.contains(&e.to)))
                && !back.get(&to).is_some_and(|from| from.contains(&b.pc))
            {
                v.insert((b.pc, to));
            }
        }
    }
    v
}

/// The repeated string instructions of `f` that are IR blocks of their own.
pub(super) fn reps(f: &Func, blocks: &HashMap<u32, Block>) -> HashSet<u32> {
    f.blocks
        .iter()
        .filter_map(|b| blocks.get(b).and_then(func::instrs))
        .flatten()
        .filter(|i| is_rep(&i.iced))
        .map(|i| i.iced.ip32())
        .collect()
}

/// `f`'s line (module comment). `loops` is func::loops, `r` its lowered region.
pub(super) fn line(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    loops: &BTreeMap<u32, Loop>,
    r: &ir::Region,
    module: &crate::Module,
) -> String {
    let code = func::pieces(f, blocks);
    let real_back = jumps_back(&code, part);
    let mut back = real_back.clone();
    // R30 / H279: a bounded-copy prefix (llvm_bounded_copy.rs) starting in a middle block advances
    // by at least one group before jumping straight back to the loop head; list that jump back
    // next to the loop's own back edges when the head is a barrier-free loop, while keeping
    // `real_back` separate so `exit()` classifies the real x86 loop accurately.
    for (from, head) in crate::llvm::bounded_copy_back_edges(r) {
        if loops.get(&head).is_some_and(|l| !l.barrier) {
            back.entry(head).or_default().insert(from);
        }
    }
    let reps = reps(f, blocks);
    let mut steps: Option<Steps> = None;
    let mut waits = super::waits::Waits::new(module, f, part, blocks);
    let turns = func::spin_heads(module, f, part, blocks);
    let rep_short: HashSet<usize> = r.rep_loops.iter().map(|&b| b as usize).collect();
    let mut s = format!("{:x}", f.entry);
    for (k, b) in r.blocks.iter().enumerate() {
        let _ = write!(s, " {k}:{:x}", b.pc);
        if rep_short.contains(&k) {
            s.push_str(":rep-short");
            continue;
        }
        if let Some(l) = loops.get(&b.pc) {
            let from = &back[&b.pc];
            if l.barrier {
                let why = match l.why {
                    "wait" => waits.why(b.pc),
                    why => why,
                };
                let _ = write!(s, ":bar-{why}");
            } else {
                let tcs: Vec<u32> = real_back[&b.pc].iter().copied().collect();
                let (e, mem) = exit(
                    steps.get_or_insert_with(|| Steps::new(f, part, blocks)),
                    b.pc,
                    &tcs,
                );
                let e = format!("{e:?}").to_lowercase();
                let _ = write!(s, ":left-{}-{e}{}", l.why, if mem { "-mem" } else { "" });
                if waits.by_access(b.pc) {
                    s.push_str("+access");
                }
            }
            if turns.contains_key(&b.pc) {
                s.push_str("+turn");
            }
            let from: Vec<String> = from.iter().map(|p| format!("{p:x}")).collect();
            let _ = write!(s, ":{}", from.join(","));
            if reps.contains(&b.pc) {
                s.push_str(":rep");
            }
        } else if reps.contains(&b.pc) {
            s.push_str(":rep");
        }
    }
    for (from, to) in unseen(r, &back, &reps) {
        let past = real_back.iter().find(|(h, jumps)| {
            jumps.contains(&from) && func::edges(code[h], &part.jump_targets).0.contains(&to)
        });
        let _ = match past {
            Some((h, _)) => write!(s, " ~{from:x}>{to:x}>{h:x}"),
            None => write!(s, " !{from:x}>{to:x}"),
        };
    }
    s.push('\n');
    s
}
