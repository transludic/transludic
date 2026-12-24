//! Fold pure recursive calls into bounded loops. Prove the
//! recurrence on the lowered IR, including the effects on the caller's
//! registers and stack. Leave the original calls available for side entries,
//! interrupts, depth limits and frames spanning a page boundary.

use super::*;

#[path = "llvm_recur_flags.rs"]
mod recur_flags;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Reg(usize),
    // AX written, EAX high half unchanged. AH after shifting by 8.
    Ax(u32),
    Ah(u32),
    Comparison,
    Const(u32),
    Sp(i32),
    Ret,
    Arg(i32),
    Nonzero(i32),
    Recurse,
    First,
    Second,
    Combine(&'static str),
    // A possible set of bits. Used to prove that the epilogue kills all
    // flags that either callee could have produced.
    Bits(u32),
    ReturnedFlags,
}
use Value::*;

const FLAGS: u32 = 0x8c5; // OF, SF, ZF, PF, CF
type State = [Value; NP];

impl Value {
    fn bits(self) -> u32 {
        match self {
            Const(k) | Bits(k) => k,
            _ => u32::MAX,
        }
    }

    fn bin(op: Bin, a: Self, b: Self) -> Option<Self> {
        use Bin::*;
        Some(match (op, a, b) {
            (And, ReturnedFlags, Const(k)) if k & FLAGS == 0 => Const(0),
            (_, ReturnedFlags, _) | (_, _, ReturnedFlags) => return None,
            (Add | Sub, Sp(x), Const(k)) => Sp(if op == Add {
                x.wrapping_add(k as i32)
            } else {
                x.wrapping_sub(k as i32)
            }),
            (Add | Sub, Arg(x), Const(k)) => Arg(if op == Add {
                x.wrapping_add(k as i32)
            } else {
                x.wrapping_sub(k as i32)
            }),
            (GeS | GeU, Arg(0), Const(2)) => Recurse,
            (And, Arg(x), Arg(y)) if x == y => Arg(x),
            (Ne, Arg(x) | Nonzero(x), Const(0)) => Nonzero(x),
            (op, First, Second) | (op, Second, First) => Combine(match op {
                Add => "add",
                Mul => "mul",
                And => "and",
                Or => "or",
                Xor => "xor",
                _ => return None,
            }),
            (And, x, y) => Bits(x.bits() & y.bits()),
            (Or | Xor, x, y) => Bits(x.bits() | y.bits()),
            (Shl, x, Const(k)) if k < 32 => Bits(x.bits() << k),
            (Eq | Ne | LtU | LtS | LeU | LeS | GtU | GtS | GeU | GeS, _, _) => Bits(1),
            (Add | Sub | Mul | Shl | ShrS | ShrU, _, _) => Bits(u32::MAX),
            _ => return None,
        })
    }
}

// Simulate a straight-line path. All guest accesses must be dword pushes
// or reads from this activation. Never assume a value below ESP survives a call.
#[derive(Clone, Default)]
struct Frame {
    pushes: Vec<Value>,
}

impl Frame {
    fn eval(&mut self, ops: &[Op], inputs: State) -> Option<Vec<Value>> {
        let mut v = Vec::with_capacity(ops.len());
        for op in ops {
            v.push(match *op {
                Op::Param(k) => inputs[k as usize],
                Op::Const(k) => Const(k),
                Op::Bin(op, a, b) => Value::bin(op, v[a as usize], v[b as usize])?,
                Op::Eqz(a) if v[a as usize] != ReturnedFlags => Bits(1),
                Op::Popcnt(a) if v[a as usize] != ReturnedFlags => Bits(63),
                Op::Store { size: 4, addr, val } => {
                    if v[addr as usize] != Sp(-4 * (self.pushes.len() as i32 + 1)) {
                        return None;
                    }
                    self.pushes.push(v[val as usize]);
                    Bits(0)
                }
                Op::Load { size: 4, addr, .. } => match v[addr as usize] {
                    Sp(4) => Arg(0),
                    Sp(0) => Ret,
                    Sp(k) if k < 0 && k % 4 == 0 => *self.pushes.get((k / -4 - 1) as usize)?,
                    _ => return None,
                },
                _ => return None,
            });
        }
        Some(v)
    }

    fn call<'a>(&mut self, block: &'a Block, regs: State, pc: u32) -> Option<(&'a Call, State)> {
        let (Op::Call(c), ops) = block.ops.split_last()? else {
            return None;
        };
        let v = self.eval(ops, regs)?;
        let state = c.exit.state.map(|x| v[x as usize]);
        (v[c.exit.pc as usize] == Const(pc) && state[6] == Sp(-4 * self.pushes.len() as i32))
            .then_some((c, state))
    }

    fn result(&mut self, block: &Block, regs: State) -> Option<Value> {
        let (Op::Br(Target::Out(x)), ops) = block.ops.split_last()? else {
            return None;
        };
        let len = self.pushes.len();
        let v = self.eval(ops, regs)?;
        let state = x.state.map(|x| v[x as usize]);
        let mut restored = std::array::from_fn(Reg);
        restored[0] = state[0];
        restored[6] = Sp(4);
        restored[8] = state[8];
        (x.kind == EXIT_RET
            && v[x.pc as usize] == Ret
            && state == restored
            && state[8].bits() & !FLAGS == 0
            && self.pushes.len() == len)
            .then_some(state[0])
    }
}

pub(super) struct Plan {
    pub(super) first: usize,
    last: B,
    index: usize,
    saved: usize,
    base: [i32; 2],
    combine: &'static str,
    next: i32,
}

