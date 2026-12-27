//! Register contracts at a direct guest CALL. A block's parameters are its
//! incoming register file. Merely passing parameter k on as k is neither a
//! use nor a definition. Do not assume a platform ABI or trust a saved
//! register reloaded from guest memory to still hold its old value.

use super::*;

const ALL: u32 = (1 << NP) - 1;
const GPRS: u32 = ALL & !(1 << P_FLAGS | 1 << 6);

#[derive(Clone, Copy, Debug)]
pub(super) struct Summary {
    pub live: u32,
    pub may: u32,
    pub must: u32,
}

impl Summary {
    /// Not ESP, which the CALL itself writes, nor the flags, which are the
    /// caller's only where the callee reads them.
    pub fn preserved(self) -> u32 {
        GPRS & !self.may
    }

    pub fn overwritten(self) -> u32 {
        GPRS & self.must & !self.live
    }
}

#[derive(Clone, Copy)]
struct Defs {
    may: u32,
    must: u32,
}

impl Defs {
    fn join(self, slot: &mut Option<Self>) -> bool {
        if let Some(prev) = slot {
            let old = *prev;
            prev.may |= self.may;
            prev.must &= self.must;
            old.may != prev.may || old.must != prev.must
        } else {
            *slot = Some(self);
            true
        }
    }
}

/// Absence means the full CPU can be observed. Calls, polls, traps, side
/// exits and helpers that can observe the CPU are barriers. Start at the
/// resolved primary PC, never at one of the alternate dispatch entries.
pub(super) fn summary(r: &Region) -> Option<Summary> {
    summary_why(r).ok()
}

/// `summary`, or what rules it out.
pub(super) fn summary_why(r: &Region) -> Result<Summary, &'static str> {
    if r.split {
        return Err("split function");
    }
    if r.hooked {
        return Err("hooked");
    }
    if r.blocks.len() > 64 {
        return Err("more than 64 blocks");
    }
    let entry = r.entries.iter().find(|e| e.0 == r.pc);
    let entry = entry.ok_or("no primary entry")?.1 as usize;
    let mut incoming = vec![None; r.blocks.len()];
    let mut work = vec![entry];
    incoming[entry] = Some(Defs { may: 0, must: 0 });
    let mut returns = None;
    let mut live = 0;
    let mut numeric = None;
    while let Some(i) = work.pop() {
        let block = &r.blocks[i];
        let before = incoming[i].ok_or("no state at a block")?;
        let mut read = |v: V| {
            if let Op::Param(k) = block.ops[v as usize] {
                live |= (1 << k) & !before.must;
            }
        };
        for op in &block.ops {
            let target = match op {
                Op::Br(t) => t,
                Op::BrIf(cond, t) => {
                    read(*cond);
                    t
                }
                Op::Param(_) | Op::Const(_) => continue,
                // A counted hand-over reads no CPU state (llvm_leaf.rs
                // return_body), so the registers can stay values.
                Op::Spin(false) => continue,
                // Clearing a register with XOR or SUB does not consume
                // its old value. Any other flag uses are explicit SSA.
                Op::Bin(Bin::Xor | Bin::Sub, a, b) if a == b => continue,
                Op::Load { .. }
                | Op::Store { .. }
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..) => {
                    inputs(op, &mut read);
                    continue;
                }
                // The leaf check excludes any x87 helper that can observe
                // the Context. Numeric operations can still read incoming
                // registers, including the addresses of floating-point
                // loads and stores.
                Op::X87(_) | Op::LoadState(_) | Op::StoreState(..)
                    if *numeric.get_or_insert_with(|| leaf::eligible(r)) =>
                {
                    inputs(op, &mut read);
                    continue;
                }
                _ => return Err(barrier(op)),
            };
            let args = match target {
                Target::Block(e) if e.poll.is_none() => &e.args,
                Target::Out(x) if x.kind == EXIT_RET => {
                    read(x.pc);
                    &x.state
                }
                Target::Block(_) => return Err("loop that polls"),
                Target::Out(x) => return Err(side_exit(x.kind)),
            };
            let changed = changed_args(block, args);
            for (k, &v) in args.iter().enumerate() {
                if changed & (1 << k) != 0 {
                    read(v);
                }
            }
            let after = Defs {
                may: before.may | changed,
                must: before.must | changed,
            };
            match target {
                Target::Block(e) => {
                    if after.join(&mut incoming[e.to as usize]) {
                        work.push(e.to as usize);
                    }
                }
                Target::Out(_) => {
                    after.join(&mut returns);
                }
            }
        }
    }
    let Defs { may, must } = returns.ok_or("no return")?;
    if body::intra_frame_ret_blocks(r).into_iter().any(|b| b) {
        return Err("intra-frame ret");
    }
    Ok(Summary { live, may, must })
}

