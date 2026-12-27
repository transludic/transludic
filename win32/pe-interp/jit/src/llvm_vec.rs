//! The xmm and mm registers of a tc function: which dwords of them go between the runtime CPU
//! and the function's own copies (%vx, %vs), and where.
//!
//! A dword is *pending* from the function's entry until its first read on a path: the CPU still
//! has the value and the copy doesn't. It is *dirty* once written: the copy has the value and
//! the CPU doesn't. A read of a pending one loads it, and code that touches no register copies
//! none. Where paths meet, a dword is pending only if it is on all of them; the others' edges
//! load it if anything after them reads it.
//!
//! A call or a way out stores those of the dirty dwords that somebody reads there, and a call
//! leaves those pending that the callee may have changed; the others stay as they are across
//! it. The facts say which (facts_words.rs); without them it is every one, both ways.

use super::*;
pub(super) use crate::facts::lanes::Lanes;
use crate::facts::lanes::{EVERY, MM, double, lane};
use crate::facts::words::{self, Hand, Words};

/// An operation that reads or writes registers, or that can leave its block.
#[derive(Clone, Copy, Default)]
struct Event {
    at: usize,
    read: Lanes,
    /// Written, after the read.
    write: Lanes,
    /// The CPU has these before it: the dirty ones are stored.
    before: Lanes,
    /// And these where the function is left at it, on a path of its own.
    leave: Lanes,
    /// The CPU can have new values of these after it.
    changed: Lanes,
    /// Another block it can continue in.
    to: Option<usize>,
    /// Nothing of the block follows it.
    last: bool,
    /// Can come back from the runtime CPU with the registers changed (`DivError`).
    back: bool,
}

/// The registers' state at an operation.
#[derive(Clone, Copy, Default)]
struct State {
    pending: Lanes,
    dirty: Lanes,
}

/// An event, what it loads first and the state it then finds.
struct Record {
    event: Event,
    load: Lanes,
    state: State,
    /// Read after it, before anything overwrites them.
    live: Lanes,
}

#[derive(Default)]
struct Bounds {
    pending: Lanes,
    dirty: Lanes,
    live: Lanes,
}

pub(super) struct Flow {
    starts: Vec<Bounds>,
    records: Vec<Vec<Record>>,
    /// Blocks ending in a call that leaves the registers alone (`Flow::new`).
    kept: Vec<bool>,
}

fn events(ops: &[Op], kept: bool, words: Option<&Words>) -> Vec<Event> {
    let mut used = vec![false; ops.len()];
    for op in ops {
        inputs(op, |v| used[v as usize] = true);
    }
    let constant = |v: V| match ops.get(v as usize) {
        Some(Op::Const(k)) => Some(*k),
        _ => None,
    };
    let left = |at, to| words.map_or(EVERY, |w| w.out(at, to));
    let to = |t: &Target| match t {
        Target::Block(e) => (Some(e.to as usize), 0),
        Target::Out(x) => (None, left(x.at, constant(x.pc))),
    };
    let mut list = Vec::new();
    for (at, op) in ops.iter().enumerate() {
        let mut e = Event {
            at,
            ..Event::default()
        };
        match op {
            Op::LoadState(off) if used[at] => {
                e.read = lane(*off);
                // Match llvm.rs's fused `<2 x i32>` MMX load: when both dwords of an MMX register
                // are loaded adjacently and both are used, the vector load executes at `at`, so
                // `%vs` must already hold the high dword at `at` too (even if the low dword is
                // no longer pending).
                if (S_MM..S_MM + 64).contains(off)
                    && (*off - S_MM) % 8 == 0
                    && at + 1 < ops.len()
                    && used[at + 1]
                    && matches!(ops[at + 1], Op::LoadState(o2) if o2 == *off + 4)
                {
                    e.read |= lane(*off + 4);
                }
            }
            Op::StoreState(off, _) => e.write = lane(*off),
            Op::Sd(x) => {
                let high = matches!(x, Sd::ArithHi(..));
                let src = match *x {
                    Sd::Arith(op, d, s) | Sd::ArithHi(op, d, s) => {
                        e.write = double(d, high);
                        if !matches!(op, SdOp::Mov | SdOp::Sqrt) {
                            e.read = double(d, high);
                        }
                        s
                    }
                    Sd::Cmp(d, s) => {
                        e.read = double(d, false);
                        s
                    }
                    Sd::ToI32(s, _) | Sd::ToF32(s) => s,
                };
                if let SdSrc::Xmm(k) = src {
                    e.read |= double(k, high);
                }
            }
            // fxsave and fxrstor's image has the mm and xmm registers. fnsave reads the mm
            // registers (an empty slot's register is the aliasing mm, runtime fpu.rs
            // image_reg) and frstor writes all eight (load_stack) (issue 2881).
            Op::FpuImage(FpuImage::FxSave | FpuImage::FxRstor, _) => {
                (e.before, e.changed) = (EVERY, EVERY)
            }
            Op::FpuImage(FpuImage::Save(_) | FpuImage::Rstor(_), _) => {
                (e.before, e.changed) = (MM, MM)
            }
            // A handler may read and change the whole CPU.
            Op::Dos { state: Some(_), .. } => (e.before, e.changed) = (EVERY, EVERY),
            Op::DivError { at, .. } => (e.leave, e.back) = (left(*at, None), true),
            Op::BrIf(_, t) => (e.to, e.leave) = to(t),
            Op::Br(t) => {
                (e.to, e.leave) = to(t);
                e.last = true;
            }
            Op::Call(c) => {
                let hand = words.map_or(words::ALL, |w| w.call(c.exit.at));
                let Hand {
                    before,
                    rest,
                    changed,
                } = hand;
                (e.before, e.leave, e.changed) = match kept {
                    true => (0, before | rest, 0),
                    false => (before, rest, changed),
                };
                e.to = c.cont.map(|b| b as usize);
                e.last = true;
            }
            _ => {}
        }
        if e.read | e.write | e.before | e.leave | e.changed != 0 || e.back || e.to.is_some() {
            list.push(e);
        }
    }
    list
}