pub(super) fn plan(r: &Region, entry: usize) -> Option<Plan> {
    if r.blocks.len() != 5 {
        return None;
    }
    let (Op::Br(Target::Block(base)), before) = r.blocks[entry].ops.split_last()? else {
        return None;
    };
    let (Op::BrIf(cond, Target::Block(rec)), ops) = before.split_last()? else {
        return None;
    };
    let mut regs = std::array::from_fn(Reg);
    regs[6] = Sp(0);
    // tc resets flags at the function's own entry.
    regs[8] = Const(0);
    let mut frame = Frame::default();
    let v = frame.eval(ops, regs)?;
    if rec.poll.is_some() || base.poll.is_some() || v[*cond as usize] != Recurse {
        return None;
    }
    let [Reg(index)] = frame.pushes[..] else {
        return None;
    };
    let base = match frame.clone().result(
        &r.blocks[base.to as usize],
        base.args.map(|x| v[x as usize]),
    )? {
        Arg(0) => [0, 1],
        Const(k) => [k as i32; 2],
        _ => return None,
    };
    let first = rec.to as usize;
    let (a, mut state) = frame.call(&r.blocks[first], rec.args.map(|x| v[x as usize]), r.pc)?;
    let [_, Reg(saved), Arg(-2)] = frame.pushes[..] else {
        return None;
    };
    if state[index] != Arg(0)
        || index == saved
        || [0, 6, 8].contains(&index)
        || [0, 6, 8].contains(&saved)
    {
        return None;
    }
    // Inductive hypothesis: a subcall restores everything except EAX,
    // arithmetic flags and the stack below its argument.
    state[0] = First;
    state[8] = Bits(FLAGS);
    let (b, mut state) = frame.call(&r.blocks[a.cont? as usize], state, r.pc)?;
    let last = b.cont?;
    let mut expected = regs;
    expected[0] = state[0];
    expected[6] = Sp(-16);
    expected[8] = state[8];
    expected[index] = Arg(-1);
    expected[saved] = First;
    if state != expected || frame.pushes.last() != Some(&Arg(-1)) {
        return None;
    }
    state[0] = Second;
    state[8] = ReturnedFlags;
    let Combine(combine) = frame.result(&r.blocks[last as usize], state)? else {
        return None;
    };
    Some(Plan {
        first,
        last,
        index,
        saved,
        base,
        combine,
        next: b.exit.next as i32,
    })
}

impl Plan {
    pub(super) fn emit(&self, lx: &mut Lx<'_>, c: &Call) {
        let n = lx.val(c.exit.state[self.index]);
        let Self {
            base: [zero, one],
            next,
            combine,
            last,
            ..
        } = *self;
        // First call's frame starts 16 bytes below the parent, second
        // call's 20 bytes below. The latter descends one level further
        // and completely overwrites the former, including its return PC.
        // Recreate that final stack image bottom up alongside the values.
        // The outer frame already has the first three pushes.
        let _ = writeln!(
            lx.body,
            r#"  %depth = sub i32 {n}, 1
  %room = call i32 @tcir_recursion_room(ptr %st)
  %fits = icmp ule i32 %depth, %room
  %small = icmp ule i32 %depth, 64
  %bounded = and i1 %fits, %small
  %bytes = mul i32 %depth, 20
  %saved = sub i32 %e6, 4
  %page = and i32 %saved, 4095
  %same = icmp uge i32 %page, %bytes
  %fold = and i1 %bounded, %same
  br i1 %fold, label %bottom, label %calls
bottom:
  %low = sub i32 %saved, %bytes
  %addr = zext i32 %low to i64
  %leaf = getelementptr i8, ptr %mem, i64 %addr
  store i32 1, ptr %leaf, align 1, !tbaa !4
  %start = getelementptr i8, ptr %leaf, i64 4
  br label %recurrence
recurrence:
  %i = phi i32 [ 2, %bottom ], [ %inc, %step ]
  %a = phi i32 [ {zero}, %bottom ], [ %b, %step ]
  %b = phi i32 [ {one}, %bottom ], [ %value, %step ]
  %frame = phi ptr [ %start, %bottom ], [ %up, %step ]
  store i32 {next}, ptr %frame, align 1, !tbaa !4
  %arg2 = getelementptr i8, ptr %frame, i64 4
  %prev = sub i32 %i, 1
  store i32 %prev, ptr %arg2, align 1, !tbaa !4
  %done = icmp eq i32 %i, {n}
  br i1 %done, label %finish, label %step
step:
  %arg1 = getelementptr i8, ptr %frame, i64 8
  %older = sub i32 %i, 2
  store i32 %older, ptr %arg1, align 1, !tbaa !4
  %tmp = getelementptr i8, ptr %frame, i64 12
  store i32 %b, ptr %tmp, align 1, !tbaa !4
  %idx = getelementptr i8, ptr %frame, i64 16
  store i32 %i, ptr %idx, align 1, !tbaa !4
  %value = {combine} i32 %a, %b
  %inc = add i32 %i, 1
  %up = getelementptr i8, ptr %frame, i64 20
  br label %recurrence
finish:
  %sp = sub i32 %e6, 16"#
        );
        lx.cur = "finish".into();
        // Let the ordinary epilogue compute the result, flags and RET.
        let mut args: Vec<_> = (0..NP).map(|k| format!("%e{k}")).collect();
        args[0] = "%b".into();
        args[self.index] = "%prev".into();
        args[self.saved] = "%a".into();
        args[6] = "%sp".into();
        args[8] = "0".into();
        lx.edge(last, args);
        lx.label("calls".into());
    }
}

// Keep a running depth instead of recursive host frames. One call site
// needs no additional state. With multiple sites, compare each guest RET
// with its caller's expected PC, even when the guest rewrote the stack.
#[derive(Clone, Copy)]
pub(super) struct SelfLoop {
    entry: B,
    cont: B,
    next: i32,
    multiple: bool,
    relative: bool,
    dead_flags: bool,
    repeat: Option<(B, B, B)>,
}

// A full chunk takes a real call, never a synthetic trampoline exit.
// Keep the native stack cost per guest frame small even for deep recursion.
const FRAMES: usize = 64;