/// What an op that lets other code see the CPU is, for the report (`refusals`).
fn barrier(op: &Op) -> &'static str {
    match op {
        Op::Call(c) if c.cont.is_none() => "call without a continuation",
        Op::Call(_) => "call",
        Op::DivError { .. } | Op::Div { .. } => "division",
        Op::Spin(_) => "loop that may wait",
        Op::Barrier => "loop barrier",
        Op::X87(_) => "x87",
        Op::LoadState(k) | Op::StoreState(k, _) if *k <= S_FLAGS => "register read from the CPU",
        Op::LoadState(_) | Op::StoreState(..) => "x87 or vector state",
        Op::RepStr { .. } => "rep movs or stos",
        _ if op.is_helper() => "runtime helper",
        _ if vector(op) => "vector op",
        // Named by no test case, so that the report shows a new kind of op.
        _ => "other op",
    }
}

/// An op on vector registers or their singles and doubles, for the report.
pub(super) fn vector(op: &Op) -> bool {
    matches!(
        op,
        Op::Sd(_)
            | Op::F32ToI32(_)
            | Op::F32ToI32Near(_)
            | Op::I32ToF32(_)
            | Op::RtF32(..)
            | Op::F32Sqrt(_)
            | Op::Ldmxcsr(_)
            | Op::Stmxcsr
            | Op::MaskMov { .. }
            | Op::Load64(_)
            | Op::Load128(_)
            | Op::Store64(..)
            | Op::Store128(..)
            | Op::Packed { .. }
            | Op::PackedLane { .. }
            | Op::FCmp64(..)
    )
}

fn side_exit(kind: u32) -> &'static str {
    match kind {
        EXIT_JUMP | EXIT_NEXT => "jump out of the function",
        EXIT_TRAP => "trap",
        EXIT_GUARD => "self-modified code",
        EXIT_UNWIND => "unwinding exit",
        _ => "other exit",
    }
}