/// `lanes`, or for a register needing more than one piece, all of it if it is all `free`.
fn widen(mut lanes: Lanes, free: Lanes) -> Lanes {
    for r in 0..8 {
        let all = 0xf << (4 * r);
        if (lanes & all).count_ones() > 1
            && !matches!(lanes >> (4 * r) & 0xf, 3 | 12)
            && free & all == all
        {
            lanes |= all;
        }
    }
    lanes
}

impl State {
    /// What a read of `read` loads, with `live` read from here on: every pending dword of
    /// the registers it reads that is needed at all, together.
    fn load(&self, read: Lanes, live: Lanes) -> Lanes {
        let mut lanes = read & self.pending;
        for all in (0..16).map(|r| 0xf << (4 * r)) {
            if lanes & all != 0 {
                lanes |= live & self.pending & all;
            }
        }
        widen(lanes, self.pending)
    }

    fn after(mut self, e: &Event) -> State {
        self.dirty = (self.dirty | e.write) & !e.before & !e.changed;
        self.pending = self.pending & !e.write | e.changed;
        self
    }
}

impl Flow {
    /// `kept[b]`: the call that ends block b runs code that neither reads nor changes the
    /// runtime CPU's registers, so that they stay as they are across it. `words`: what the
    /// function's calls and ways out hand over; None: everything.
    pub(super) fn new(r: &Region, kept: Vec<bool>, words: Option<&Words>) -> Flow {
        let n = r.blocks.len();
        let blocks = r.blocks.iter().enumerate();
        let events: Vec<_> = blocks
            .map(|(i, b)| events(&b.ops, kept[i], words))
            .collect();
        let mut starts: Vec<_> = (0..n)
            .map(|_| Bounds {
                pending: EVERY,
                ..Bounds::default()
            })
            .collect();
        // Dirty on some path.
        let mut work: Vec<_> = (0..n).rev().collect();
        while let Some(b) = work.pop() {
            let mut s = State {
                dirty: starts[b].dirty,
                pending: 0,
            };
            for e in &events[b] {
                s = s.after(e);
                if let Some(to) = e.to
                    && s.dirty & !starts[to].dirty != 0
                {
                    starts[to].dirty |= s.dirty;
                    work.push(to);
                }
            }
        }
        let dirty: Vec<Vec<Lanes>> = (0..n)
            .map(|b| {
                let mut s = State {
                    dirty: starts[b].dirty,
                    pending: 0,
                };
                let mut before = |e| {
                    let dirty = s.dirty;
                    s = s.after(e);
                    dirty
                };
                events[b].iter().map(&mut before).collect()
            })
            .collect();
        // Read on some path before a write or a call; a store of a dirty dword reads it.
        let mut prev = vec![Vec::new(); n];
        for (b, list) in events.iter().enumerate() {
            for to in list.iter().filter_map(|e| e.to) {
                prev[to].push(b);
            }
        }
        let live = |b: usize, starts: &[Bounds], mut each: Option<&mut Vec<Lanes>>| {
            let mut live = 0;
            for (e, &dirty) in events[b].iter().zip(&dirty[b]).rev() {
                if e.last {
                    live = 0;
                }
                live |= e.to.map_or(0, |to| starts[to].live);
                if let Some(each) = &mut each {
                    each.push(live);
                }
                live = live & !(e.changed | e.write) | e.read | dirty & (e.before | e.leave);
            }
            live
        };
        let mut work: Vec<_> = (0..n).collect();
        while let Some(b) = work.pop() {
            let now = live(b, &starts, None);
            if now != starts[b].live {
                starts[b].live = now;
                work.extend(&prev[b]);
            }
        }
        // Pending on every path. An entry's edge has them all, which changes nothing here.
        let mut records: Vec<Vec<Record>> = Vec::new();
        let mut work: Vec<_> = (0..n).rev().collect();
        records.resize_with(n, Vec::new);
        while let Some(b) = work.pop() {
            let mut after = Vec::with_capacity(events[b].len());
            live(b, &starts, Some(&mut after));
            let mut s = State {
                pending: starts[b].pending,
                dirty: starts[b].dirty,
            };
            records[b].clear();
            for (e, &live) in events[b].iter().zip(after.iter().rev()) {
                let load = s.load(e.read, live & !e.write & !e.changed | e.read);
                s.pending &= !load;
                records[b].push(Record {
                    event: *e,
                    load,
                    state: s,
                    live,
                });
                s = s.after(e);
                if let Some(to) = e.to
                    && starts[to].pending & !s.pending != 0
                {
                    starts[to].pending &= s.pending;
                    work.push(to);
                }
            }
        }
        Flow {
            starts,
            records,
            kept,
        }
    }