pub(super) fn self_loop(r: &Region, entry: usize, leaves: &[&Region]) -> Option<SelfLoop> {
    let mut helper = false;
    let mut plan = None;
    let mut sites = Vec::new();
    let mut dead_flags = true;
    let mut repeated = false;
    for (bi, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::Load { .. }
                | Op::Store { .. } => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {}
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {}
                Op::Call(c)
                    if matches!(b.ops[c.exit.pc as usize], Op::Const(pc) if pc == r.pc)
                        && c.exit.next != r.pc
                        && !sites.contains(&c.exit.next)
                        && sites.len() < 4 =>
                {
                    sites.push(c.exit.next);
                    dead_flags &= c.flags_dead;
                    // When the continuation loops back to the recursive
                    // call, keep the actual depth for its repeated limit
                    // check. Reconstructing it costs an extra live value
                    // across the loop and can spill guest registers.
                    let cont = c.cont?;
                    repeated |= r.blocks.get(cont as usize)?.ops.iter().any(|op| {
                        matches!(op, Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                            if e.to as usize == bi)
                    });
                    plan = Some(SelfLoop {
                        entry: entry as B,
                        cont,
                        next: c.exit.next as i32,
                        multiple: sites.len() > 1,
                        relative: sites.len() > 1 && !repeated,
                        dead_flags,
                        repeat: None,
                    });
                }
                // A return-only integer leaf cannot observe private depth.
                // A guarded integer helper can observe it on a nested call
                // or tail exit, so call_primary publishes the real depth.
                Op::Call(c)
                    if c.cont.is_some()
                        && matches!(b.ops[c.exit.pc as usize], Op::Const(pc)
                            if pc != r.pc && pc != c.exit.next && leaves.iter().any(|l|
                                l.pc == pc && vec_mask(l) == 0
                                && (leaf::inline_return(l) || leaf::guarded_body(l, true)))) =>
                {
                    helper = true;
                }
                // No operation may inspect the Context or exit to a helper
                // while the logical depth and registers are private.
                _ => return None,
            }
        }
    }
    // A redirected helper return can resume the one continuation
    // below. Leave several possible destinations to ordinary calls.
    let mut plan = plan.filter(|p| !helper || !p.multiple)?;
    if !plan.multiple {
        plan.repeat = inner_loop(r, plan.cont);
    }
    Some(plan)
}

// A loop containing a recursive call can exit at either the header
// or the latch. Once RET itself has become a backedge, LLVM may put
// the shared epilogue in the middle of the loop's ordinary path.
fn inner_loop(r: &Region, cont: B) -> Option<(B, B, B)> {
    let branches = |b: &Block| {
        let Op::Br(Target::Block(fall)) = b.ops.last()? else {
            return None;
        };
        b.ops.iter().find_map(|op| match op {
            Op::BrIf(_, Target::Block(e)) => Some((e.to, fall.to)),
            _ => None,
        })
    };
    for (i, b) in r.blocks.iter().enumerate().skip(cont as usize) {
        if let Some((head, exit)) = branches(b)
            && head < cont
            && exit as usize > i
            && let Some((end, body)) = branches(&r.blocks[head as usize])
            && end == exit
            && body > head
            && body < cont
            && matches!(r.blocks[exit as usize].ops.last(), Some(Op::Br(Target::Out(x))) if x.kind == EXIT_RET)
        {
            return Some((head, i as B, exit));
        }
    }
    None
}

