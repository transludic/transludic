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
    /// Escapes excluding `EBP` passed directly to a lowered callee (`ebp_passed`).
    pub raw_escaped: u8,
    pub raw_escaped_at: BTreeSet<i32>,
    pub raw_escaped_wild: bool,
    /// `(callee_pc, zone, at)` where `EBP` held a frame address at a direct call to `callee_pc`.
    pub ebp_passed: Vec<(u32, u8, Option<i32>)>,
    /// The end of its accesses at known offsets to the arguments, from the entry esp.
    pub top: i32,
    /// Any real unknown-offset stack access (`Touch::Any` not from callee-clobbered EBP),
    /// straddling-zero slot access, or stacky helper op (`RepStr`/`FpuImage`/`Fallback`/`Ext`/`Dos`).
    pub has_any: bool,
    /// Any access through `Av::Was(_, CalleeWrites(_, EBP))` (resolved to `Touch::Slot` once
    /// all callees of this function are proved to keep EBP).
    pub has_was_ebp: bool,
    /// Highest `d + n` for `ARGS` accesses through `Av::Was(_, CalleeWrites(_, EBP))`.
    pub was_ebp_top: i32,
    /// If `Some(deps)`, this function treats incoming `EBP` as an opaque callee-saved cookie
    /// (never dereferencing, computing with, or leaking it) and restores `EBP` at every normal
    /// return provided its own `LOCALS` don't escape, `!has_any`, every
    /// `(callee_pc, call_d, saved_ebp_d)` in `deps` keeps `EBP`, and (when `saved_ebp_d` is
    /// `Some(sd)`) `call_d + arg_reach(callee) <= sd`.
    pub ebp_deps: Option<Vec<(u32, i32, Option<i32>)>>,
    /// Block address -> the state it is entered with.
    pub states: BTreeMap<u32, State>,
}

impl Own {
    /// Parts of the stack hidden by this function given the proved `keeps_ebp` set.
    fn hides_with(&self, keeps_ebp: &BTreeSet<u32>) -> u8 {
        if self.raw_escaped_wild || self.raw_escaped_at.contains(&0) {
            return 0;
        }
        let mut esc = self.raw_escaped;
        for &(callee, zone, at) in &self.ebp_passed {
            if !keeps_ebp.contains(&callee) {
                if at.is_none() || at == Some(0) {
                    return 0;
                }
                esc |= zone;
            }
        }
        (LOCALS | ARGS) & !esc
    }
}