    fn record(&self, b: usize, at: usize) -> Option<&Record> {
        let list = &self.records[b];
        let i = list.binary_search_by_key(&at, |r| r.event.at).ok()?;
        Some(&list[i])
    }

    fn onto(&self, pending: Lanes, to: usize) -> Lanes {
        let s = &self.starts[to];
        widen(pending & s.live & !s.pending, pending)
    }

    /// What an entry at block `to` loads.
    pub(super) fn entry(&self, to: usize) -> Lanes {
        self.onto(EVERY, to)
    }

    pub(super) fn kept(&self, b: usize) -> bool {
        self.kept[b]
    }

    /// At the start of block `bi`: `(spill, reload)` lanes for an in-place attention poll.
    /// Only live lanes are spilled/reloaded so dead vector writes (e.g. `vector_words_nobody_reads`)
    /// generate no vector state copies.
    pub(super) fn block_start_lanes(&self, bi: usize) -> (Lanes, Lanes) {
        let s = &self.starts[bi];
        (s.dirty & s.live, s.live & !s.pending)
    }
}

/// Copies `lanes` between the runtime CPU and the function's own registers, each register's
/// in as few pieces as they are.
pub(super) fn copy(out: &mut String, lanes: Lanes, into: bool, tag: &str) {
    let mut parts: Vec<(String, u32, &str, u32, &str)> = Vec::new();
    for r in 0..8 {
        let mut piece = |l: u32, ty| {
            let at = 16 * r + 4 * l;
            parts.push(("%xmmb".into(), at, "%vx", at, ty));
        };
        let set = lanes >> (4 * r) & 0xf;
        if set == 0xf {
            piece(0, "<4 x float>");
            continue;
        }
        for half in [0, 2] {
            match set >> half & 3 {
                3 => piece(half, "double"),
                1 => piece(half, "float"),
                2 => piece(half + 1, "float"),
                _ => {}
            }
        }
    }
    // mm r: the low 8 bytes of its M64, computed on demand so MMX base pointers
    // don't stay live across loops when MMX registers are only copied at boundaries.
    if lanes & MM != 0 {
        let _ = writeln!(out, "  %{tag}_mmo = load i64, ptr @tcir_mmx_off, align 8");
        if (lanes >> 36) != 0 {
            let _ = writeln!(
                out,
                "  %{tag}_mms = load i64, ptr @tcir_mmx_stride, align 8"
            );
        }
    }
    for r in 0..8 {
        let set = lanes >> (32 + 4 * r) & 3;
        if set == 0 {
            continue;
        }
        let base = format!("%{tag}_mmb{r}");
        if r == 0 {
            let _ = writeln!(
                out,
                "  {base} = getelementptr inbounds i8, ptr %st, i64 %{tag}_mmo"
            );
        } else {
            let _ = writeln!(
                out,
                "  %{tag}_mmk{r} = mul i64 %{tag}_mms, {r}\n  %{tag}_mmq{r} = add i64 %{tag}_mmo, %{tag}_mmk{r}\n  {base} = getelementptr inbounds i8, ptr %st, i64 %{tag}_mmq{r}"
            );
        }
        let mut piece = |l: u32, ty| {
            parts.push((base.clone(), 4 * l, "%vs", 8 * r + 4 * l, ty));
        };
        match set {
            3 => piece(0, "<2 x i32>"),
            1 => piece(0, "i32"),
            2 => piece(1, "i32"),
            _ => {}
        }
    }
    for (n, (cpu, from, own, to, ty)) in parts.into_iter().enumerate() {
        let (r, l) = (format!("%{tag}_r{n}"), format!("%{tag}_l{n}"));
        let (src, dst) = if into { (&r, &l) } else { (&l, &r) };
        let _ = writeln!(
            out,
            "  {r} = getelementptr inbounds i8, ptr {cpu}, i64 {from}
  {l} = getelementptr inbounds i8, ptr {own}, i64 {to}
  %{tag}_v{n} = load {ty}, ptr {src}, align 4, !tbaa !2
  store {ty} %{tag}_v{n}, ptr {dst}, align 4, !tbaa !2"
        );
    }
}