impl SelfLoop {
    pub(super) fn branch_hint(self, bi: usize, t: &Target) -> &'static str {
        match (self.repeat, t) {
            (Some((head, _, exit)), Target::Block(e)) if bi == head as usize && e.to == exit => {
                ", !prof !18"
            }
            (Some((head, latch, _)), Target::Block(e)) if bi == latch as usize && e.to == head => {
                ", !prof !{!\"branch_weights\", i32 16, i32 1}"
            }
            _ => "",
        }
    }

    // %active holds either a chunk index or an absolute depth. Subtract
    // initial() for an array index and add offset() for runtime depth.
    // Single-site loops can call helpers that require an absolute depth.
    fn initial(self) -> &'static str {
        if self.relative { "0" } else { "%outer" }
    }

    fn offset(self) -> &'static str {
        if self.relative { "%outer" } else { "0" }
    }

    pub(super) fn init(self, out: &mut String) {
        let _ = writeln!(
            out,
            "  %active = alloca i32, align 4
  %depth_off = load i64, ptr @tcir_depth_off
  %depth_ptr = getelementptr i8, ptr %st, i64 %depth_off
  %outer = load i32, ptr %depth_ptr, align 4, !tbaa !9
  store i32 {}, ptr %active, align 4",
            self.initial()
        );
        if self.multiple {
            // Slot zero permits checking a return before testing depth.
            // A matching guest PC alone never identifies an inner frame.
            let _ = writeln!(
                out,
                "  %continuations = alloca [{} x i32], align 4
  store i32 0, ptr %continuations, align 4
  %parents = getelementptr i32, ptr %continuations, i32 1",
                FRAMES + 1
            );
        }
    }

    pub(super) fn descend(self, lx: &mut Lx<'_>, c: &Call, me: &str) {
        let (go, blocked) = (lx.fresh("descend"), lx.fresh("blocked"));
        let mut args = c.exit.state.map(|v| lx.val(v));
        let next = c.exit.next as i32;
        // The previous increment was below the sampled u32 limit,
        // so outer + index cannot wrap, even if that limit changed.
        let position = if self.relative { "index" } else { "depth" };
        let _ = writeln!(
            lx.body,
            "  {me}sp = sub i32 {}, 4
  {me}addr = zext i32 {me}sp to i64
  {me}ptr = getelementptr i8, ptr %mem, i64 {me}addr
  store i32 {next}, ptr {me}ptr, align 1, !tbaa !4
  {me}{position} = load i32, ptr %active, align 4",
            args[6]
        );
        if self.relative {
            let _ = writeln!(lx.body, "  {me}depth = add nuw i32 {me}index, %outer");
        }
        let _ = writeln!(
            lx.body,
            "  {me}limit = load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4, !tbaa !9
  {me}ok = icmp ult i32 {me}depth, {me}limit
  br i1 {me}ok, label %{go}, label %{blocked}, !prof !5"
        );
        args[6] = format!("{me}sp");
        lx.label(blocked);
        lx.flush_regs(&args);
        lx.ret_tc(EXIT_UNWIND, &lx.val(c.exit.pc));
        lx.label(go);
        let _ = writeln!(
            lx.body,
            "  {me}child = add nuw i32 {me}{position}, 1\n  store i32 {me}child, ptr %active, align 4"
        );
        args[P_FLAGS as usize] = "0".into();
        if self.multiple {
            let (looped, spill) = (lx.fresh("looped"), lx.fresh("spill"));
            if !self.relative {
                let _ = writeln!(lx.body, "  {me}index = sub nuw i32 {me}depth, %outer");
            }
            let _ = writeln!(
                lx.body,
                "  {me}slot = getelementptr i32, ptr %parents, i32 {me}index
  store i32 {next}, ptr {me}slot, align 4
  {me}room = icmp ult i32 {me}index, {}
  br i1 {me}room, label %{looped}, label %{spill}, !prof !5",
                FRAMES - 1
            );
            lx.label(spill);
            lx.flush_regs(&args);
            lx.body += "  br label %next_chunk\n";
            lx.label(looped);
        }
        lx.edge(self.entry, args.into());
    }

    /// A leaf returned to a PC other than its own continuation. The
    /// caller is unwinding, but the parent of this activation may still
    /// recognize the PC. Reproduce finish(EXIT_UNWIND) before resuming
    /// that parent, with the leaf's committed registers and flags.
    pub(super) fn leaf_redirect(self, lx: &mut Lx<'_>, me: &str) {
        assert!(!self.multiple);
        let (resume, leave) = (lx.fresh("ancestor"), lx.fresh("leave"));
        let _ = writeln!(
            lx.body,
            "  {me}pending = icmp ne i32 {me}depth, %outer
  {me}ancestor = icmp eq i32 {me}r, {}
  {me}resume = and i1 {me}pending, {me}ancestor
  br i1 {me}resume, label %{resume}, label %{leave}",
            self.next
        );
        lx.label(resume);
        lx.declare("declare i32 @tcir_finish(ptr, i32, i64) cold".into());
        let _ = writeln!(
            lx.body,
            "  store i32 {me}depth, ptr %depth_ptr, align 4, !tbaa !9
  {me}mark = call i32 @tcir_finish(ptr %st, i32 {}, i64 {})
  store i32 %outer, ptr %depth_ptr, align 4, !tbaa !9
  {me}parent = sub nuw i32 {me}depth, 1
  store i32 {me}parent, ptr %active, align 4",
            lx.r.pc,
            ((EXIT_UNWIND as u64) << 32) | self.next as u32 as u64
        );
        let args = (0..NP as u32)
            .map(|k| lx.load_state(param_off(k)))
            .collect();
        lx.edge(self.cont, args);
        lx.label(leave);
    }

    pub(super) fn resume(self, lx: &mut Lx<'_>, x: &Exit) {
        let (outer, inner) = (lx.fresh("outer"), lx.fresh("inner"));
        let me = format!("%{}", lx.fresh("level"));
        let pc = lx.val(x.pc);
        let _ = writeln!(
            lx.body,
            "  {me} = load i32, ptr %active, align 4
  {me}pending = icmp ne i32 {me}, {}",
            self.initial()
        );
        let flags = x.state[P_FLAGS as usize];
        let discard = self.dead_flags && lx.guarded_return;
        let partial = discard
            && !matches!(
                lx.r.blocks[lx.bi].ops[flags as usize],
                Op::Const(_) | Op::Param(_)
            );
        // With a looping call site and a separate base RET, avoid
        // joining the base case to the general unwinder. A single shared
        // epilogue already does the comparison once.
        let base = self.multiple && !self.relative && discard && lx.r.blocks.iter().enumerate().any(|(i, b)| {
            i != lx.bi && matches!(b.ops.last(), Some(Op::Br(Target::Out(exit))) if exit.kind == EXIT_RET)
        });
        if self.multiple && (partial || base) {
            // All continuations kill arithmetic flags. A redirected RET
            // and an outer return still need the complete expression.
            let (quick, full) = (lx.fresh("quick"), lx.fresh("full"));
            let _ = writeln!(
                lx.body,
                "  {me}idx = sub nuw i32 {me}, {}
  {me}addr = getelementptr i32, ptr %continuations, i32 {me}idx
  {me}expected = load i32, ptr {me}addr, align 4
  {me}same = icmp eq i32 {me}expected, {pc}
  {me}quick = and i1 {me}same, {me}pending
  br i1 {me}quick, label %{quick}, label %{full}, !prof !5",
                self.initial()
            );
            lx.label(quick);
            let mut args = x.state.map(|v| lx.val(v)).to_vec();
            let _ = writeln!(
                lx.body,
                "  {me}kept = and i32 {}, {}",
                lx.val(flags),
                !FLAGS as i32
            );
            args[P_FLAGS as usize] = format!("{me}kept");
            // This edge already checked both the logical depth and the
            // parent's saved PC. Pop exactly one frame and resume directly,
            // leaving the unwinder to handle chunk returns and redirects.
            let _ = writeln!(
                lx.body,
                "  {me}popped = sub nuw i32 {me}, 1\n  store i32 {me}popped, ptr %active, align 4"
            );
            Self::matched(lx, &pc, &args);
            lx.label(full);
        }
        let _ = writeln!(
            lx.body,
            "  br i1 {me}pending, label %{inner}, label %{outer}"
        );
        lx.label(inner);
        if self.multiple {
            let mut args = x.state.map(|v| lx.val(v)).to_vec();
            args.push(pc);
            lx.edge(lx.r.blocks.len() as B, args);
        } else {
            let (go, redirect) = (lx.fresh("resume"), lx.fresh("redirect"));
            let _ = writeln!(
                lx.body,
                "  {me}match = icmp eq i32 {pc}, {}
  br i1 {me}match, label %{go}, label %{redirect}, !prof !5",
                self.next
            );
            lx.label(redirect);
            lx.commit_state(&x.state);
            lx.ret_tc(EXIT_UNWIND, &pc);
            lx.label(go);
            let _ = writeln!(
                lx.body,
                "  {me}parent = sub nuw i32 {me}, 1\n  store i32 {me}parent, ptr %active, align 4"
            );
            // Only a matching inner RET reaches this continuation. When
            // it overwrites all arithmetic flags, pass just the other bits
            // so LLVM can sink flag packing onto the two full exits.
            let mut args = x.state.map(|v| lx.val(v));
            if partial {
                let _ = writeln!(
                    lx.body,
                    "  {me}kept = and i32 {}, {}",
                    lx.val(flags),
                    !FLAGS as i32
                );
                args[P_FLAGS as usize] = format!("{me}kept");
            }
            lx.edge(self.cont, args.into());
        }
        lx.label(outer);
    }

    /// Share the chunk boundary and return dispatcher among all the call
    /// sites. The extra block after the guest blocks takes the RET PC and
    /// registers from every local RET and from the nested chunk.
    pub(super) fn finish(self, lx: &mut Lx<'_>, mut edges: Vec<(String, Vec<String>)>) {
        if !self.multiple {
            return;
        }
        // The guard and the guest push have already run. Materialize
        // logical depth for the whole child, including an unwind.
        let pc = lx.r.pc;
        let offset = self.offset();
        let initial = self.initial();
        lx.label("next_chunk".into());
        lx.declare("declare i32 @tcir_finish(ptr, i32, i64) cold".into());
        let _ = writeln!(
            lx.body,
            "  %chunk_size = load i32, ptr %active, align 4
  %chunk_depth = add nuw i32 {offset}, %chunk_size
  store i32 %chunk_depth, ptr %depth_ptr, align 4, !tbaa !9
  %chunk_res = call i64 @t_{pc:x}(ptr %st, ptr %mem, i32 {pc})
  %chunk_ret = call i32 @tcir_finish(ptr %st, i32 {pc}, i64 %chunk_res)
  store i32 %outer, ptr %depth_ptr, align 4, !tbaa !9"
        );
        let mut child: Vec<_> = (0..NP)
            .map(|k| lx.load_state(param_off(k as u32)))
            .collect();
        child.push("%chunk_ret".into());
        let join = lx.r.blocks.len();
        lx.edge(join as B, child);
        edges.extend(lx.incoming.remove(&join).unwrap());
        lx.label(format!("b{join}"));
        let mut values = Vec::new();
        for k in 0..=NP {
            let args = edges
                .iter()
                .map(|(from, args)| format!("[ {}, %{from} ]", args[k]))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(lx.body, "  %returned{k} = phi i32 {args}");
            values.push(format!("%returned{k}"));
        }
        let pc = values.pop().unwrap();
        let regs = &values[..];
        // A redirected RET can resume an older continuation. Discard intervening
        // frames in order, applying the same EXIT_UNWIND effect as a real call.
        let (pop, found) = (lx.fresh("pop"), lx.fresh("found"));
        let (redirect, leave, retry) = (lx.fresh("redirect"), lx.fresh("leave"), lx.fresh("retry"));
        let me = format!("%{}", lx.fresh("parent"));
        let _ = writeln!(
            lx.body,
            "  br label %{pop}
{pop}:
  {me}depth = load i32, ptr %active, align 4
  {me} = sub nuw i32 {me}depth, 1
  store i32 {me}, ptr %active, align 4
  {me}index = sub nuw i32 {me}, {initial}
  {me}slot = getelementptr i32, ptr %parents, i32 {me}index
  {me}next = load i32, ptr {me}slot, align 4
  {me}match = icmp eq i32 {me}next, {pc}
  br i1 {me}match, label %{found}, label %{redirect}, !prof !5
{redirect}:
  {me}more = icmp ne i32 {me}, {initial}
  br i1 {me}more, label %{retry}, label %{leave}"
        );
        lx.label(leave);
        lx.flush_regs(regs);
        lx.ret_tc(EXIT_UNWIND, &pc);
        lx.label(retry);
        lx.flush_regs(regs);
        let _ = writeln!(
            lx.body,
            "  {me}actual = add nuw i32 {offset}, {me}
  store i32 {me}actual, ptr %depth_ptr, align 4, !tbaa !9
  {me}lo = zext i32 {pc} to i64
  {me}result = or i64 {me}lo, {}
  {me}marked = call i32 @tcir_finish(ptr %st, i32 {}, i64 {me}result)
  store i32 %outer, ptr %depth_ptr, align 4, !tbaa !9
  br label %{pop}",
            (EXIT_UNWIND as u64) << 32,
            lx.r.pc
        );
        lx.label(found);
        Self::matched(lx, &pc, regs);
    }

    // Multiple-site loops have no helper calls and every continuation
    // PC is unique. Both callers have checked the expected PC already.
    fn matched(lx: &mut Lx<'_>, pc: &str, regs: &[String]) {
        let mut targets = Vec::new();
        for b in &lx.r.blocks {
            if let Some(Op::Call(c)) = b.ops.last() {
                targets.push((c.exit.next as i32, c.cont.unwrap(), lx.fresh("resume")));
            }
        }
        let _ = writeln!(lx.body, "  switch i32 {pc}, label %{} [", targets[0].2);
        for (next, _, label) in &targets[1..] {
            let _ = writeln!(lx.body, "    i32 {next}, label %{label}");
        }
        lx.body += "  ]\n";
        for (_, cont, label) in targets {
            lx.label(label);
            lx.edge(cont, regs.to_vec());
        }
    }
}