/// What this module and llvm_leaf.rs refuse `r`, for tc's refused.tsv: passing the registers of
/// a direct call as values, and, in a function without calls, inlining it.
pub(super) fn refusals(r: &Region) -> Vec<(&'static str, &'static str)> {
    let mut v = Vec::new();
    if let Err(why) = summary_why(r).and_then(|s| Signature::new_why(r, s)) {
        v.push(("direct call", why));
    }
    let calls = r.blocks.iter().flat_map(|b| &b.ops);
    if !calls.clone().any(|op| matches!(op, Op::Call(_))) {
        v.extend(leaf::refusal(r).map(|why| ("leaf", why)));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_register_inputs() {
        let mut ops = (0..NP as u32).map(Op::Param).collect::<Vec<_>>();
        let mut state: [V; NP] = std::array::from_fn(|i| i as V);
        state[0] = 2;
        ops.extend([
            Op::X87(X87::PushI32(0)),
            Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(1))),
            Op::X87(X87::StoreF64(5)),
            Op::X87(X87::Pop),
            Op::StoreState(S_FCC, 3),
        ]);
        let c4 = ops.len() as V;
        ops.push(Op::Const(4));
        let sp = ops.len() as V;
        ops.push(Op::Bin(Bin::Add, 6, c4));
        state[6] = sp;
        ops.push(Op::Br(Target::Out(Exit {
            kind: EXIT_RET,
            pc: 6,
            at: 0,
            count: 0,
            frame: 0,
            next: 0,
            flags: u32::MAX,
            incomplete: false,
            state,
        })));
        let mut r = Region {
            entries: vec![(0, 0)],
            blocks: vec![Block { pc: 0, ops }],
            ..Region::default()
        };
        let s = summary(&r).unwrap();
        assert_eq!(s.live, 1 | 2 | 4 | 8 | (1 << 5) | (1 << 6));
        assert_eq!(s.overwritten(), 0);
        assert_eq!(s.preserved(), GPRS & !1);
        assert!(Signature::new(&r, s).is_none());
        r.blocks[0].ops[NP] = Op::X87(X87::PushF64(1, 7));
        let s = summary(&r).unwrap();
        assert_eq!(s.overwritten(), 1);
        assert_ne!(s.live & (1 << 7), 0);
        for barrier in [
            Op::LoadState(S_FLAGS),
            Op::StoreState(S_FCW, 3),
            Op::RepStr {
                movs: true,
                size: 4,
                seg: 3,
                state,
            },
        ] {
            r.blocks[0].ops[NP + 4] = barrier;
            assert!(summary(&r).is_none());
        }
    }

    #[test]
    fn direct_register_flow() {
        // ECX conditional, EDX read to define EAX, EBX modified on
        // one arm only. A backedge can define ECX after its first use.
        let params = || (0..NP as u32).map(Op::Param).collect::<Vec<_>>();
        let same: [V; NP] = std::array::from_fn(|i| i as V);
        let edge = |to, args| {
            Target::Block(Edge {
                to,
                args,
                count: 0,
                poll: None,
            })
        };
        let mut entry = params();
        let mut arm = same;
        arm[3] = 2;
        entry.push(Op::BrIf(1, edge(1, arm)));
        entry.push(Op::Br(edge(1, same)));
        let mut body = params();
        let mut again = same;
        again[1] = 3;
        body.push(Op::BrIf(1, edge(1, again)));
        let c4 = body.len() as V;
        body.push(Op::Const(4));
        let sp = body.len() as V;
        body.push(Op::Bin(Bin::Add, 6, c4));
        let mut state = same;
        state[0] = 2;
        state[6] = sp;
        body.push(Op::Br(Target::Out(Exit {
            kind: EXIT_RET,
            pc: 6,
            at: 0,
            count: 0,
            frame: 0,
            next: 0,
            flags: u32::MAX,
            incomplete: false,
            state,
        })));
        let mut r = Region {
            entries: vec![(0, 0), (1, 1)],
            blocks: vec![Block { pc: 0, ops: entry }, Block { pc: 1, ops: body }],
            ..Region::default()
        };
        let s = summary(&r).unwrap();
        assert_eq!(s.live, (1 << 1) | (1 << 2) | (1 << 3) | (1 << 6));
        assert_eq!(s.may, 1 | (1 << 1) | (1 << 3) | (1 << 6));
        assert_eq!(s.must, 1 | (1 << 6));
        assert_eq!(s.overwritten(), 1);
        assert_eq!(s.preserved(), GPRS & !s.may);
        r.split = true;
        assert!(summary(&r).is_none());
        r.split = false;
        r.blocks[1].ops.insert(NP, Op::LoadState(S_FLAGS));
        assert!(summary(&r).is_none());
    }
}