impl Lx<'_> {
    fn vec_record(&self) -> Option<(&Flow, &Record)> {
        let flow = self.vec?;
        Some((flow, flow.record(self.bi, self.at)?))
    }

    fn vec_copy(&mut self, lanes: Lanes, into: bool) {
        if lanes != 0 {
            let tag = self.fresh("vec");
            copy(&mut self.body, lanes, into, &tag);
        }
    }

    pub(super) fn vec_copy_lanes(&mut self, lanes: Lanes, into: bool) {
        self.vec_copy(lanes, into);
    }

    /// Before the operation at `self.at`: the pending dwords it reads.
    pub(super) fn vec_read(&mut self) {
        let lanes = self.vec_record().map_or(0, |(_, r)| r.load);
        self.vec_copy(lanes, true);
    }

    /// Before the runtime CPU is handed over at `self.at`: the dirty dwords it must have.
    pub(super) fn vec_out(&mut self) {
        let lanes = (self.vec_record()).map_or(0, |(_, r)| r.state.dirty & r.event.before);
        self.vec_copy(lanes, false);
    }

    /// Where the function is left at `self.at`: the dirty dwords the runtime CPU must have
    /// then, besides those of `vec_out`.
    pub(super) fn vec_leave(&mut self) {
        let lanes = (self.vec_record()).map_or(0, |(_, r)| r.state.dirty & r.event.leave);
        self.vec_copy(lanes, false);
    }

    /// Back on the path where the operation at `self.at` had the runtime CPU: the dwords the
    /// other path has in the function's own registers.
    pub(super) fn vec_back(&mut self) {
        let lanes = self
            .vec_record()
            .filter(|(_, r)| r.event.back)
            .map_or(0, |(_, r)| r.live & !r.state.pending);
        self.vec_copy(lanes, true);
    }

    /// On the edge the operation at `self.at` takes to block `to`: what the other edges
    /// into it have already.
    pub(super) fn vec_edge(&mut self, to: usize) {
        let lanes = self.vec_record().map_or(0, |(flow, r)| {
            flow.onto(r.state.after(&r.event).pending, to)
        });
        self.vec_copy(lanes, true);
    }
}