/// A chain of checks for n == 0, 1, ..., step-1, followed by one self
/// call on n-step. The leaf cases can return different values. Keep the
/// leaf and a real call at each page boundary, folding the pushes in between.
#[derive(Clone, Copy)]
pub(super) struct Tail {
    pub(super) block: B,
    step: i32,
    delta: i32,
    next: i32,
}

pub(super) fn tail(r: &Region, entry: usize) -> Option<Tail> {
    let mut frame = Frame::default();
    let mut initial = std::array::from_fn(Reg);
    initial[6] = Sp(0);
    initial[8] = Const(0);
    let (mut at, mut regs) = (entry, initial);
    let mut step: i32 = 0;
    let mut seen = vec![false; r.blocks.len()];
    // Prove a single path to the call, with one immediate return per
    // excluded argument. Reject loops, polls, counted operations and writes.
    loop {
        if std::mem::replace(&mut seen[at], true) {
            return None;
        }
        let (term, ops) = r.blocks[at].ops.split_last()?;
        if matches!(term, Op::Call(_)) {
            break;
        }
        let Op::Br(Target::Block(fall)) = term else {
            return None;
        };
        let (edge, v) = if let Some(i) = ops.iter().position(|op| matches!(op, Op::BrIf(..))) {
            let Op::BrIf(cond, Target::Block(next)) = &ops[i] else {
                return None;
            };
            let v = frame.eval(&ops[..i], regs)?;
            if v[*cond as usize] != Nonzero(-step) || !frame.pushes.is_empty() {
                return None;
            }
            // Flag materialization can follow BrIf on the fall-through path.
            let mut base = ops.to_vec();
            base[i] = Op::Const(0);
            let values = frame.eval(&base, regs)?;
            if fall.poll.is_some() || std::mem::replace(&mut seen[fall.to as usize], true) {
                return None;
            }
            frame.result(
                &r.blocks[fall.to as usize],
                fall.args.map(|x| values[x as usize]),
            )?;
            step += 1;
            (next, v)
        } else {
            (fall, frame.eval(ops, regs)?)
        };
        if edge.poll.is_some() || !frame.pushes.is_empty() {
            return None;
        }
        at = edge.to as usize;
        regs = edge.args.map(|x| v[x as usize]);
    }
    // Moving down one activation changes only EAX (an affine expression
    // of the argument) and ESP at this block. Replay its original operations
    // on the adjusted inputs, including the flags visible on a depth exit.
    let Arg(offset) = regs[0] else { return None };
    let mut expected = initial;
    expected[0] = regs[0];
    expected[8] = regs[8];
    if step == 0 || regs != expected || regs[8].bits() != 0 {
        return None;
    }
    let (c, mut state) = frame.call(&r.blocks[at], regs, r.pc)?;
    let last = c.cont? as usize;
    expected[0] = state[0];
    expected[6] = Sp(-4);
    expected[8] = state[8];
    if state != expected || frame.pushes != [Arg(-step)] || c.exit.next == r.pc || seen[last] {
        return None;
    }
    seen[last] = true;
    state[0] = First;
    state[8] = ReturnedFlags;
    if !seen.into_iter().all(|x| x) || frame.result(&r.blocks[last], state)? != First {
        return None;
    }
    Some(Tail {
        block: at as B,
        step,
        delta: (-step).wrapping_sub(offset),
        next: c.exit.next as i32,
    })
}