/// Pass a small set of input words and return one guest result alongside
/// the actual RET PC. Other clobbers use their normal output slots. This
/// bounds both the argument list and the size of the aggregate return.
#[derive(Clone, Copy, Debug)]
pub(super) struct Signature {
    pub pc: u32,
    pub entry: usize,
    pub inputs: u32,
    pub outputs: u32,
    pub result: u32,
    pub pop: i32,
    /// Load indices in the primary block. Use one shared signature
    /// per callee, with at most two extra arguments.
    pub words: [Option<usize>; 2],
}

impl Signature {
    pub fn new(r: &Region, s: Summary) -> Option<Self> {
        Self::new_why(r, s).ok()
    }

    /// `new`, or what rules it out.
    pub fn new_why(r: &Region, s: Summary) -> Result<Self, &'static str> {
        // An output set on only some paths must also be available as an
        // input for the paths where it is unchanged. A function that reads
        // the flags it is entered with has no signature (`read_flags`).
        let inputs = (s.live | (s.may & !s.must) | 1 << 6) & !(1 << P_FLAGS);
        let results = s.may & GPRS;
        if results == 0 {
            return Err("no register result");
        }
        if inputs.count_ones() > 5 {
            return Err("more than five registers in");
        }
        if vec_mask(r) != 0 {
            return Err("x87 or vector state");
        }
        let entry = r.entries.iter().find(|e| e.0 == r.pc);
        let entry = entry.ok_or("no primary entry")?.1 as usize;
        let mut offsets = vec![None; r.blocks.len()];
        offsets[entry] = Some(0i32);
        let mut todo = vec![entry];
        let mut pop = None;
        while let Some(i) = todo.pop() {
            let ops = &r.blocks[i].ops;
            for op in ops {
                let (Op::Br(t) | Op::BrIf(_, t)) = op else {
                    continue;
                };
                let sp = match t {
                    Target::Block(e) => e.args[6],
                    Target::Out(x) => x.state[6],
                };
                let Some((6, delta)) = ranges::displacement(ops, sp) else {
                    return Err("ESP computed");
                };
                let end = offsets[i].ok_or("no state at a block")?.wrapping_add(delta);
                let slot = match t {
                    Target::Block(e) => {
                        if offsets[e.to as usize].is_none() {
                            todo.push(e.to as usize);
                        }
                        &mut offsets[e.to as usize]
                    }
                    Target::Out(_) => &mut pop,
                };
                if *slot.get_or_insert(end) != end {
                    return Err("paths leave ESP different");
                }
            }
        }
        // Do not emit unreachable secondary entries with unproved exits.
        if offsets.contains(&None) {
            return Err("block the entry doesn't reach");
        }
        let pop = pop.ok_or("no return")?;
        if pop <= 0 {
            return Err("intra-frame ret");
        }
        Ok(Self {
            pc: r.pc,
            entry,
            inputs,
            outputs: s.may | 1 << P_FLAGS,
            result: results.trailing_zeros(),
            pop,
            words: [None; 2],
        })
    }

    pub fn local(self) -> u32 {
        1 << self.result | 1 << 6
    }

    pub fn head(self, define: bool) -> String {
        let mut args = vec!["ptr %st".to_string(), "ptr %mem".to_string()];
        for k in 0..NP {
            if self.inputs & (1 << k) != 0 {
                args.push(format!("i32 %e{k}"));
            }
        }
        for (k, _) in self.words.iter().flatten().enumerate() {
            args.push(format!("i32 %word{k}"));
        }
        args.push("i64 %dead_return".into());
        let what = if define { "define" } else { "declare" };
        let suffix = if define { " {" } else { "" };
        format!(
            "{what} hidden {{ i32, i32 }} @t_{:x}_fast({}){suffix}",
            self.pc,
            args.join(", ")
        )
    }
}

