//! The xmm and mm registers of a tc function: which dwords of them go between the runtime CPU
//! and the function's own copies (%vx, %vs), and where.
//!
//! The runtime CPU has the registers at entry, at every call and at every way out. In between
//! a dword is *pending* until its first read on a path: the CPU still has the value and the
//! copy doesn't. It is *dirty* once written: the copy has the value and the CPU doesn't. So a
//! call or a way out stores the dirty dwords, a read of a pending one loads it, and code that
//! touches no register copies none. Where paths meet, a dword is pending only if it is on all
//! of them; the others' edges load it if anything after them reads it.
//!
//! What a callee or a caller can see of the registers is decided here alone: all of them, for
//! now.

use super::*;

/// Dwords: bit 4r + l is dword l of xmm r, bit 32 + 2r + l dword l of mm r.
pub(super) type Lanes = u64;
const ALL: Lanes = !0;
const MM: Lanes = 0xffff << 32;

fn lane(off: u32) -> Lanes {
    if (S_XMM..S_MM).contains(&off) {
        1 << ((off - S_XMM) / 4)
    } else if (S_MM..S_MM + 64).contains(&off) {
        1 << (32 + (off - S_MM) / 4)
    } else {
        0
    }
}

/// An operation that reads or writes registers, or that can leave its block.
#[derive(Clone, Copy, Default)]
struct Event {
    at: usize,
    read: Lanes,
    /// Written, after the read.
    write: Lanes,
    /// Handed to the runtime CPU, which can change them: the dirty ones stored before, all of
    /// them pending after.
    sync: Lanes,
    /// Can leave the function, the dirty dwords stored first.
    out: bool,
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

fn xmm(r: u32, first: u32) -> Lanes {
    3 << (4 * r + first)
}

fn events(ops: &[Op], kept: bool) -> Vec<Event> {
    let mut used = vec![false; ops.len()];
    for op in ops {
        inputs(op, |v| used[v as usize] = true);
    }
    let to = |t: &Target| match t {
        Target::Block(e) => (Some(e.to as usize), false),
        Target::Out(_) => (None, true),
    };
    let mut list = Vec::new();
    for (at, op) in ops.iter().enumerate() {
        let mut e = Event {
            at,
            ..Event::default()
        };
        match op {
            Op::LoadState(off) if used[at] => e.read = lane(*off),
            Op::StoreState(off, _) => e.write = lane(*off),
            Op::Sd(x) => {
                let first = if matches!(x, Sd::ArithHi(..)) { 2 } else { 0 };
                let src = match *x {
                    Sd::Arith(op, d, s) | Sd::ArithHi(op, d, s) => {
                        e.write = xmm(d, first);
                        if !matches!(op, SdOp::Mov | SdOp::Sqrt) {
                            e.read = xmm(d, first);
                        }
                        s
                    }
                    Sd::Cmp(d, s) => {
                        e.read = xmm(d, 0);
                        s
                    }
                    Sd::ToI32(s, _) | Sd::ToF32(s) => s,
                };
                if let SdSrc::Xmm(k) = src {
                    e.read |= xmm(k, first);
                }
            }
            // fxsave and fxrstor's image has the mm and xmm registers. fnsave reads the mm
            // registers (an empty slot's register is the aliasing mm, runtime fpu.rs
            // image_reg) and frstor writes all eight (load_stack) (issue 2881).
            Op::FpuImage(FpuImage::FxSave | FpuImage::FxRstor, _) => e.sync = ALL,
            Op::FpuImage(FpuImage::Save(_) | FpuImage::Rstor(_), _) => e.sync = MM,
            // A handler may read and change the whole CPU.
            Op::Dos { state: Some(_), .. } => e.sync = ALL,
            Op::DivError { .. } => (e.out, e.back) = (true, true),
            Op::BrIf(_, t) => (e.to, e.out) = to(t),
            Op::Br(t) => {
                (e.to, e.out) = to(t);
                e.last = true;
            }
            Op::Call(c) => {
                e.out = true;
                e.sync = if kept { 0 } else { ALL };
                e.to = c.cont.map(|b| b as usize);
                e.last = true;
            }
            _ => {}
        }
        if e.read | e.write | e.sync != 0 || e.out || e.to.is_some() {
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
        for (at, all) in (0..8)
            .map(|r| (4 * r, 0xf))
            .chain((0..8).map(|r| (32 + 2 * r, 3)))
        {
            if lanes & all << at != 0 {
                lanes |= live & self.pending & all << at;
            }
        }
        widen(lanes, self.pending)
    }

    fn after(mut self, e: &Event) -> State {
        self.dirty = (self.dirty | e.write) & !e.sync;
        self.pending = self.pending & !e.write | e.sync;
        self
    }
}

/// The dirty dwords `e` stores.
fn stored(e: &Event, dirty: Lanes) -> Lanes {
    dirty & if e.out { ALL } else { e.sync }
}

impl Flow {
    /// `kept[b]`: the call that ends block b
    /// runs code that neither reads nor changes the runtime CPU's registers, so that they
    /// stay as they are across it.
    pub(super) fn new(r: &Region, kept: Vec<bool>) -> Flow {
        let n = r.blocks.len();
        let blocks = r.blocks.iter().enumerate();
        let events: Vec<_> = blocks.map(|(i, b)| events(&b.ops, kept[i])).collect();
        let mut starts: Vec<_> = (0..n)
            .map(|_| Bounds {
                pending: ALL,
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
                live = live & !(e.sync | e.write) | e.read | stored(e, dirty);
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
                let load = s.load(e.read, live & !e.write & !e.sync | e.read);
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
        self.onto(ALL, to)
    }

    pub(super) fn kept(&self, b: usize) -> bool {
        self.kept[b]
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
    // mm r: the low 8 bytes of its M64 (`%mmb<r>`, the prologue's).
    for r in 0..8 {
        let mut piece = |l: u32, ty| {
            parts.push((format!("%mmb{r}"), 4 * l, "%vs", S_MM + 8 * r + 4 * l, ty));
        };
        match lanes >> (32 + 2 * r) & 3 {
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

    /// Before the operation at `self.at`: the pending dwords it reads.
    pub(super) fn vec_read(&mut self) {
        let lanes = self.vec_record().map_or(0, |(_, r)| r.load);
        self.vec_copy(lanes, true);
    }

    /// Before the runtime CPU is handed over at `self.at`: the dirty dwords it must have.
    pub(super) fn vec_out(&mut self) {
        let lanes = self
            .vec_record()
            .map_or(0, |(_, r)| stored(&r.event, r.state.dirty));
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