impl Tail {
    /// Fold at most the current page. Leave the last call to the normal
    /// block so it handles the base case and every possible unwind.
    pub(super) fn prepare(self, lx: &mut Lx<'_>, args: &mut [String]) {
        let Self {
            step, delta, next, ..
        } = self;
        let (n, sp) = (&args[0], &args[6]);
        // depth excludes the real call. Do not skip a single call if
        // this chain can run out of depth or an interrupt is pending.
        // Bound the optimization to two pages worth of activations. Each
        // chunk stays on one page, including the argument of the real call.
        // The last pair becomes [ESP] and [ESP+4] when replaying its block.
        let _ = writeln!(
            lx.body,
            r#"  %arg = add i32 {n}, {delta}
  %depth = udiv i32 %arg, {step}
  %room = call i32 @tcir_recursion_room(ptr %st)
  %fits = icmp ult i32 %depth, %room
  %bounded = icmp ult i32 %depth, 1024
  %within = and i1 %fits, %bounded
  %push = sub i32 {sp}, 4
  %page = and i32 %push, 4095
  %one_page = icmp ule i32 %page, 4092
  %safe = and i1 %within, %one_page
  %limit = lshr i32 %page, 3
  %short = icmp ult i32 %depth, %limit
  %frames = select i1 %short, i32 %depth, i32 %limit
  %skip = select i1 %safe, i32 %frames, i32 0
  %empty = icmp eq i32 %skip, 0
  %bytes = shl i32 %skip, 3
  %offset = mul i32 %skip, {step}
  %shift_n = sub i32 {n}, %offset
  %shift_sp = sub i32 {sp}, %bytes
  br i1 %empty, label %replay, label %prepare
prepare:
  %top = zext i32 %push to i64
  %base = getelementptr i8, ptr %mem, i64 %top
  br label %pushes
pushes:
  %i = phi i32 [ 0, %prepare ], [ %inc, %pushes ]
  %frame = phi ptr [ %base, %prepare ], [ %down, %pushes ]
  %delta = mul i32 %i, {step}
  %val = sub i32 %arg, %delta
  store i32 %val, ptr %frame, align 1, !tbaa !4
  %rpc = getelementptr i8, ptr %frame, i64 -4
  store i32 {next}, ptr %rpc, align 1, !tbaa !4
  %down = getelementptr i8, ptr %frame, i64 -8
  %inc = add nuw i32 %i, 1
  %done = icmp eq i32 %inc, %skip
  br i1 %done, label %replay, label %pushes
replay:"#
        );
        lx.cur = "replay".into();
        args[0] = "%shift_n".into();
        args[6] = "%shift_sp".into();
    }
}

// A stack-passed f64 can implement the same recurrence. Record the complete
// sequence of x87 and memory effects, normalizing addresses relative to the
// original ESP. For each possible comparison result, prove the branch, the
// register transfers and the sole slot used. No private register ABI is
// assumed. The exact path stays available for every other entry state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Load(Value),
    Store(Value),
    Compare(Value),
    SetCc,
    ReadCc,
    ReadTop,
    Pop,
    Arithmetic(FOp, Value),
    ReturnAddress,
}