/// An entry used only by inlined callers does not need an external copy.
/// Check again at emission time against the actual resolver and inline plan.
pub(super) fn signatures(
    regions: &[Region],
    summaries: &HashMap<u32, Summary>,
    available: &impl Fn(u32) -> bool,
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> HashMap<u32, Signature> {
    let by_pc: HashMap<_, _> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut signatures = HashMap::new();
    for caller in regions {
        if !leaf::independent(caller, true) {
            continue;
        }
        let mut selected = None;
        for b in &caller.blocks {
            let Some(pc) = candidate(b) else { continue };
            let Some(&summary) = summaries.get(&pc) else {
                continue;
            };
            if signatures.contains_key(&pc) {
                continue;
            }
            let inline = selected.get_or_insert_with(|| {
                leaf::select(
                    caller,
                    &by_pc,
                    &|p| available(p).then(|| format!("tcc_{p:x}")),
                    callee_pop,
                )
            });
            if !inline.iter().any(|r| r.pc == pc)
                && let Some(mut sig) = Signature::new(by_pc[&pc], summary)
            {
                if let Some(inputs) = args::inputs(b, by_pc[&pc]) {
                    let budget = (6 - sig.inputs.count_ones()) as usize;
                    for (dst, (i, _)) in sig.words.iter_mut().take(budget).zip(inputs) {
                        *dst = Some(i);
                    }
                }
                signatures.insert(pc, sig);
            }
        }
    }
    signatures
}

pub(super) fn candidate(b: &Block) -> Option<u32> {
    let Op::Call(c) = b.ops.last()? else {
        return None;
    };
    c.cont?;
    let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
        return None;
    };
    // A blocked call returns the target PC. It must not be mistaken
    // for a successful return to its own continuation.
    (pc != c.exit.next).then_some(pc)
}

#[derive(Clone, Copy)]
pub(super) struct Site {
    pub signature: Signature,
    words: [Option<V>; 2],
}

impl Signature {
    pub fn site(self, b: &Block, callee: &Region) -> Option<Site> {
        let mut words = [None; 2];
        if self.words[0].is_some() {
            let proven = args::inputs(b, callee)?;
            for (dst, index) in words.iter_mut().zip(self.words.into_iter().flatten()) {
                let &(_, value) = proven.iter().find(|&&(i, _)| i == index)?;
                *dst = Some(value);
            }
        }
        Some(Site {
            signature: self,
            words,
        })
    }
}