/// Check whether `r` treats incoming `EBP` as a 100% opaque callee-saved cookie (only saving it
/// into one local slot, passing it in `EBP` to direct callees, and restoring it before returning),
/// returning the direct callees / tail targets that must also keep `EBP` and whose argument reach
/// must stay below `saved_ebp`.
fn local_ebp_deps(
    r: &Region,
    block_states: &[Option<State>],
) -> Option<Vec<(u32, i32, Option<i32>)>> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum EAv {
        Entry(u8, i32),
        Const(u32),
        Stack,
        Other,
    }
    impl EAv {
        fn is_entry_ebp(self) -> bool {
            matches!(self, EAv::Entry(r, _) if r as usize == EBP)
        }
        fn stacky(self) -> bool {
            matches!(self, EAv::Entry(r, _) if r as usize == ESP || r as usize == EBP)
                || matches!(self, EAv::Stack)
        }
        fn join(self, o: EAv) -> EAv {
            if self == o {
                self
            } else if self.is_entry_ebp() || o.is_entry_ebp() || self.stacky() || o.stacky() {
                EAv::Stack
            } else {
                EAv::Other
            }
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct ESt {
        regs: [EAv; 8],
        saved_ebp: Option<i32>,
    }
    let entry_b = r
        .entries
        .iter()
        .find(|e| e.0 == r.pc)
        .map_or(0usize, |e| e.1 as usize);
    if entry_b >= r.blocks.len() {
        return None;
    }
    let mut states: Vec<Option<ESt>> = vec![None; r.blocks.len()];
    states[entry_b] = Some(ESt {
        regs: std::array::from_fn(|k| EAv::Entry(k as u8, 0)),
        saved_ebp: None,
    });
    let mut todo = vec![entry_b];
    let mut deps: Vec<(u32, i32, Option<i32>)> = Vec::new();
    let mut vals: Vec<EAv> = Vec::new();
    let push =
        |to: usize, next: ESt, states: &mut [Option<ESt>], todo: &mut Vec<usize>| match &mut states
            [to]
        {
            None => {
                states[to] = Some(next);
                todo.push(to);
            }
            Some(old) => {
                let joined = ESt {
                    regs: std::array::from_fn(|k| old.regs[k].join(next.regs[k])),
                    saved_ebp: if old.saved_ebp == next.saved_ebp {
                        old.saved_ebp
                    } else {
                        None
                    },
                };
                if joined != *old {
                    *old = joined;
                    todo.push(to);
                }
            }
        };
    while let Some(bi) = todo.pop() {
        let mut st = states[bi].unwrap();
        let ops = &r.blocks[bi].ops;
        vals.clear();
        vals.reserve(ops.len());
        let kill_saved = |addr: EAv, sz: Option<i32>, saved: &mut Option<i32>| {
            let Some(sd) = *saved else { return };
            match (addr, sz) {
                (EAv::Entry(r, d), Some(n)) if r as usize == ESP => {
                    if d.checked_add(n)
                        .is_none_or(|hi| d < sd.saturating_add(4) && hi > sd)
                    {
                        *saved = None;
                    }
                }
                (a, _) if a.stacky() => *saved = None,
                _ => {}
            }
        };
        for op in ops {
            // Verify incoming EBP is never used outside opaque save/restore/pass-through.
            let mut ebp_leaked = false;
            match op {
                Op::Param(_) | Op::Const(_) | Op::Br(_) | Op::Call(_) => {}
                Op::BrIf(c, _) => {
                    ebp_leaked |= vals[*c as usize].is_entry_ebp();
                }
                Op::Store { size: 4, addr, val }
                    if matches!(vals[*addr as usize], EAv::Entry(r, d) if r as usize == ESP && d < 0)
                        && vals[*val as usize] == EAv::Entry(EBP as u8, 0)
                        && st.saved_ebp.is_none() => {}
                Op::Select(c, x, y) => {
                    ebp_leaked |= vals[*c as usize].is_entry_ebp();
                    if vals[*x as usize] != vals[*y as usize]
                        && (vals[*x as usize].is_entry_ebp() || vals[*y as usize].is_entry_ebp())
                    {
                        ebp_leaked = true;
                    }
                }
                _ => {
                    inputs(op, |u, _| {
                        if vals[u as usize].is_entry_ebp() {
                            ebp_leaked = true;
                        }
                    });
                }
            }
            if ebp_leaked {
                return None;
            }
            let v = match op {
                Op::Param(k) if (*k as usize) < 8 => st.regs[*k as usize],
                Op::Const(c) => EAv::Const(*c),
                Op::Bin(Bin::Add, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                    (EAv::Entry(r, d), EAv::Const(c)) | (EAv::Const(c), EAv::Entry(r, d)) => {
                        EAv::Entry(r, d.wrapping_add(c as i32))
                    }
                    (EAv::Const(a), EAv::Const(b)) => EAv::Const(a.wrapping_add(b)),
                    (a, b) if a.stacky() || b.stacky() => EAv::Stack,
                    _ => EAv::Other,
                },
                Op::Bin(Bin::Sub, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                    (EAv::Entry(r, d), EAv::Const(c)) => EAv::Entry(r, d.wrapping_sub(c as i32)),
                    (EAv::Entry(r1, d1), EAv::Entry(r2, d2)) if r1 == r2 => {
                        EAv::Const(d1.wrapping_sub(d2) as u32)
                    }
                    (EAv::Const(a), EAv::Const(b)) => EAv::Const(a.wrapping_sub(b)),
                    (a, _) if a.stacky() => EAv::Stack,
                    _ => EAv::Other,
                },
                Op::Bin(_, x, y) => {
                    if vals[*x as usize].stacky() || vals[*y as usize].stacky() {
                        EAv::Stack
                    } else {
                        EAv::Other
                    }
                }
                Op::Select(_, x, y) => vals[*x as usize].join(vals[*y as usize]),
                Op::Load { size: 4, addr, .. } => match vals[*addr as usize] {
                    EAv::Entry(r, d) if r as usize == ESP && st.saved_ebp == Some(d) => {
                        EAv::Entry(EBP as u8, 0)
                    }
                    _ => EAv::Other,
                },
                Op::Store { size, addr, val } => {
                    let a = vals[*addr as usize];
                    let v = vals[*val as usize];
                    if *size == 4
                        && matches!(a, EAv::Entry(r, d) if r as usize == ESP && d < 0)
                        && v == EAv::Entry(EBP as u8, 0)
                        && st.saved_ebp.is_none()
                    {
                        let EAv::Entry(_, d) = a else { unreachable!() };
                        st.saved_ebp = Some(d);
                    } else {
                        kill_saved(a, Some(*size as i32), &mut st.saved_ebp);
                    }
                    EAv::Other
                }
                Op::Store64(addr, _) | Op::X87(X87::StoreF64(addr)) | Op::CmpXchg8 { addr, .. } => {
                    kill_saved(vals[*addr as usize], Some(8), &mut st.saved_ebp);
                    EAv::Other
                }
                Op::Store128(addr, _) | Op::MaskMov { addr, .. } => {
                    kill_saved(vals[*addr as usize], Some(16), &mut st.saved_ebp);
                    EAv::Other
                }
                Op::Swap { size, addr, .. }
                | Op::Locked { size, addr, .. }
                | Op::CmpXchg { size, addr, .. } => {
                    kill_saved(vals[*addr as usize], Some(*size as i32), &mut st.saved_ebp);
                    EAv::Other
                }
                Op::RepStr { state, .. } => {
                    kill_saved(vals[state[EDI] as usize], None, &mut st.saved_ebp);
                    EAv::Other
                }
                Op::FpuImage(_, addr) => {
                    kill_saved(vals[*addr as usize], None, &mut st.saved_ebp);
                    EAv::Other
                }
                Op::DivError { .. } | Op::Fallback { .. } | Op::Ext { .. } | Op::Dos { .. } => {
                    return None;
                }
                Op::Call(c) => {
                    let EAv::Const(t) = vals[c.exit.pc as usize] else {
                        return None;
                    };
                    // Incoming EBP must not be passed in any other register!
                    if (0..8)
                        .filter(|&k| k != EBP)
                        .any(|k| vals[c.exit.state[k] as usize].is_entry_ebp())
                    {
                        return None;
                    }
                    let EAv::Entry(r_sp, call_d) = vals[c.exit.state[ESP] as usize] else {
                        return None;
                    };
                    if r_sp as usize != ESP {
                        return None;
                    }
                    if st.saved_ebp.is_some_and(|sd| call_d > sd) {
                        st.saved_ebp = None;
                    }
                    deps.push((t, call_d, st.saved_ebp));
                    if let Some(to) = c.cont {
                        let mut regs = [EAv::Other; 8];
                        regs[EBP] = vals[c.exit.state[EBP] as usize];
                        regs[ESP] = block_states
                            .get(to as usize)
                            .and_then(|s| s.as_ref())
                            .and_then(|s| s.regs[ESP].frame())
                            .map_or(EAv::Stack, |d| EAv::Entry(ESP as u8, d));
                        push(
                            to as usize,
                            ESt {
                                regs,
                                saved_ebp: st.saved_ebp,
                            },
                            &mut states,
                            &mut todo,
                        );
                    }
                    EAv::Other
                }
                Op::Br(t) | Op::BrIf(_, t) => {
                    match t {
                        Target::Block(e) => {
                            let regs = std::array::from_fn(|k| vals[e.args[k] as usize]);
                            push(
                                e.to as usize,
                                ESt {
                                    regs,
                                    saved_ebp: st.saved_ebp,
                                },
                                &mut states,
                                &mut todo,
                            );
                        }
                        Target::Out(x) => match x.kind {
                            EXIT_RET => {
                                if vals[x.state[EBP] as usize] != EAv::Entry(EBP as u8, 0)
                                    || (0..8)
                                        .filter(|&k| k != EBP)
                                        .any(|k| vals[x.state[k] as usize].is_entry_ebp())
                                {
                                    return None;
                                }
                            }
                            EXIT_JUMP | EXIT_NEXT => {
                                let EAv::Const(t) = vals[x.pc as usize] else {
                                    return None;
                                };
                                if vals[x.state[EBP] as usize] != EAv::Entry(EBP as u8, 0)
                                    || (0..8)
                                        .filter(|&k| k != EBP)
                                        .any(|k| vals[x.state[k] as usize].is_entry_ebp())
                                {
                                    return None;
                                }
                                deps.push((t, 0, None));
                            }
                            EXIT_TRAP | EXIT_GAP | EXIT_GUARD | EXIT_UNWIND | EXIT_ENTRY => {}
                            _ => return None,
                        },
                    }
                    EAv::Other
                }
                _ => EAv::Other,
            };
            vals.push(v);
        }
    }
    Some(deps)
}

impl Own {
    /// `states`: every block's, in the region's order; `touch`: every block's accesses.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        r: &Region,
        states: Vec<Option<State>>,
        touch: &[Vec<(V, V, Touch)>],
        raw_escaped: u8,
        raw_escaped_at: BTreeSet<i32>,
        raw_escaped_wild: bool,
        ebp_passed: Vec<(u32, u8, Option<i32>)>,
        has_any: bool,
        has_was_ebp: bool,
        was_ebp_top: i32,
    ) -> Own {
        let mut own = Own {
            raw_escaped,
            raw_escaped_at,
            raw_escaped_wild,
            ebp_passed,
            has_any,
            has_was_ebp,
            was_ebp_top,
            ebp_deps: local_ebp_deps(r, &states),
            ..Own::default()
        };
        for t in touch.iter().flatten().map(|t| t.2) {
            match t {
                Touch::Slot(d, n) => match d.checked_add(n) {
                    None => own.has_any = true,
                    Some(hi) if d < 0 && hi > 0 => own.has_any = true,
                    Some(hi) if d >= 0 => own.top = own.top.max(hi),
                    _ => {}
                },
                Touch::Any | Touch::Other => {}
            }
        }
        // Where two blocks have one address, what holds in both.
        for (b, st) in r.blocks.iter().zip(states) {
            if let Some(st) = st {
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

/// What a caller's frame promotion needs to know about one call site (`Op::Call`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallInfo {
    /// Outgoing argument bytes above `call_esp` that the callee (or its tail targets) may read or
    /// write. `None` means unknown (indirect call, Windows import, unlowered callee, escaped or
    /// indexed arguments, or unknown-offset stack access).
    pub arg_reach: Option<i32>,
    /// Strictly closed cleanup `n`: whenever the callee returns word 0, `ESP` is guaranteed to be
    /// `call_esp + n` (no indirect/external calls, `DivError`, or stack switches).
    pub closed_cleanup: Option<i32>,
}

/// What one block walk finds for the back end (`Frame::scan`).
#[derive(Clone, Debug)]
pub struct BlockScan {
    pub touch: Vec<(V, V, Touch)>,
    pub op_esp: Vec<(V, Option<i32>)>,
    pub stacky_mem: bool,
}

/// A function's hidden words, for the back end.
#[derive(Clone, Debug)]
pub struct Frame {
    hides: u8,
    has_any: bool,
    opt: Options,
    states: BTreeMap<u32, State>,
    calls: BTreeMap<u32, CallInfo>,
}

impl Frame {
    /// Whether an access of `t` is of a hidden word.
    pub fn hides(&self, t: Touch) -> bool {
        t.zone().is_some_and(|z| self.hides & z != 0)
    }

    /// Whether the function's local frame (`d < 0`) is hidden (never escaped).
    pub fn hides_locals(&self) -> bool {
        self.hides & LOCALS != 0
    }

    /// Whether any block had an unknown-offset stack access, straddling-zero access, or stacky
    /// helper op.
    pub fn has_any(&self) -> bool {
        self.has_any
    }

    /// Whether anything is hidden.
    pub fn any(&self) -> bool {
        self.hides != 0
    }

    /// Whether `pc` has a recorded entry state.
    pub fn has_state(&self, pc: u32) -> bool {
        self.states.contains_key(&pc)
    }

    /// Call-site facts for the `Op::Call` at guest PC `at`.
    pub fn call_info(&self, at: u32) -> CallInfo {
        self.calls.get(&at).copied().unwrap_or(CallInfo {
            arg_reach: None,
            closed_cleanup: None,
        })
    }

    /// esp's offset from the entry esp at the start of the block at `pc`.
    pub fn esp(&self, pc: u32) -> Option<i32> {
        self.states.get(&pc)?.regs[ESP].frame()
    }

    /// Walk block `bi` of `r` from its recorded entry state.
    pub fn scan(&self, r: &Region, bi: usize) -> Option<BlockScan> {
        let st = self.states.get(&r.blocks[bi].pc)?;
        // Within a block no callee's facts matter.
        let walk = Walk {
            r,
            opt: self.opt,
            callee: &|_| Callee::None,
            outside: &|_| None,
            pops: None,
            intra_ret: Vec::new(),
        };
        let found = walk.block(bi, st);
        Some(BlockScan {
            touch: found.touch,
            op_esp: found.op_esp,
            stacky_mem: found.stacky_mem,
        })
    }

    /// The accesses of block `bi` of `r`, by op with its address, in order. `r` is the function's region, or the
    /// back end's version of it: a block at an address gets there with the registers the block
    /// at that address had.
    pub fn accesses(&self, r: &Region, bi: usize) -> Vec<(V, V, Touch)> {
        self.scan(r, bi).map_or_else(Vec::new, |s| s.touch)
    }

    /// Per-block register states for a body entered at `entries`, when at least one entry is a
    /// middle entry (`r.blocks[b].pc != r.pc`).
    ///
    /// Every middle entry starts with unknown stacky non-ESP registers and empty frame memory, so
    /// facts from the ordinary path stay at a block only if every way into that block (including
    /// every middle entry) agrees on them. Returns `None` when `entries` has no middle entry.
    pub fn mid_frame(&self, r: &Region, entries: &[usize]) -> Option<MidFrame> {
        let nb = r.blocks.len();
        let mid_entries: Vec<usize> = entries
            .iter()
            .copied()
            .filter(|&b| b < nb && r.blocks[b].pc != r.pc)
            .collect();
        if mid_entries.is_empty() {
            return None;
        }
        let mut reached = vec![false; nb];
        let mut stack = mid_entries.clone();
        while let Some(b) = stack.pop() {
            if std::mem::replace(&mut reached[b], true) {
                continue;
            }
            for op in &r.blocks[b].ops {
                match op {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        let to = e.to as usize;
                        if to < nb && !reached[to] {
                            stack.push(to);
                        }
                    }
                    Op::Call(c) => {
                        if let Some(to) = c.cont
                            && (to as usize) < nb
                            && !reached[to as usize]
                        {
                            stack.push(to as usize);
                        }
                    }
                    _ => {}
                }
            }
        }
        let opt = Options {
            mode: Mode::Strict,
            callee_keeps: false,
            ..self.opt
        };
        let walk = Walk {
            r,
            opt,
            callee: &|_| Callee::None,
            outside: &|_| None,
            pops: None,
            intra_ret: Vec::new(),
        };
        let mut states: Vec<Option<State>> = vec![None; nb];
        let mut work = BTreeSet::new();
        let seed =
            |b: usize, st: State, states: &mut [Option<State>], work: &mut BTreeSet<usize>| {
                let changed = match &mut states[b] {
                    Some(have) => have.join(&st),
                    None => {
                        states[b] = Some(st);
                        true
                    }
                };
                if changed {
                    work.insert(b);
                }
            };
        for &b in entries {
            if b >= nb {
                continue;
            }
            if r.blocks[b].pc == r.pc {
                if let Some(st) = self.states.get(&r.pc) {
                    seed(b, st.clone(), &mut states, &mut work);
                }
            } else {
                let mut regs = [Av::Stack(Why::Dispatch); 8];
                if let Some(d) = self.esp(r.blocks[b].pc) {
                    regs[ESP] = Av::Entry(ESP as u8, d);
                }
                seed(
                    b,
                    State {
                        regs,
                        via: 0,
                        flags: FLAGS_IN,
                        mem: Vec::new(),
                        zone: [0; 8],
                        x87: (0, X87_UNKNOWN),
                        ret_slot_written: false,
                    },
                    &mut states,
                    &mut work,
                );
            }
        }
        while let Some(bi) = work.pop_first() {
            let Some(input) = states[bi].clone() else {
                continue;
            };
            let is_call = matches!(r.blocks[bi].ops.last(), Some(Op::Call(_)));
            for (to, mut st) in walk.block(bi, &input).edges {
                if to >= nb {
                    continue;
                }
                // After an unmodeled call every non-ESP register is already `Av::Stack`; re-anchor
                // `ESP` to the continuation block's own `Op::Param(ESP)` so relative-to-ESP
                // offsets defined inside the continuation still track `%b{to}_p{P_ESP}`.
                if is_call
                    && st.regs[ESP].frame().is_none()
                    && (0..8).all(|k| st.regs[k].frame().is_none())
                    && let Some(d) = self.esp(r.blocks[to].pc)
                {
                    st.mem.clear();
                    st.via = 0;
                    st.zone = [0; 8];
                    st.regs[ESP] = Av::Entry(ESP as u8, d);
                }
                seed(to, st, &mut states, &mut work);
            }
        }
        Some(MidFrame {
            reached,
            states,
            opt,
        })
    }
}

/// Per-block states of a body with at least one middle entry (`Frame::mid_frame`).
#[derive(Clone, Debug)]
pub struct MidFrame {
    reached: Vec<bool>,
    states: Vec<Option<State>>,
    opt: Options,
}

impl MidFrame {
    /// Whether block `bi` is reachable from at least one middle entry (`b.pc != r.pc`).
    pub fn reached(&self, bi: usize) -> bool {
        self.reached.get(bi).copied().unwrap_or(false)
    }

    /// `ESP` anchor for block `bi` in the middle-entry dataflow (used as `e` in `d - e`).
    pub fn esp(&self, bi: usize) -> Option<i32> {
        self.states.get(bi)?.as_ref()?.regs[ESP].frame()
    }

    /// Accesses of block `bi` walked from its joined middle-entry state.
    pub fn accesses(&self, r: &Region, bi: usize) -> Vec<(V, V, Touch)> {
        let Some(st) = self.states.get(bi).and_then(|s| s.as_ref()) else {
            return Vec::new();
        };
        let walk = Walk {
            r,
            opt: self.opt,
            callee: &|_| Callee::None,
            outside: &|_| None,
            pops: None,
            intra_ret: Vec::new(),
        };
        walk.block(bi, st).touch
    }
}

/// What the callers outside the regions and the setjmp family say (`Facts::frames`).
pub struct Around<'a> {
    /// The function's or block's address is somewhere: a call through a pointer may reach it.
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
    /// True when `pc` is a lowered prologue/epilogue helper (such as `__SEH_prolog` or
    /// `__EH_prolog`) that links or unlinks an exception handler frame in `fs:[0]` on its
    /// caller's stack, leaving the caller's `esp` or `ebp` elsewhere.
    pub fn links_handler(&self, pc: u32) -> bool {
        self.func_of(pc)
            .and_then(|pc| self.funcs.get(&pc))
            .is_some_and(|f| {
                f.live.fs_stores != 0
                    && (f.sum.ret_stack & (1 << EBP) != 0
                        || !matches!(f.sum.cleanup, Cleanup::Known(0..) | Cleanup::NoReturn))
            })
    }

    /// The functions with hidden words. `opt`: the options these facts were found with.
    pub fn frames(&self, opt: Options, around: &Around) -> BTreeMap<u32, Frame> {
        let links = |pc: u32| self.links_handler(pc);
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
                _ if f.entered(around.open).is_empty() => i32::MAX,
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
                        if let Some(g) = s
                            .maybe
                            .and_then(|t| self.func_of(t))
                            .filter(|g| self.funcs.contains_key(g))
                        {
                            again |= lower(at, direct.entry(g).or_insert(i32::MAX));
                        }
                        continue;
                    };
                    if let Some(g) = self.func_of(t).filter(|g| self.funcs.contains_key(g)) {
                        again |= lower(at, direct.entry(g).or_insert(i32::MAX));
                    }
                }
            }
        }
        let shares: BTreeSet<u32> = self.shared_returning().collect();
        // Jointly solve `keeps_ebp` (greatest fixed point) and `arg_reach` (least fixed point):
        // a clean function whose locals never escape and which saves/restores `EBP` below every
        // callee's `arg_reach` is proved to preserve `EBP`, resolving `Av::Was(_, CalleeWrites(_, EBP))`
        // in its callers without trusting unproved memory loads.
        let mut keeps_ebp: BTreeSet<u32> = self
            .funcs
            .iter()
            .filter_map(|(&pc, f)| {
                if f.sum.kept & (1 << EBP) != 0 && f.sum.reads & (1 << EBP) == 0 {
                    return Some(pc);
                }
                // Nor is known what the code a `ret` to an address the function pushed goes on
                // at does to EBP.
                let ok = !f.own.states.is_empty()
                    && !f.own.has_any
                    && f.counts.rets_elsewhere == 0
                    && f.live.fs_stores == 0
                    && !shares.contains(&pc)
                    && !(around.skip)(pc)
                    && f.counts.div_errors == 0
                    && f.counts.side_gap == 0
                    && f.counts.side_guard == 0
                    && !f.sites.iter().filter_map(|s| s.any_target()).any(links)
                    && f.own.ebp_deps.is_some();
                ok.then_some(pc)
            })
            .collect();
        let mut arg_reach: BTreeMap<u32, i32>;
        loop {
            let all_calls_keep_ebp = |f: &FuncFacts, kept: &BTreeSet<u32>| {
                f.sites
                    .iter()
                    .filter(|s| s.kind == SiteKind::Call)
                    .all(|s| s.outside.is_none() && s.target.is_some_and(|t| kept.contains(&t)))
            };
            arg_reach = self
                .funcs
                .iter()
                .map(|(&pc, f)| {
                    let ebp_ok = !f.own.has_was_ebp || all_calls_keep_ebp(f, &keeps_ebp);
                    let hides = f.own.hides_with(&keeps_ebp);
                    // Nor is known what the code the program wrote at a guard reads, or the
                    // code a `ret` to an address the function pushed goes on at.
                    let clean = !f.own.states.is_empty()
                        && !f.own.has_any
                        && ebp_ok
                        && f.counts.side_guard == 0
                        && f.counts.rets_elsewhere == 0
                        && f.live.fs_stores == 0
                        && !shares.contains(&pc)
                        && !(around.skip)(pc)
                        && (hides & ARGS != 0)
                        && !f.live.args_indexed
                        && !f.sites.iter().filter_map(|s| s.any_target()).any(links);
                    let mut reach = if clean {
                        f.own
                            .top
                            .max(if f.own.has_was_ebp {
                                f.own.was_ebp_top
                            } else {
                                0
                            })
                            .saturating_sub(4)
                            .max(0)
                    } else {
                        i32::MAX
                    };
                    if clean && let Cleanup::Known(n) = f.sum.cleanup {
                        reach = reach.max(n.max(0));
                    }
                    (pc, reach)
                })
                .collect();
            let mut again = true;
            while std::mem::take(&mut again) {
                for (&pc, f) in &self.funcs {
                    let cur = arg_reach[&pc];
                    if cur == i32::MAX {
                        continue;
                    }
                    let mut next = cur;
                    for s in &f.sites {
                        let g_reach = if s.outside.is_some() {
                            i32::MAX
                        } else if let Some(t) = s.target {
                            arg_reach.get(&t).copied().unwrap_or(i32::MAX)
                        } else {
                            i32::MAX
                        };
                        if g_reach == i32::MAX {
                            next = i32::MAX;
                            break;
                        }
                        let Some(esp) = s.esp else {
                            next = i32::MAX;
                            break;
                        };
                        let need = match s.kind {
                            SiteKind::Jump => esp.saturating_add(g_reach).max(0),
                            SiteKind::Call => {
                                let reach = esp.saturating_add(g_reach);
                                if reach > 0 {
                                    reach.saturating_sub(4).max(0)
                                } else {
                                    0
                                }
                            }
                        };
                        next = next.max(need);
                    }
                    if next > cur {
                        arg_reach.insert(pc, next);
                        again = true;
                    }
                }
            }
            let drop: Vec<u32> = keeps_ebp
                .iter()
                .copied()
                .filter(|pc| {
                    let f = &self.funcs[pc];
                    if f.sum.kept & (1 << EBP) != 0 && f.sum.reads & (1 << EBP) == 0 {
                        return false;
                    }
                    if f.own.hides_with(&keeps_ebp) & LOCALS == 0 {
                        return true;
                    }
                    let Some(deps) = &f.own.ebp_deps else {
                        return true;
                    };
                    deps.iter().any(|&(t, call_d, saved_d)| {
                        if !keeps_ebp.contains(&t) {
                            return true;
                        }
                        if let Some(sd) = saved_d {
                            let reach = arg_reach.get(&t).copied().unwrap_or(i32::MAX);
                            reach == i32::MAX || call_d.saturating_add(reach) > sd
                        } else {
                            false
                        }
                    })
                })
                .collect();
            if drop.is_empty() {
                break;
            }
            for pc in drop {
                keeps_ebp.remove(&pc);
            }
        }
        // Strictly closed cleanup: functions whose entire transitive call graph consists of clean
        // lowered functions with proved `Cleanup::Known(n)` (no indirect/external calls, no
        // `DivError`, no gap/guard side exits, no unproved guesses).
        let mut closed: BTreeMap<u32, i32> = self
            .funcs
            .iter()
            .filter_map(|(&pc, f)| {
                let Cleanup::Known(n) = f.sum.cleanup else {
                    return None;
                };
                let ok = !f.own.states.is_empty()
                    && f.live.fs_stores == 0
                    && !shares.contains(&pc)
                    && !(around.skip)(pc)
                    && f.counts.calls_indirect == 0
                    && f.counts.div_errors == 0
                    && f.counts.rets_elsewhere == 0
                    && f.counts.side_gap == 0
                    && f.counts.side_guard == 0
                    && !f.sites.iter().filter_map(|s| s.any_target()).any(links)
                    && f.sites.iter().all(|s| {
                        s.outside.is_none()
                            && s.target.is_some()
                            && s.esp.is_some()
                            && !matches!(s.popped, Popped::Guess(_))
                    });
                ok.then_some((pc, n))
            })
            .collect();
        let mut again = true;
        while std::mem::take(&mut again) {
            let drop: Vec<u32> = closed
                .keys()
                .copied()
                .filter(|pc| {
                    self.funcs[pc]
                        .sites
                        .iter()
                        .any(|s| s.target.is_none_or(|t| !closed.contains_key(&t)))
                })
                .collect();
            if !drop.is_empty() {
                for pc in drop {
                    closed.remove(&pc);
                }
                again = true;
            }
        }
        (self.funcs.iter())
            .filter(|&(&pc, f)| {
                !f.own.states.is_empty()
                    && f.live.fs_stores == 0
                    && !shares.contains(&pc)
                    && !(around.skip)(pc)
                    && !f.sites.iter().filter_map(|s| s.any_target()).any(links)
            })
            .map(|(&pc, f)| {
                let mut hides = f.own.hides_with(&keeps_ebp);
                // The first argument is four above the entry esp.
                if of(pc, f, &direct, &pointer) < f.own.top.saturating_sub(4) {
                    hides &= !ARGS;
                }
                let mut calls = BTreeMap::new();
                for s in f.sites.iter().filter(|s| s.kind == SiteKind::Call) {
                    let info = if s.outside.is_some() {
                        CallInfo {
                            arg_reach: None,
                            closed_cleanup: None,
                        }
                    } else if let Some(t) = s.target {
                        let reach = arg_reach.get(&t).copied().filter(|&r| r < i32::MAX);
                        let cleanup = closed.get(&t).copied();
                        CallInfo {
                            arg_reach: reach,
                            closed_cleanup: cleanup,
                        }
                    } else {
                        CallInfo {
                            arg_reach: None,
                            closed_cleanup: None,
                        }
                    };
                    calls
                        .entry(s.at)
                        .and_modify(|prev: &mut CallInfo| {
                            prev.arg_reach = match (prev.arg_reach, info.arg_reach) {
                                (Some(a), Some(b)) => Some(a.max(b)),
                                _ => None,
                            };
                            if prev.closed_cleanup != info.closed_cleanup {
                                prev.closed_cleanup = None;
                            }
                        })
                        .or_insert(info);
                }
                let mut states = f.own.states.clone();
                let all_keep_ebp = f
                    .sites
                    .iter()
                    .filter(|s| s.kind == SiteKind::Call)
                    .all(|s| {
                        s.outside.is_none() && s.target.is_some_and(|t| keeps_ebp.contains(&t))
                    });
                if all_keep_ebp {
                    for st in states.values_mut() {
                        if let Av::Was(d, Why::CalleeWrites(_, k)) = st.regs[EBP]
                            && k as usize == EBP
                        {
                            st.regs[EBP] = Av::Entry(ESP as u8, d);
                        }
                    }
                }
                let has_any = f.own.has_any || (f.own.has_was_ebp && !all_keep_ebp);
                (
                    pc,
                    Frame {
                        hides,
                        has_any,
                        opt,
                        states,
                        calls,
                    },
                )
            })
            .collect()
    }
}