fn effects(ops: &[Op], regs: State, cc: u32) -> Option<(Vec<Value>, Vec<Effect>)> {
    use Effect::*;
    let mut trace = Vec::new();
    let mut values = Vec::with_capacity(ops.len());
    for op in ops {
        let v = |i: V| values[i as usize];
        let value = match *op {
            Op::Param(k) => regs[k as usize],
            Op::Const(k) => Const(k),
            Op::Bin(op, a, b) => match (op, v(a), v(b)) {
                (Bin::And, Reg(0), Const(0xffff0000)) => Ax(0),
                (Bin::Or, Ax(x), Const(y)) if y <= 0xffff => Ax(x | y),
                (Bin::ShrU, Ax(x), Const(8)) => Ah(x >> 8),
                (Bin::And, Ah(x), Const(y)) if y <= 0xff => Const(x & y),
                (Bin::And, Const(x), Const(y)) => Const(x & y),
                (Bin::Or, Const(x), Const(y)) => Const(x | y),
                (Bin::Shl, Const(x), Const(y)) if y < 32 => Const(x << y),
                (Bin::ShrU, Const(x), Const(y)) if y < 32 => Const(x >> y),
                (Bin::Eq, Const(x), Const(y)) => Const((x == y) as u32),
                (Bin::Ne, Const(x), Const(y)) => Const((x != y) as u32),
                _ => Value::bin(op, v(a), v(b))?,
            },
            Op::Eqz(a) => match v(a) {
                Const(x) => Const((x == 0) as u32),
                ReturnedFlags => return None,
                _ => Bits(1),
            },
            Op::Popcnt(a) => match v(a) {
                Const(x) => Const(x.count_ones()),
                ReturnedFlags => return None,
                _ => Bits(63),
            },
            Op::Load { size: 4, addr, .. } if v(addr) == Sp(0) => {
                trace.push(ReturnAddress);
                Ret
            }
            Op::StoreState(S_FCC, a) if v(a) == Comparison => {
                trace.push(SetCc);
                Bits(0)
            }
            Op::LoadState(S_FCC) => {
                trace.push(ReadCc);
                Const(cc)
            }
            Op::LoadState(S_FTOP) => {
                trace.push(ReadTop);
                Const(8)
            }
            Op::X87(x) => {
                trace.push(match x {
                    X87::LoadF64(a) => Load(v(a)),
                    X87::StoreF64(a) => Store(v(a)),
                    X87::Com(FSrc::Mem64(a)) => Compare(v(a)),
                    X87::Pop => Pop,
                    X87::Arith(op, 0, FSrc::Mem64(a)) => Arithmetic(op, v(a)),
                    _ => return None,
                });
                Comparison
            }
            _ => return None,
        };
        values.push(value);
    }
    Some((values, trace))
}

pub(super) struct FloatPlan {
    pub(super) first: usize,
    last: B,
    next: i32,
    one: u32,
    two: u32,
}

pub(super) fn floating(r: &Region) -> Option<FloatPlan> {
    use Effect::*;
    if r.split
        || r.blocks.len() != 5
        || r.blocks
            .iter()
            .filter(|b| matches!(b.ops.last(), Some(Op::Call(_))))
            .count()
            != 2
    {
        return None;
    }
    let block = |i: B| r.blocks[i as usize].ops.as_slice();
    let entry = r.entries.iter().find(|&&(pc, _)| pc == r.pc)?.1;
    let [
        ops @ ..,
        Op::BrIf(cond, Target::Block(rec)),
        Op::Br(Target::Block(base)),
    ] = block(entry)
    else {
        return None;
    };
    if rec.poll.is_some() || base.poll.is_some() {
        return None;
    }
    let mut initial = std::array::from_fn(Reg);
    initial[6] = Sp(0);
    initial[8] = Const(0);
    // Less than the threshold must take the base edge. Greater and equal
    // must recurse, independent of EAX's high word and all other registers.
    let path = |cc, edge: &Edge, branch| {
        let (v, trace) = effects(ops, initial, cc)?;
        let [
            Load(Sp(4)),
            Compare(Const(two)),
            SetCc,
            Pop,
            ReadCc,
            ReadTop,
        ] = trace[..]
        else {
            return None;
        };
        (v[*cond as usize] == Const(branch)).then(|| (two, edge.args.map(|k| v[k as usize])))
    };
    let (two, leaf) = path(0x100, base, 0)?;
    let finish = |i, regs| {
        let [ops @ .., Op::Br(Target::Out(exit))] = block(i) else {
            return None;
        };
        let (v, trace) = effects(ops, regs, 0)?;
        let state = exit.state.map(|k| v[k as usize]);
        let mut restored = initial;
        restored[0] = Ax(0x100);
        restored[6] = Sp(4);
        restored[8] = state[8];
        (exit.kind == EXIT_RET
            && v[exit.pc as usize] == Ret
            && state == restored
            && state[8].bits() & !FLAGS == 0)
            .then_some(trace)
    };
    let [Load(Const(one)), ReturnAddress] = finish(base.to, leaf)?[..] else {
        return None;
    };
    // Loading the threshold has already proved the page readable.
    if one >> 12 != two >> 12 || one & 4095 > 4088 || two & 4095 > 4088 {
        return None;
    }
    let call = |i, regs| {
        let [ops @ .., Op::Call(c)] = block(i) else {
            return None;
        };
        let (v, trace) = effects(ops, regs, 0)?;
        let state = c.exit.state.map(|k| v[k as usize]);
        let mut expected = initial;
        expected[0] = state[0];
        expected[6] = Sp(-16);
        expected[8] = state[8];
        if state != expected
            || !matches!(state[0], Ax(_))
            || !matches!(ops[c.exit.pc as usize], Op::Const(t) if t==r.pc)
        {
            return None;
        }
        Some((c.cont?, c.exit.next, trace))
    };
    let mut callee = initial;
    callee[0] = Ax(0x100);
    callee[6] = Sp(-16);
    callee[8] = ReturnedFlags;
    let (mid, _, first) = call(rec.to, path(0, rec, 1)?.1)?;
    // The guard reads the argument again after the first child argument
    // store. Prove the same address even on the unordered path, so it
    // cannot overwrite a NaN with an otherwise foldable argument.
    if call(rec.to, path(0x4000, rec, 1)?.1)?.2 != first
        || call(rec.to, path(0x4500, rec, 1)?.1)?.2 != first
        || first
            != [
                Load(Sp(4)),
                Arithmetic(FOp::Sub, Const(two)),
                Store(Sp(-16)),
                Pop,
            ]
    {
        return None;
    }
    let (last, next, second) = call(mid, callee)?;
    if second
        != [
            Store(Sp(-8)),
            Pop,
            Load(Sp(4)),
            Arithmetic(FOp::Sub, Const(one)),
            Store(Sp(-16)),
            Pop,
        ]
        || finish(last, callee)? != [Arithmetic(FOp::Add, Sp(-8)), ReturnAddress]
    {
        return None;
    }
    Some(FloatPlan {
        first: rec.to as usize,
        last,
        next: next as i32,
        one,
        two,
    })
}