impl Lx<'_> {
    // In parallel mode perform the actual load at the original guest
    // instruction. The serialized path can consume the caller's word.
    pub(super) fn load_argument(&mut self, me: &str, addr: V, size: u8, arg: usize) {
        let current = self.cur.clone();
        let (shared, join) = (self.fresh("arg_read"), self.fresh("arg_ready"));
        let _ = writeln!(
            self.body,
            "  br i1 %serial_args, label %{join}, label %{shared}, !prof !5"
        );
        self.label(shared.clone());
        let prev_cache = self.cache_write;
        self.cache_write = false;
        let p = self.guest_ptr(addr, me, false);
        self.cache_write = prev_cache;
        let ty = if size == 4 { "i32" } else { "i8" };
        if matches!(self.tso_mode, tso::TsoMode::Always | tso::TsoMode::Dynamic) {
            self.emit_ordered_load(addr, &p, ty, size, "volatile ", "", &format!("{me}read"));
        } else {
            let _ = writeln!(
                self.body,
                "  {me}read = load volatile {ty}, ptr {p}, align 1, !tbaa !4"
            );
        }
        let shared_value = if size == 4 {
            format!("{me}read")
        } else {
            assert_eq!(size, 1);
            let _ = writeln!(self.body, "  {me}wide = zext i8 {me}read to i32");
            format!("{me}wide")
        };
        let shared_end = self.cur.clone();
        let _ = writeln!(self.body, "  br label %{join}");
        self.label(join);
        let mask = if size == 4 { -1 } else { 255 };
        let _ = writeln!(
            self.body,
            "  {me}arg = phi i32 [ %word{arg}, %{current} ], [ {shared_value}, %{shared_end} ]\n  {me} = and i32 {me}arg, {mask}"
        );
    }

    pub(super) fn call_values(&mut self, me: &str, c: &Call, site: Site) -> Vec<String> {
        let sig = site.signature;
        let (run, blocked) = self.depth_guard(me);
        self.label(blocked);
        self.commit_masked(&c.exit.state, !(1 << 6));
        self.store_state(param_off(6), &format!("{me}sp"));
        self.vec_leave();
        self.ret_tc(EXIT_UNWIND, &sig.pc.to_string());
        self.label(run);
        self.declare(sig.head(false));
        let mut vals: Vec<_> = c.exit.state.iter().map(|&v| self.val(v)).collect();
        vals[6] = format!("{me}sp");
        let mut args = vec!["ptr %st".to_string(), "ptr %mem".to_string()];
        for (k, v) in vals.iter().enumerate() {
            if sig.inputs & (1 << k) != 0 {
                args.push(format!("i32 {v}"));
            }
        }
        for v in site.words.into_iter().flatten() {
            args.push(format!("i32 {}", self.val(v)));
        }
        let expected = self.dead_return(c, sig.pc).map_or(-1, i64::from);
        args.push(format!("i64 {expected}"));
        let args_s = args.join(", ");
        self.fn_rec
            .call_from_args(&format!("t_{:x}_fast", sig.pc), &args_s);
        let _ = writeln!(
            self.body,
            "  {me}pair = call {{ i32, i32 }} @t_{:x}_fast({args_s})
  {me}r = extractvalue {{ i32, i32 }} {me}pair, 0
  {me}value = extractvalue {{ i32, i32 }} {me}pair, 1
  {me}popped = add i32 {me}sp, {}",
            sig.pc, sig.pop
        );
        for (k, v) in vals.iter_mut().enumerate() {
            if k == 6 {
                *v = format!("{me}popped");
            } else if k == sig.result as usize {
                *v = format!("{me}value");
            } else if sig.outputs & (1 << k) != 0 {
                *v = self.load_state(param_off(k as u32));
            }
        }
        vals
    }

    /// A redirected return needs the real CPU.
    /// The callee has already published its secondary outputs. Preserved
    /// inputs need writing only if they were pending at the call.
    pub(super) fn flush_call(
        &mut self,
        c: &Call,
        fast: Option<Site>,
        inline: Option<&Region>,
        args: &[String],
    ) {
        if let Some(site) = fast {
            let sig = site.signature;
            self.commit_masked(&c.exit.state, !(sig.outputs | sig.local()));
            for k in [sig.result, 6] {
                self.store_state(param_off(k), &args[k as usize]);
            }
        } else if let Some(summary) = inline.and_then(|r| self.summaries?.get(&r.pc)) {
            // An inlined call wrote into a private frame. Both a denied
            // call and a redirected return carry the caller's pending
            // inputs. A return can also carry new values in any output.
            let pending = self.dirty | changed_args(&self.r.blocks[self.bi], &c.exit.state);
            let writes = pending | summary.may | (1 << 6) | (1 << P_FLAGS);
            for (k, arg) in args.iter().enumerate() {
                if writes & (1 << k) != 0 {
                    self.store_state(param_off(k as u32), arg);
                }
            }
        } else {
            self.flush_regs(args);
        }
    }

    pub(super) fn return_values(&mut self, sig: Signature, x: &Exit) {
        assert_eq!(x.kind, EXIT_RET);
        let name = self.fresh("pair");
        let pc = self.val(x.pc);
        let result = self.val(x.state[sig.result as usize]);
        let _ = writeln!(
            self.body,
            "  %{name}pc = insertvalue {{ i32, i32 }} poison, i32 {pc}, 0
  %{name}out = insertvalue {{ i32, i32 }} %{name}pc, i32 {result}, 1
  ret {{ i32, i32 }} %{name}out"
        );
    }
}