impl FloatPlan {
    // Enter after the real argument push. Both subcalls use the same
    // addresses. The second completely replaces the first and descends
    // one level further. Its final leaf sets C0 and AX and every return
    // preserves them. Run the original outer epilogue to set the flags.
    // The control word's test ORs in the runtime's PC force (`@tcir_x87_pc_force`), as every
    // other x87 guard: PC = 24 is ignored by default.
    pub(super) fn emit(&self, lx: &mut Lx<'_>) {
        let top = lx.load_state(S_FTOP);
        let cw = lx.load_state(S_FCW);
        let Self {
            one,
            two,
            next,
            last,
            ..
        } = *self;
        let pc = lx.r.pc as i32;
        let page = two >> 12;
        let _ = writeln!(
            lx.body,
            r#"  %primary = icmp eq i32 %pc_in, {pc}
  %empty = icmp eq i32 {top}, 8
  %rpf = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2
  %rpg = zext i16 %rpf to i32
  %rcwf = or i32 {cw}, %rpg
  %mode = and i32 %rcwf, 3584
  %nearest = icmp eq i32 %mode, 512
  %plain = and i1 %empty, %nearest
  %start = and i1 %primary, %plain
  %page = lshr i32 %e6, 12
  %apart = icmp ne i32 %page, {page}
  %offset = and i32 %e6, 4095
  %whole = icmp ule i32 %offset, 4084
  %stack = and i1 %apart, %whole
  %check = and i1 %stack, %start
  br i1 %check, label %constants, label %calls
constants:
  %onep = getelementptr i8, ptr %mem, i64 {one}
  %twop = getelementptr i8, ptr %mem, i64 {two}
  %one = load double, ptr %onep, align 1, !tbaa !4
  %two = load double, ptr %twop, align 1, !tbaa !4
  %unit = fcmp oeq double %one, 1.0
  %pair = fcmp oeq double %two, 2.0
  %steps = and i1 %unit, %pair
  %sp64 = zext i32 %e6 to i64
  %sp = getelementptr i8, ptr %mem, i64 %sp64
  %argp = getelementptr i8, ptr %sp, i64 4
  %arg = load double, ptr %argp, align 1, !tbaa !4
  %lo = fcmp oge double %arg, 2.0
  %hi = fcmp ole double %arg, 65.0
  %small = and i1 %lo, %hi
  %candidate = and i1 %steps, %small
  br i1 %candidate, label %bounds, label %calls
bounds:
  %n = fptoui double %arg to i32
  %back = uitofp i32 %n to double
  %integer = fcmp oeq double %back, %arg
  %depth = sub i32 %n, 1
  %room = call i32 @tcir_recursion_room(ptr %st)
  %fits = icmp ule i32 %depth, %room
  %bytes = mul i32 %depth, 20
  %same = icmp uge i32 %offset, %bytes
  %space = and i1 %fits, %same
  %fold = and i1 %integer, %space
  br i1 %fold, label %bottom, label %calls
bottom:
  %low = sub i32 %e6, %bytes
  %addr = zext i32 %low to i64
  %leaf = getelementptr i8, ptr %mem, i64 %addr
  br label %recurrence
recurrence:
  %i = phi i32 [ 1, %bottom ], [ %inc, %recurrence ]
  %older = phi double [ %one, %bottom ], [ %prev, %recurrence ]
  %prev = phi double [ %one, %bottom ], [ %value, %recurrence ]
  %frame = phi ptr [ %leaf, %bottom ], [ %up, %recurrence ]
  store i32 {next}, ptr %frame, align 1, !tbaa !4
  %param = getelementptr i8, ptr %frame, i64 4
  %fi = uitofp i32 %i to double
  store double %fi, ptr %param, align 1, !tbaa !4
  %tmp = getelementptr i8, ptr %frame, i64 12
  store double %older, ptr %tmp, align 1, !tbaa !4
  %up = getelementptr i8, ptr %frame, i64 20
  %value = fadd double %prev, %older
  %inc = add i32 %i, 1
  %done = icmp eq i32 %inc, %n
  br i1 %done, label %finish, label %recurrence
finish:
  %slot = getelementptr double, ptr %vst, i64 7
  store double %prev, ptr %slot, align 8, !tbaa !2
  %high = and i32 %e0, -65536
  %ax = or i32 %high, 256
  %adjusted = sub i32 %e6, 16"#
        );
        lx.cur = "finish".into();
        lx.store_state(S_FTOP, "7");
        lx.store_state(S_FCC, "256");
        lx.store_state(param_off(0), "%ax");
        let mut args: Vec<_> = (0..NP).map(|k| format!("%e{k}")).collect();
        args[0] = "%ax".into();
        args[6] = "%adjusted".into();
        args[8] = "0".into();
        lx.edge(last, args);
        lx.label("calls".into());
    }
}
