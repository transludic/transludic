//! What a translated function's body does at its edges (deusex-web ticket 3023): how it calls,
//! how it leaves, and what it stores of the guest's state before either. Inside a body a guest
//! register is an SSA value; calls.rs has the form of a call on each target.
//!
//! Each of these has one place here:
//! - the return protocol (`come_back`): what a callee hands back, what the caller compares, and
//!   the way up when the callee went elsewhere;
//! - the store of the guest's return address (`push_return`);
//! - a runtime function that wants the registers in memory (`runtime`).
//!
//! A body leaves with word 0 on a normal return to the address its caller pushed at its entry
//! ESP (when entered at a non-split function's start). Any other exit is `(kind << 32) | pc`.
//! RET (0, non-zero pc): a middle body or split chunk returned to the address it popped.
//! JUMP (1): this activation is over and the program goes on at the address, in some caller's
//! activation or in none's (longjmp, an exception's handler, a wild return). UNWIND (13): the
//! call or jump to the address was refused (the depth bound, a request for attention); every
//! compiled caller passes it up as it is, and the trampoline goes on there. Through a frame of
//! Rust code it comes out as a JUMP, since `Context::unwinding` has no kind: right too, the
//! registers and the address are all there is.
//!
//! The x87 stack, MMX and XMM live in the state across calls (`carried`), and so do the flags
//! where a callee reads them at its entry or a caller after a return (`hand_flags`).
//!
//! Rust reaches a body through its C entry and the wrapper `t_X` (`wrapper`), which keep the
//! registers in the state, and the body reaches everything that isn't a body the same way. A
//! module has this form where `Links::row` is set; in the other one (llvm.rs `call_tc`) the
//! state holds the registers at every call.
use super::*;
use crate::calls::{Args, How, Leave, REGS, Row};
use runtime::exit_kind::{ATTN_OFF, DEPTH_OFF, EXIT_CHUNK, EXIT_TERMINATE, HOST_STACK_FLOOR_OFF};
use std::collections::{BTreeMap, BTreeSet};

/// Facts shared by all modules. A continuation identifies the activation
/// by its ESP (or EBP) relative to the function's entry ESP.
#[derive(Default, Debug, PartialEq)]
pub struct BodyFacts {
    pub owners: BTreeMap<u32, BTreeMap<u32, (bool, i32)>>,
    pub fp: BTreeSet<u32>,
    /// Functions proved to pop their own entry return address at every `EXIT_RET` without
    /// writing or escaping `[entry_esp, entry_esp+4)` (`prove_normal_returns`). `None`: compute
    /// on demand from `by_pc` / the region itself.
    pub normal_ret: Option<BTreeSet<u32>>,
    /// Per lowered non-split function: GPR mask (bits 0..8, excluding ESP) observable by some
    /// reachable caller, continuation, or outside caller after a normal return
    /// (`facts::return_regs`). Missing entry: all GPRs live (`facts::ALL`).
    pub ret_regs: BTreeMap<u32, u8>,
    /// Per direct call or tail-jump site `(caller_pc, site_at)` to a lowered non-split primary
    /// body: GPR mask (bits 0..8, excluding ESP) whose entry value may be observed by the
    /// callee, any side exit of the callee, or passed through to something observing it after
    /// the site. Missing entry: all GPRs live (`facts::ALL`).
    pub call_regs: BTreeMap<(u32, u32), u8>,
    /// Per call site `(caller_pc, site_at)` with an in-region continuation: GPR mask (bits
    /// 0..8, excluding ESP) observable on the normal continuation path. Missing entry: all GPRs
    /// live (`facts::ALL`).
    pub cont_regs: BTreeMap<(u32, u32), u8>,
    /// Per jump `(caller_pc, site_at)` to the word at the entry esp (`facts::Site::to_ret`).
    pub to_ret: BTreeSet<(u32, u32)>,
    /// Function entries that cut direct call / tail-jump / predicted-call cycles
    /// (`compute_cycle_cuts`). `None`: compute on demand from `by_pc` / the region itself.
    pub poll_entries: Option<BTreeSet<u32>>,
    /// Non-split primary bodies proved on `!depth_checked` rows to exit ONLY via normal
    /// `EXIT_RET` returning word `0` (no polls, no traps/div-errors/guards/open calls; all direct
    /// calls and tail-jumps target closed bodies). `None`: compute on demand.
    pub closed: Option<BTreeSet<u32>>,
    /// Subset of `closed` proved NEVER to read, write, or escape `[entry_esp, entry_esp+4)`
    /// (other than popping it solely for `EXIT_RET`), nor expose it to a nested call's argument
    /// reads or a tail-jump that reads it. Direct callers may elide the 4-byte return-address
    /// store (`push_return`). `None`: compute on demand.
    pub no_ret_addr: Option<BTreeSet<u32>>,
    /// Per non-split, non-hooked lowered function whose stack cleanup is statically known
    /// (`facts::Cleanup::Known(n)` with `n >= 0`): bytes popped past the return address (`ret n`).
    /// Used by `intra_frame_ret_blocks_with` (H281) to keep exact `ESP` after direct calls.
    pub ret_pop: BTreeMap<u32, i32>,
}

impl BodyFacts {
    /// Populate `to_ret`, and `ret_regs`, `call_regs`, and `cont_regs` from whole-module register
    /// liveness (`facts::Facts` + `facts::return_regs`). Sound under strict mode: never drops a register
    /// read by the callee, exposed to memory, observable at any side exit (`live_side`), or
    /// partially/wholly passed through (`Summary::through`) to a post-call observer.
    pub fn fill_regs(
        &mut self,
        facts: &crate::facts::Facts,
        callers: &crate::facts::Callers<'_>,
        pointer: u8,
    ) {
        use crate::facts::{ALL, Callers, SiteKind};
        // Functions with no in-module direct caller/jumper and not address-taken can only be
        // entered from outside the module (entry points, harness roots, dynamic entries), so
        // their callers may observe all returned registers.
        let mut called_direct = BTreeSet::new();
        for f in facts.funcs.values() {
            for s in &f.sites {
                if let Some(t) = s.target.and_then(|t| facts.func_of(t)) {
                    called_direct.insert(t);
                }
            }
        }
        let mut direct = callers.direct.clone();
        for &pc in facts.funcs.keys() {
            if !called_direct.contains(&pc) && !(callers.open)(pc) {
                direct.insert(pc);
            }
        }
        let callers = Callers {
            direct: &direct,
            ..*callers
        };
        let (ret_need, _) = crate::facts::return_regs(facts, &callers, pointer);
        for (&pc, f) in &facts.funcs {
            if f.split {
                continue;
            }
            let own_out = ret_need.get(&pc).copied().unwrap_or(ALL) & ALL;
            if own_out != ALL {
                self.ret_regs.insert(pc, own_out);
            }
            let mut site_cont: BTreeMap<u32, u8> = BTreeMap::new();
            let mut site_call: BTreeMap<u32, u8> = BTreeMap::new();
            for s in &f.sites {
                if s.to_ret {
                    self.to_ret.insert((pc, s.at));
                }
                if s.kind == SiteKind::Call {
                    let cont_mask = if s.cont.is_some() {
                        (s.regs_after[0] | s.regs_after[1] | (s.regs_after[2] & own_out)) & ALL
                    } else {
                        ALL
                    };
                    site_cont
                        .entry(s.at)
                        .and_modify(|m| *m |= cont_mask)
                        .or_insert(cont_mask);
                }
                let in_mask =
                    if s.outside.is_some() || (s.kind == SiteKind::Call && s.cont.is_none()) {
                        ALL
                    } else if let Some(callee) = s
                        .target
                        .and_then(|t| facts.funcs.get(&t))
                        .filter(|g| !g.split)
                    {
                        let through = callee.sum.through(0);
                        let mut m = 0u8;
                        for k in 0..8 {
                            if k == ESP {
                                continue;
                            }
                            let bit = 1u8 << k;
                            let callee_obs = (callee.sum.live | callee.sum.live_side) & bit != 0;
                            let post_bits = match s.kind {
                                SiteKind::Call => {
                                    s.bits_after[k]
                                        | if (s.regs_after[2] & own_out) & bit != 0 {
                                            !0
                                        } else {
                                            0
                                        }
                                }
                                SiteKind::Jump => {
                                    if own_out & bit != 0 {
                                        !0
                                    } else {
                                        0
                                    }
                                }
                            };
                            if callee_obs || (through[k] & post_bits != 0) {
                                m |= bit;
                            }
                        }
                        m
                    } else {
                        ALL
                    };
                site_call
                    .entry(s.at)
                    .and_modify(|m| *m |= in_mask)
                    .or_insert(in_mask);
            }
            for (at, mask) in site_cont {
                if mask != ALL {
                    self.cont_regs.insert((pc, at), mask);
                }
            }
            for (at, mask) in site_call {
                if mask != ALL {
                    self.call_regs.insert((pc, at), mask);
                }
            }
        }
    }
    pub(super) fn owner(&self, pc: u32) -> bool {
        self.owners
            .get(&pc)
            .is_some_and(|entries| !entries.is_empty())
    }

    // One switch per owner, shared by its cold edges. -1 cannot be a
    // zero-extended ESP. Subtraction wraps at the guest address width.
    fn frame(&self, out: &mut String, pc: u32) {
        let entries = &self.owners[&pc];
        let _ = writeln!(
            out,
            "define internal i64 @frame_{pc:x}(i32 %pc, i32 %sp, i32 %bp) noinline {{
  switch i32 %pc, label %unknown ["
        );
        for k in entries.keys() {
            let _ = writeln!(out, "    i32 {k}, label %at{k}");
        }
        let _ = writeln!(
            out,
            "    i32 {pc}, label %start\n  ]\nstart:\n  %entry = zext i32 %sp to i64\n  ret i64 %entry\nunknown:\n  ret i64 -1"
        );
        for (k, &(bp, offset)) in entries {
            let reg = if bp { "%bp" } else { "%sp" };
            let _ = writeln!(
                out,
                "at{k}:
  %e{k} = sub i32 {reg}, {offset}
  %z{k} = zext i32 %e{k} to i64
  ret i64 %z{k}"
            );
        }
        *out += "}\n";
    }
}

/// The eight guest registers, as operands, in the order of ir::Op::Param.
pub(super) type Regs = [String; 8];
const ESP: usize = P_ESP as usize;
const FLAGS: usize = P_FLAGS as usize;

/// A body's symbol: entered at the function's start or, where that is a body of its own
/// (`Row::mid_apart`), at another of its entries.
pub(super) fn symbol(pc: u32) -> String {
    format!("tr_{pc:x}")
}
pub(super) fn mid_symbol(pc: u32) -> String {
    format!("tm_{pc:x}")
}
/// The body that takes the entries of the function at `pc` other than its start.
fn other_entries(row: &Row, pc: u32) -> String {
    if row.mid_apart {
        mid_symbol(pc)
    } else {
        symbol(pc)
    }
}

/// Where the state pointer and the memory base are kept between calls, on a target whose
/// callees hand them back (`Row::returns_state`). opt makes values of both.
const STATE_SLOTS: &str = "  %st_at = alloca ptr, align 8\n  %mem_at = alloca ptr, align 8\n  store ptr %st, ptr %st_at, align 8\n  store ptr %mem, ptr %mem_at, align 8\n";
/// After it a block's text uses the state pointer and memory base of `STATE_SLOTS`.
const STATE_MARK: &str = "  ;state\n";

fn call_args<'a>(regs: &'a Regs, pc: &'a str) -> Args<'a> {
    Args {
        regs: regs.each_ref().map(String::as_str),
        st: "%st",
        mem: "%mem",
        pc,
    }
}

/// Whether a call finds the caller's x87 values in the state, where it may change them. If it
/// doesn't they are stored where the function is left instead: refused, or on the cold edge.
/// (The MMX and XMM registers have rules of their own: llvm_vec.rs.)
#[derive(Clone, Copy)]
struct Carried {
    x87: bool,
}

/// How a call came back.
enum Back {
    /// From a non-split primary body: word 0 is normal return; any non-zero word is already
    /// EXIT_JUMP or EXIT_UNWIND.
    Body(String),
    /// From a predicted-call join: i64 word where 0 is normal return and any non-zero word is
    /// already EXIT_JUMP or EXIT_UNWIND.
    Zero(String),
    /// From the runtime (or a split/middle body): i64 word where `next` is normal return and
    /// any other EXIT_RET must become EXIT_JUMP before going up.
    Runtime(String),
}

/// Shared cold materializer entries: `(spill_masks, Vec<(pred_label, regs, packed_word_i64)>)`.
/// Both refused calls (`EXIT_UNWIND | target`) and abnormal returns (`word | EXIT_JUMP`) share
/// ONE materialization block per unique mask set!
pub(super) type SpillGroups = Vec<(frame::SpillMasks, Vec<(String, Regs, String)>)>;

/// Emit `%mem + zext(folded_or_raw(addr))` into `out`, returning the resulting pointer SSA name.
pub(super) fn emit_mem_ptr(out: &mut String, addr: &str, prefix: &str, folded: bool) -> String {
    if folded {
        let mask = super::ranges::FOLD_MASK;
        let _ = writeln!(
            out,
            "  {prefix}f = and i32 {addr}, {mask}\n  {prefix}z = zext i32 {prefix}f to i64\n  {prefix}p = getelementptr i8, ptr %mem, i64 {prefix}z"
        );
    } else {
        let _ = writeln!(
            out,
            "  {prefix}z = zext i32 {addr} to i64\n  {prefix}p = getelementptr i8, ptr %mem, i64 {prefix}z"
        );
    }
    format!("{prefix}p")
}

/// Lazily computed per-function fallback proofs when `BodyFacts` doesn't pre-populate them (H44):
/// computed at most once per function using the target's `Row` instead of per call site.
#[derive(Default)]
pub(super) struct FallbackFacts {
    normal_ret: std::cell::OnceCell<BTreeSet<u32>>,
    closed: std::cell::OnceCell<BTreeSet<u32>>,
    no_ret_addr: std::cell::OnceCell<BTreeSet<u32>>,
}

/// Emit shared `%fspill_leave_N` blocks after the region's blocks.
pub(super) fn emit_spill_blocks(
    row: &Row,
    slots: &[frame::LocalSlot],
    addresses: Addresses,
    leaves: &SpillGroups,
) -> Vec<String> {
    let mut out = Vec::with_capacity(leaves.len());
    for (idx, (masks, edges)) in leaves.iter().enumerate() {
        let mut s = format!("fspill_leave_{idx}:\n");
        let regs: Regs = std::array::from_fn(|k| {
            let arms: Vec<String> = edges
                .iter()
                .map(|(l, r, _)| format!("[ {}, %{l} ]", r[k]))
                .collect();
            let v = format!("%fsl{idx}_r{k}");
            let _ = writeln!(s, "  {v} = phi i32 {}", arms.join(", "));
            v
        });
        let w_arms: Vec<String> = edges
            .iter()
            .map(|(l, _, w)| format!("[ {w}, %{l} ]"))
            .collect();
        let word = format!("%fsl{idx}_w");
        let _ = writeln!(s, "  {word} = phi i64 {}", w_arms.join(", "));
        if row.returns_state() {
            s += STATE_MARK;
        }
        let mut cur = format!("fspill_leave_{idx}");
        frame::emit_transfer(
            &mut s,
            &mut cur,
            slots,
            *masks,
            false,
            addresses,
            &format!("fsl{idx}"),
        );
        s += &row.ret_word(
            &format!("fsl{idx}_o"),
            &call_args(&regs, "0"),
            &word,
            "poison",
        );
        out.push(s);
    }
    out
}

impl Lx<'_> {
    pub(super) fn row(&self) -> &'static Row {
        self.row.expect("a tc function has a target")
    }

    /// True when this body handles middle entries separately from the primary body (`tm_X`).
    pub(super) fn is_separate_mid(&self) -> bool {
        self.mid && (self.row().mid_apart || self.internal_mid)
    }

    /// True when this body handles both primary and middle entries via `%at_start` (unpromoted wasm).
    pub(super) fn is_shared_mid(&self) -> bool {
        self.mid && !self.row().mid_apart && !self.internal_mid
    }

    /// Materialize promoted local frame slots in `masks` back to guest `%mem`.
    pub(super) fn materialize_slots(&mut self, masks: frame::SpillMasks, tag: &str) {
        if (masks.0 | masks.1) == 0 {
            return;
        }
        frame::emit_transfer(
            &mut self.body,
            &mut self.cur,
            self.frame.promoted_slots(),
            masks,
            false,
            self.addresses,
            tag,
        );
    }

    /// Reload promoted local frame slots in `masks` from guest `%mem`.
    pub(super) fn reload_slots(&mut self, masks: frame::SpillMasks, tag: &str) {
        if (masks.0 | masks.1) == 0 {
            return;
        }
        frame::emit_transfer(
            &mut self.body,
            &mut self.cur,
            self.frame.promoted_slots(),
            masks,
            true,
            self.addresses,
            tag,
        );
    }

    /// Branch to the shared `%fspill_leave_{idx}` cold block with pre-packed i64 exit word.
    fn branch_leave_spill(&mut self, regs: &Regs, word: String, cold_spill: frame::SpillMasks) {
        let idx = match self.leave_spills.iter().position(|(m, _)| *m == cold_spill) {
            Some(i) => i,
            None => {
                let i = self.leave_spills.len();
                self.leave_spills.push((cold_spill, Vec::new()));
                i
            }
        };
        self.leave_spills[idx]
            .1
            .push((self.cur.clone(), regs.clone(), word));
        let _ = writeln!(self.body, "  br label %fspill_leave_{idx}");
    }

    /// Leave with `EXIT_UNWIND` after materializing `cold_spill` promoted slots, sharing one cold
    /// block per unique mask set in integer functions.
    fn leave_unwind_spill(
        &mut self,
        regs: &Regs,
        t: u32,
        cold_spill: frame::SpillMasks,
        tag: &str,
    ) {
        if self.vmask == 0 && (cold_spill.0 | cold_spill.1) != 0 {
            if t != 0 {
                self.fn_rec.hand(t);
            }
            let word = ((u64::from(EXIT_UNWIND) << 32) | u64::from(t)).to_string();
            self.branch_leave_spill(regs, word, cold_spill);
            return;
        }
        self.materialize_slots(cold_spill, &format!("{tag}fs"));
        self.leave(regs, EXIT_UNWIND, &(t as i32).to_string());
    }

    /// The registers of an exit's or a call's state.
    fn regs(&self, state: &[V; NP]) -> Regs {
        std::array::from_fn(|k| self.val(state[k]))
    }

    fn store_regs(&mut self, regs: &Regs) {
        for (k, v) in regs.iter().enumerate() {
            self.store_state(param_off(k as u32), v);
        }
    }

    fn load_regs(&mut self) -> Regs {
        std::array::from_fn(|k| self.load_state(param_off(k as u32)))
    }

    /// The x87 values and vector registers this function holds go to the state.
    fn park(&mut self, tag: &str) {
        self.spill_fpu(tag);
        self.vec_leave();
    }

    /// The one place that decides which x87 values are carried over a call in the state. A
    /// return-only integer leaf can't touch any of them, so all stay local.
    fn carried(&self, leaf: Option<&Region>) -> Carried {
        Carried {
            x87: self.depth.is_some() || leaf.is_none_or(|l| vec_mask(l) != 0),
        }
    }

    /// What a call wants in the state.
    fn carry_out(&mut self, c: Carried, tag: &str) {
        if c.x87 {
            self.spill_fpu(tag);
        }
        self.vec_out();
    }

    /// Where the function is left at a call: what `carry_out` left out.
    fn carry_rest(&mut self, c: Carried, tag: &str) {
        if !c.x87 {
            self.spill_fpu(tag);
        }
        self.vec_leave();
    }

    /// Back from the state, in the block that goes on after a call. The registers come with the
    /// edge out of it (`vec_edge`).
    fn carry_back(&mut self, c: Carried, tag: &str, to: B) {
        if let Some(depths) = self.depths.filter(|_| c.x87) {
            let d = depths[&self.r.blocks[to as usize].pc];
            exchange(&mut self.body, d, true, tag);
        }
    }

    /// The body to call or jump to for guest address `pc`: of the function that has it as an
    /// entry, if that was lowered.
    fn body_of(&self, pc: u32) -> Option<String> {
        let owner = self.owner(pc)?;
        let r = self.by_pc?.get(&owner)?;
        if pc == owner {
            if pc == self.r.pc
                && let Some(sfx) = self.tso_suffix
            {
                Some(format!("{}_{sfx}", symbol(owner)))
            } else {
                Some(symbol(owner))
            }
        } else if r.entries.iter().any(|e| e.0 == pc) {
            Some(other_entries(self.row(), owner))
        } else {
            None
        }
    }

    /// The function that has `pc`, unless it's to be reached through the runtime.
    fn owner(&self, pc: u32) -> Option<u32> {
        let name = self.tc.and_then(|resolve| resolve(pc))?;
        u32::from_str_radix(name.strip_prefix("tcc_")?, 16).ok()
    }

    /// Whether the code at `pc` finds the flags of who enters it: a function's start only
    /// where the facts say it reads them, any other place always.
    fn flags_in(&self, pc: Option<u32>) -> bool {
        let (Some(pc), Some(reads)) = (pc, self.reads_flags) else {
            return true;
        };
        // A part of a function is entered from its other parts, in the middle of anything.
        // A hooked function's entry hook sees the full CPU state.
        let whole = self
            .by_pc
            .and_then(|m| m.get(&pc))
            .filter(|r| !r.split && !r.hooked);
        whole.is_none() || reads.contains(&pc)
    }

    /// The flags word for who is called or jumped to: `flags` where it reads them. Elsewhere
    /// only the direction flag could matter, to that function or one it calls, and by the
    /// calling convention that is clear at every call. The word in the state has it set only
    /// after a jump between parts of a function, or a step of the interpreter in one, with it
    /// set; so a function that writes it clears the word, and nobody else stores anything.
    fn hand_flags(&mut self, flags: &str, reads: bool) {
        if reads {
            self.store_state(S_FLAGS, flags);
        } else if self.writes_direction {
            self.store_state(S_FLAGS, "0");
        }
    }

    fn use_body(&mut self, name: &str) {
        let line = self.row().declare(name);
        self.declare(line.trim_end().to_string());
    }

    fn row_call(&mut self, tag: &str, how: How, callee: &str, args: &Args) -> String {
        let row = self.row();
        self.fn_rec.call_static(callee, row.param_types());
        row.call(tag, how, callee, args)
    }

    fn normal_ret_set(&self) -> Option<&BTreeSet<u32>> {
        if let Some(set) = self.facts.and_then(|f| f.normal_ret.as_ref()) {
            return Some(set);
        }
        let by_pc = self.by_pc?;
        Some(
            self.fallback_facts
                .normal_ret
                .get_or_init(|| prove_normal_returns(by_pc.values().copied())),
        )
    }

    fn closed_callee_set(&self) -> Option<&BTreeSet<u32>> {
        if !self.row().depth_checked
            && let Some(set) = self.facts.and_then(|f| f.closed.as_ref())
        {
            return Some(set);
        }
        let by_pc = self.by_pc?;
        let normal = self.normal_ret_set()?;
        Some(self.fallback_facts.closed.get_or_init(|| {
            let cuts = match self.facts.and_then(|f| f.poll_entries.as_ref()) {
                Some(set) => set.clone(),
                None => compute_cycle_cuts(by_pc.values().copied(), self.predicted),
            };
            prove_closed_callees(
                by_pc.values().copied(),
                normal,
                &cuts,
                self.predicted,
                self.row(),
                &|pc| self.owner(pc) == Some(pc),
            )
        }))
    }

    /// Whether this function is proved to pop its entry return address at every `EXIT_RET` and
    /// keep `[entry_esp, entry_esp+4)` intact (and have every tail jump at `entry_esp`).
    pub(super) fn returns_normal(&self) -> bool {
        if self.r.split || self.r.dos {
            return false;
        }
        if let Some(set) = self.normal_ret_set() {
            return set.contains(&self.r.pc);
        }
        prove_normal_returns(std::iter::once(self.r)).contains(&self.r.pc)
    }

    /// Whether `to` names a lowered non-split function's primary entry (which returns word 0 on
    /// normal return and never returns a non-zero `EXIT_RET`).
    fn primary_target(&self, to: Option<u32>) -> Option<(u32, String)> {
        let t = to?;
        if self.owner(t) != Some(t) {
            return None;
        }
        let r = self.by_pc?.get(&t)?;
        if r.split {
            return None;
        }
        Some((t, symbol(t)))
    }

    /// Whether `t` is a direct non-split primary callee provably guaranteed to return word `0`
    /// on the current target row (no abnormal exit, no attention poll, no depth refusal inside).
    fn is_closed_callee(&self, t: u32) -> bool {
        let Some((t, _)) = self.primary_target(Some(t)) else {
            return false;
        };
        let Some(callee) = self.by_pc.and_then(|m| m.get(&t)).copied() else {
            return false;
        };
        if self.row().depth_checked {
            // On depth-checked rows (wasm32, X86_64_CHECKED), any callee with a call or tail
            // jump can refuse with EXIT_UNWIND; only pure return-only normal leaves are closed.
            let normal = self.normal_ret_set().is_some_and(|set| set.contains(&t));
            return normal && is_return_only_leaf(callee);
        }
        self.closed_callee_set().is_some_and(|set| set.contains(&t))
    }

    /// Whether `t` (already proved `is_closed_callee`) never reads, writes, or escapes its
    /// return-address slot `[entry_esp, entry_esp+4)` (except solely for `EXIT_RET`), so a
    /// direct caller may elide storing the 4-byte guest return address.
    fn is_unread_ret_addr(&self, t: u32) -> bool {
        if let Some(set) = self.facts.and_then(|f| f.no_ret_addr.as_ref()) {
            return set.contains(&t);
        }
        let Some(by_pc) = self.by_pc else {
            return false;
        };
        let Some(closed) = self.closed_callee_set() else {
            return false;
        };
        self.fallback_facts
            .no_ret_addr
            .get_or_init(|| prove_unread_ret_addr(by_pc.values().copied(), closed))
            .contains(&t)
    }

    /// Load ST(0) as the body's f64 result when this function returns an x87 value.
    fn load_ret_fp(&mut self, tag: &str) -> String {
        if self.vmask & TC_X87 != 0 && self.facts.is_some_and(|f| f.fp.contains(&self.r.pc)) {
            if self.depth == Some(1) {
                let _ = writeln!(self.body, "  %{tag}fp = load double, ptr %f0, align 8");
            } else {
                // A rejected static plan leaves ST(0) in its real slot.
                let _ = writeln!(
                    self.body,
                    "  %{tag}top = getelementptr i8, ptr %st, i64 {TC_FPU_TOP}
  %{tag}v = load i32, ptr %{tag}top, align 4
  %{tag}i = and i32 %{tag}v, 7
  %{tag}p = getelementptr double, ptr %vst, i32 %{tag}i
  %{tag}fp = load double, ptr %{tag}p, align 8"
                );
            }
            format!("%{tag}fp")
        } else {
            "poison".into()
        }
    }

    /// Replace registers dead in `mask` (never ESP) with `undef` so LLVM can eliminate dead
    /// scratch computations and avoid unnecessary moves/zeros.
    fn mask_regs(regs: &Regs, mask: u8) -> Regs {
        std::array::from_fn(|k| {
            if k == ESP || mask & (1 << k) != 0 {
                regs[k].clone()
            } else {
                "undef".into()
            }
        })
    }

    fn ret_live(&self) -> u8 {
        if self.r.split || self.r.dos || self.r.hooked || self.is_separate_mid() {
            return crate::facts::ALL;
        }
        self.facts
            .and_then(|f| f.ret_regs.get(&self.r.pc).copied())
            .unwrap_or(crate::facts::ALL)
    }

    fn call_live(&self, at: u32) -> u8 {
        if self.r.split || self.r.dos || self.r.hooked || self.is_separate_mid() {
            return crate::facts::ALL;
        }
        self.facts
            .and_then(|f| f.call_regs.get(&(self.r.pc, at)).copied())
            .unwrap_or(crate::facts::ALL)
    }

    fn cont_live(&self, at: u32) -> u8 {
        if self.r.split || self.r.dos || self.r.hooked || self.is_separate_mid() {
            return crate::facts::ALL;
        }
        self.facts
            .and_then(|f| f.cont_regs.get(&(self.r.pc, at)).copied())
            .unwrap_or(crate::facts::ALL)
    }

    /// Out of the function on a normal return: word 0.
    fn leave_normal(&mut self, regs: &Regs) {
        let tag = self.fresh("out");
        let fp = self.load_ret_fp(&tag);
        let masked = Self::mask_regs(regs, self.ret_live());
        let text = self.row().ret_normal(&tag, &call_args(&masked, "0"), &fp);
        self.body += &text;
    }

    /// Out of the function on a `ret` that was not proved to pop `[entry_esp]`: compare the
    /// popped address with `%entry_ret`, returning 0 on match, `EXIT_JUMP | 0` if a wild return
    /// popped 0, and `EXIT_RET | pc` on any other mismatch (which a compiled caller's `come_back`
    /// promotes to `EXIT_JUMP | pc`, while `t_X` preserves `EXIT_RET` for standalone runs).
    /// On wasm's shared body, a middle entry still returns `EXIT_RET | pc`.
    ///
    /// When `self.intra_ret` holds (`ESP` is statically bounded at `<= entry_esp` via `Esp(d)` or
    /// `Range(lo, hi)`, so not a stack switch, not an unknown stdcall stack, and not a normal
    /// `ret` epilogue), a mismatch with `pc != 0` and `entry_esp - esp <= 1 MiB` is an intra-frame
    /// `push target; ...; ret` while `[entry_esp]` is still live on the stack: dispatch `pc` via
    /// `@tcir_ret_jump` -> `tcir_ret_dispatch` and normalize the returned word against `%entry_ret`
    /// so callers do not unwind.
    fn leave_checked_ret(&mut self, regs: &Regs, pc: &str, flags: &str, store_wild_flags: bool) {
        const INTRA_FRAME_LIMIT: u32 = 0x10_0000;
        let live = self.ret_live();
        if self.intra_ret && !self.r.split && !self.is_separate_mid() {
            let (ok_bb, wild_bb, redir_bb, out_bb) = (
                self.fresh("retnorm"),
                self.fresh("retwild"),
                self.fresh("retredir"),
                self.fresh("retout"),
            );
            let tag = self.fresh("out");
            let fp = self.load_ret_fp(&tag);
            let _ = writeln!(
                self.body,
                "  %{tag}ok = icmp eq i32 {pc}, %entry_ret\n  br i1 %{tag}ok, label %{ok_bb}, label %{wild_bb}, !prof !5"
            );
            self.label(ok_bb);
            if self.is_shared_mid() {
                let _ = writeln!(
                    self.body,
                    "  %{tag}nz0 = zext i32 {pc} to i64\n  %{tag}nw0 = select i1 %at_start, i64 0, i64 %{tag}nz0"
                );
                let text = self.row().ret_word(
                    &format!("{tag}n"),
                    &call_args(regs, "0"),
                    &format!("%{tag}nw0"),
                    &fp,
                );
                self.body += &text;
            } else {
                let masked = Self::mask_regs(regs, live);
                let text = self
                    .row()
                    .ret_normal(&format!("{tag}n"), &call_args(&masked, "0"), &fp);
                self.body += &text;
            }
            self.label(wild_bb);
            let _ = writeln!(
                self.body,
                "  %{tag}delta = sub i32 %esp, {}\n  %{tag}in = icmp ule i32 %{tag}delta, {INTRA_FRAME_LIMIT}\n  %{tag}nzp = icmp ne i32 {pc}, 0\n  %{tag}go0 = and i1 %{tag}in, %{tag}nzp",
                regs[ESP]
            );
            let go = if self.is_shared_mid() {
                let _ = writeln!(self.body, "  %{tag}go = and i1 %at_start, %{tag}go0");
                format!("%{tag}go")
            } else {
                format!("%{tag}go0")
            };
            let _ = writeln!(
                self.body,
                "  br i1 {go}, label %{redir_bb}, label %{out_bb}"
            );
            self.label(redir_bb);
            self.store_state(S_FLAGS, flags);
            let ctag = self.fresh("rj");
            self.fn_rec.hand_str(pc);
            let ctext = self.row_call(&ctag, How::Call, "@tcir_ret_jump", &call_args(regs, pc));
            self.body += &ctext;
            let row = self.row();
            let (rtext, res) = row.results(&ctag, "%st", "%mem");
            self.body += &rtext;
            self.body += &row.word(&ctag);
            let w = format!("%{ctag}w64");
            let rfp = if self.vmask & TC_X87 != 0
                && self.facts.is_some_and(|f| f.fp.contains(&self.r.pc))
            {
                let ftag = format!("{tag}rfp");
                let _ = writeln!(
                    self.body,
                    "  %{ftag}vst = getelementptr inbounds i8, ptr {}, i64 {TC_FPU_ST}
  %{ftag}top = getelementptr i8, ptr {}, i64 {TC_FPU_TOP}
  %{ftag}v = load i32, ptr %{ftag}top, align 4
  %{ftag}i = and i32 %{ftag}v, 7
  %{ftag}p = getelementptr double, ptr %{ftag}vst, i32 %{ftag}i
  %{ftag} = load double, ptr %{ftag}p, align 8",
                    res.st, res.st
                );
                format!("%{ftag}")
            } else {
                "poison".into()
            };
            self.leave_normalized_state_fp(&res.regs, &res.st, &res.mem, &w, "%entry_ret", &rfp);
            self.label(out_bb);
            if store_wild_flags {
                self.store_state(S_FLAGS, flags);
            }
            let _ = writeln!(
                self.body,
                "  %{tag}z = zext i32 {pc} to i64
  %{tag}z0 = icmp eq i32 {pc}, 0
  %{tag}j = or i64 %{tag}z, {}
  %{tag}nz = select i1 %{tag}z0, i64 %{tag}j, i64 %{tag}z",
                u64::from(EXIT_JUMP) << 32
            );
            let out_w = if self.is_shared_mid() {
                let _ = writeln!(
                    self.body,
                    "  %{tag}mw = select i1 %at_start, i64 %{tag}nz, i64 %{tag}z"
                );
                format!("%{tag}mw")
            } else {
                format!("%{tag}nz")
            };
            let text = self
                .row()
                .ret_word(&format!("{tag}w"), &call_args(regs, "0"), &out_w, &fp);
            self.body += &text;
            return;
        }
        if (live != crate::facts::ALL || store_wild_flags) && !self.is_shared_mid() {
            let (ok_bb, wild_bb) = (self.fresh("retnorm"), self.fresh("retwild"));
            let tag = self.fresh("out");
            let fp = self.load_ret_fp(&tag);
            let _ = writeln!(
                self.body,
                "  %{tag}ok = icmp eq i32 {pc}, %entry_ret\n  br i1 %{tag}ok, label %{ok_bb}, label %{wild_bb}, !prof !5"
            );
            self.label(ok_bb);
            let masked = Self::mask_regs(regs, live);
            let text = self
                .row()
                .ret_normal(&format!("{tag}n"), &call_args(&masked, "0"), &fp);
            self.body += &text;
            self.label(wild_bb);
            if store_wild_flags {
                self.store_state(S_FLAGS, flags);
            }
            let _ = writeln!(
                self.body,
                "  %{tag}z = zext i32 {pc} to i64
  %{tag}z0 = icmp eq i32 {pc}, 0
  %{tag}j = or i64 %{tag}z, {}
  %{tag}nz = select i1 %{tag}z0, i64 %{tag}j, i64 %{tag}z",
                u64::from(EXIT_JUMP) << 32
            );
            let text = self.row().ret_word(
                &format!("{tag}w"),
                &call_args(regs, "0"),
                &format!("%{tag}nz"),
                &fp,
            );
            self.body += &text;
            return;
        }
        if store_wild_flags {
            // H366 scope cut: store live flags ONLY on the mismatch path (never on normal return),
            // including wasm shared middle bodies (`self.mid && !self.row().mid_apart`).
            let (fw_bb, fd_bb) = (self.fresh("retfl"), self.fresh("retfl_done"));
            let ft = self.fresh("fl");
            let _ = writeln!(self.body, "  %{ft}ok = icmp eq i32 {pc}, %entry_ret");
            if self.is_shared_mid() {
                let _ = writeln!(
                    self.body,
                    "  %{ft}norm = and i1 %at_start, %{ft}ok\n  br i1 %{ft}norm, label %{fd_bb}, label %{fw_bb}, !prof !5"
                );
            } else {
                let _ = writeln!(
                    self.body,
                    "  br i1 %{ft}ok, label %{fd_bb}, label %{fw_bb}, !prof !5"
                );
            }
            self.label(fw_bb);
            self.store_state(S_FLAGS, flags);
            let _ = writeln!(self.body, "  br label %{fd_bb}");
            self.label(fd_bb);
        }
        let tag = self.fresh("out");
        let fp = self.load_ret_fp(&tag);
        let _ = writeln!(
            self.body,
            "  %{tag}z = zext i32 {pc} to i64
  %{tag}ok = icmp eq i32 {pc}, %entry_ret
  %{tag}z0 = icmp eq i32 {pc}, 0
  %{tag}j = or i64 %{tag}z, {}
  %{tag}nz = select i1 %{tag}z0, i64 %{tag}j, i64 %{tag}z
  %{tag}w = select i1 %{tag}ok, i64 0, i64 %{tag}nz",
            u64::from(EXIT_JUMP) << 32
        );
        let word = if self.is_shared_mid() {
            let _ = writeln!(
                self.body,
                "  %{tag}mw = select i1 %at_start, i64 %{tag}w, i64 %{tag}z"
            );
            format!("%{tag}mw")
        } else {
            format!("%{tag}w")
        };
        let text = self.row().ret_word(&tag, &call_args(regs, "0"), &word, &fp);
        self.body += &text;
    }

    /// Out of the function with `regs`, the rest of the state already where it belongs.
    fn leave(&mut self, regs: &Regs, kind: u32, pc: &str) {
        if matches!(kind, EXIT_JUMP | EXIT_NEXT | EXIT_UNWIND) {
            self.fn_rec.hand_str(pc);
        }
        let tag = self.fresh("out");
        let to = Leave { kind, pc };
        let fp = if kind == EXIT_RET {
            self.load_ret_fp(&tag)
        } else {
            "poison".into()
        };
        let text = self.row().ret(&tag, &call_args(regs, "0"), &to, &fp);
        self.body += &text;
    }

    /// Out of a body with explicit `st`, `mem`, and packed exit word (used inside sub-branches
    /// where emitting `STATE_MARK` would not dominate later blocks).
    fn leave_with_state_fp(&mut self, regs: &Regs, st: &str, mem: &str, word: &str, fp: &str) {
        let tag = self.fresh("out");
        let args = Args {
            regs: regs.each_ref().map(String::as_str),
            st,
            mem,
            pc: "0",
        };
        let text = self.row().ret_word(&tag, &args, word, fp);
        self.body += &text;
    }

    fn leave_with_state(&mut self, regs: &Regs, st: &str, mem: &str, word: &str) {
        self.leave_with_state_fp(regs, st, mem, word, "poison");
    }

    /// Out of a primary body with a packed word from the runtime or a middle/split body: an
    /// `EXIT_RET` matching `expected` (an i32 operand, usually `%entry_ret`) becomes 0, and a
    /// mismatching 0 becomes `EXIT_JUMP | 0`. On wasm's shared body, a middle entry leaves the
    /// word as-is.
    fn leave_normalized_state_fp(
        &mut self,
        regs: &Regs,
        st: &str,
        mem: &str,
        word: &str,
        expected: &str,
        fp: &str,
    ) {
        if self.r.split || self.is_separate_mid() {
            return self.leave_with_state_fp(regs, st, mem, word, fp);
        }
        let tag = self.fresh("norm");
        let _ = writeln!(
            self.body,
            "  %{tag}ez = zext i32 {expected} to i64
  %{tag}ok = icmp eq i64 {word}, %{tag}ez
  %{tag}z0 = icmp eq i64 {word}, 0
  %{tag}nz = select i1 %{tag}z0, i64 {}, i64 {word}
  %{tag}w = select i1 %{tag}ok, i64 0, i64 %{tag}nz",
            u64::from(EXIT_JUMP) << 32
        );
        let out = if self.is_shared_mid() {
            let _ = writeln!(
                self.body,
                "  %{tag}mw = select i1 %at_start, i64 %{tag}w, i64 {word}"
            );
            format!("%{tag}mw")
        } else {
            format!("%{tag}w")
        };
        self.leave_with_state_fp(regs, st, mem, &out, fp);
    }

    fn leave_normalized_state(
        &mut self,
        regs: &Regs,
        st: &str,
        mem: &str,
        word: &str,
        expected: &str,
    ) {
        self.leave_normalized_state_fp(regs, st, mem, word, expected, "poison");
    }

    fn leave_normalized(&mut self, regs: &Regs, word: &str) {
        self.leave_normalized_state(regs, "%st", "%mem", word, "%entry_ret");
    }

    /// A runtime function that works on the state of the whole CPU: the registers out, the call
    /// (its arguments after the state pointer), the registers in. Gives what it returns.
    fn runtime(&mut self, regs: &Regs, ty: &str, name: &str, rest: &[&str]) -> (Regs, String) {
        self.store_regs(regs);
        let w = self.ask(ty, name, rest);
        (self.load_regs(), w)
    }

    /// The call of one: its i32 arguments follow the state pointer.
    fn ask(&mut self, ty: &str, name: &str, rest: &[&str]) -> String {
        if matches!(
            name,
            "tcir_call" | "tcir_jump" | "tcir_dispatch" | "tcir_ret_dispatch"
        ) {
            for a in rest {
                self.fn_rec.hand_str(a);
            }
        }
        let w = format!("%{}", self.fresh("w"));
        let args: String = rest.iter().map(|a| format!(", i32 {a}")).collect();
        let _ = writeln!(self.body, "  {w} = call {ty} @{name}(ptr %st{args})");
        if name.starts_with("tcc_") {
            self.declare(format!("declare i32 @{name}(ptr, i32)"));
        }
        w
    }

    /// Out with the word a runtime function gave.
    fn leave_with(&mut self, regs: &Regs, word: &str) {
        let tag = self.fresh("out");
        let text = (self.row()).ret_word(&tag, &call_args(regs, "0"), word, "poison");
        self.body += &text;
    }

    /// The bound of the call depth, which the runtime sets to 0 to ask for attention. Volatile:
    /// it is read at each of these places, whatever another read said (llvm.rs `Shared`).
    fn limit(&mut self) -> String {
        let l = format!("%{}", self.fresh("limit"));
        let load = self.shared_load(crate::llvm::Shared::MaxDepth);
        let _ = writeln!(self.body, "  {l} = {load}, !tbaa !9");
        l
    }

    /// Call the body `name` with an arbitrary i32 pc operand, returning its registers, state
    /// pointer, memory base, and packed i64 word. Does not emit `STATE_MARK`, so it is safe
    /// inside terminal sub-branches.
    fn call_body_dyn(
        &mut self,
        name: &str,
        regs: &Regs,
        pc: &str,
    ) -> (Regs, String, String, String) {
        self.use_body(name);
        let tag = self.fresh("call");
        let text = self.row_call(&tag, How::Call, &format!("@{name}"), &call_args(regs, pc));
        self.body += &text;
        let row = self.row();
        let (text, res) = row.results(&tag, "%st", "%mem");
        self.body += &text;
        self.body += &row.word(&tag);
        (res.regs, res.st, res.mem, format!("%{tag}w64"))
    }

    /// On depth-checked rows (wasm32, `X86_64_CHECKED`), unwind with `EXIT_UNWIND` when
    /// `tcir_max_depth == 0` (interrupt/attention requested). Native unchecked rows do NOT unwind
    /// on tail jumps (H51): `compute_cycle_cuts` already counts tail jumps so every cycle has an
    /// in-place attention poll, and unwinding on a tail jump would drop outer loops whose return
    /// addresses are not entries on native.
    fn unwind_if_depth_zero(&mut self, regs: &Regs, pc: &str) {
        if !self.row().depth_checked {
            return;
        }
        let (stop, on) = (self.fresh("stop"), self.fresh("on"));
        let limit = self.limit();
        let _ = writeln!(
            self.body,
            "  %{stop}c = icmp eq i32 {limit}, 0\n  br i1 %{stop}c, label %{stop}, label %{on}, !prof !19"
        );
        self.label(stop);
        self.leave(regs, EXIT_UNWIND, pc);
        self.label(on);
    }

    /// Guard a non-tail cross-form jump (`call_tail_as_ret`, middle-entry/split-chunk jump,
    /// `enter_mid`): unwind with `EXIT_UNWIND` when nesting reaches the bound.
    /// Depth-checked rows (`wasm32`, `X86_64_CHECKED`) count against `DEPTH_OFF` /
    /// `@tcir_max_depth` and restore on return. Native unchecked rows compare the current host
    /// stack pointer (`@llvm.stacksave.p0`) directly against `HOST_STACK_FLOOR_OFF`
    /// (`Context::host_stack_floor`, H387) with zero restore cost on return (and without checking
    /// `ATTN_OFF` or `DEPTH_OFF`, H51).
    fn begin_bounded_call(&mut self, regs: &Regs, pc: &str) -> String {
        let (stop, on) = (self.fresh("stop"), self.fresh("on"));
        if self.row().depth_checked {
            let dp = format!("%{stop}dp");
            let d = format!("%{stop}d");
            let _ = writeln!(
                self.body,
                "  {dp} = getelementptr i8, ptr %st, i64 {DEPTH_OFF}\n  {d} = load i32, ptr {dp}, align 4, !tbaa !9"
            );
            let limit = self.limit();
            let _ = writeln!(
                self.body,
                "  %{stop}c = icmp uge i32 {d}, {limit}\n  br i1 %{stop}c, label %{stop}, label %{on}, !prof !19"
            );
            self.label(stop);
            self.leave(regs, EXIT_UNWIND, pc);
            self.label(on);
            let d1 = self.fresh("d1");
            let _ = writeln!(
                self.body,
                "  %{d1} = add i32 {d}, 1\n  store i32 %{d1}, ptr {dp}, align 4, !tbaa !9"
            );
            return d;
        }
        let _ = writeln!(
            self.body,
            "  %{stop}spp = call ptr @llvm.stacksave.p0()\n  %{stop}sp = ptrtoint ptr %{stop}spp to i64\n  %{stop}fp = getelementptr i8, ptr %st, i64 {HOST_STACK_FLOOR_OFF}\n  %{stop}fl = load i64, ptr %{stop}fp, align 8, !tbaa !9\n  %{stop}c = icmp ult i64 %{stop}sp, %{stop}fl\n  br i1 %{stop}c, label %{stop}, label %{on}, !prof !19"
        );
        self.label(stop);
        self.leave(regs, EXIT_UNWIND, pc);
        self.label(on);
        String::new()
    }

    fn end_bounded_call(&mut self, res_st: &str, saved_depth: &str) {
        if !self.row().depth_checked {
            return;
        }
        let tag = self.fresh("ed");
        let _ = writeln!(
            self.body,
            "  %{tag}dp = getelementptr i8, ptr {res_st}, i64 {DEPTH_OFF}\n  store i32 {saved_depth}, ptr %{tag}dp, align 4, !tbaa !9"
        );
    }

    /// Tail-jump to `name`, stopping with `EXIT_UNWIND` only on depth-checked rows when
    /// `tcir_max_depth == 0`.
    fn tail_body(&mut self, regs: &Regs, name: &str, pc: &str) {
        self.unwind_if_depth_zero(regs, pc);
        self.use_body(name);
        let tag = self.fresh("on");
        let text = self.row_call(&tag, How::Jump, &format!("@{name}"), &call_args(regs, pc));
        self.body += &text;
    }

    /// From a middle body or split chunk, jump to a non-split primary body `name`: translate
    /// its normal return word `0` back into `EXIT_RET | [regs[ESP]]`. Because this is a real
    /// host call rather than a tail call, count call depth and unwind at the limit.
    fn call_tail_as_ret(&mut self, regs: &Regs, name: &str, pc: &str) {
        let saved_depth = self.begin_bounded_call(regs, pc);
        let tag = self.fresh("tret");
        let p = emit_mem_ptr(
            &mut self.body,
            &regs[ESP],
            &format!("%{tag}"),
            self.addresses.is_folded(),
        );
        let _ = writeln!(
            self.body,
            "  %{tag}r = load i32, ptr {p}, align 1, !tbaa !4\n  %{tag}r64 = zext i32 %{tag}r to i64"
        );
        let (res_regs, res_st, res_mem, w) = self.call_body_dyn(name, regs, pc);
        self.end_bounded_call(&res_st, &saved_depth);
        let _ = writeln!(
            self.body,
            "  %{tag}norm = icmp eq i64 {w}, 0\n  %{tag}w = select i1 %{tag}norm, i64 %{tag}r64, i64 {w}"
        );
        self.leave_with_state(&res_regs, &res_st, &res_mem, &format!("%{tag}w"));
    }

    /// The flags word a jump that may be the function's return leaves for the caller.
    fn hand_ret_flags(&mut self, regs: &Regs, flags: &str) {
        if self.returns_flags {
            self.store_state(S_FLAGS, flags);
        }
        if self.pointer_returns_flags {
            self.store_ret_flags_esp(&regs[ESP]);
        }
    }

    /// The program goes on at `pc`, outside this function. A tail jump to a lowered primary
    /// body runs in this host frame once its top-of-stack return address matches `%entry_ret`
    /// (proved statically when `returns_normal` holds). Otherwise, if ESP is above what it was
    /// at the function's entry the activation is over: a return by another way than `ret`
    /// (`pop ecx; jmp ecx`), or a longjmp, which goes up to the callers. Else it goes on in the
    /// target's body or through `tcir_jump`. A jump to the word at the entry esp
    /// (`BodyFacts::to_ret`) is a return too with ESP at or below that (a stack probe), so it
    /// asks for that first.
    fn jump(
        &mut self,
        regs: &Regs,
        flags: &str,
        kind: u32,
        pc: &str,
        to: Option<u32>,
        flags_need: bool,
        at: Option<u32>,
    ) {
        // Split chunk or separate middle body: %esp isn't the function's entry ESP.
        if kind == EXIT_CHUNK || self.r.split || self.is_separate_mid() {
            self.hand_flags(flags, flags_need && self.flags_in(to));
            if let Some((_, name)) = self.primary_target(to) {
                return self.call_tail_as_ret(regs, &name, pc);
            }
            let Some(name) = to.and_then(|to| self.body_of(to)) else {
                let (regs, w) = self.runtime(regs, "i64", "tcir_jump", &[pc]);
                return self.leave_with(&regs, &w);
            };
            return self.tail_body(regs, &name, pc);
        }
        let has_mid = self.is_shared_mid() && self.r.entries.iter().any(|e| e.0 != self.r.pc);
        // Tail jump to a non-split primary body.
        if let Some((_, name)) = self.primary_target(to) {
            self.hand_flags(flags, flags_need && self.flags_in(to));
            if has_mid {
                let (js, jm) = (self.fresh("js"), self.fresh("jm"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{js}, label %{jm}");
                self.label(jm);
                self.call_tail_as_ret(regs, &name, pc);
                self.label(js);
            }
            if !self.returns_normal() {
                let (on, away) = (self.fresh("tail"), self.fresh("away"));
                let t = format!("%{on}");
                let p = emit_mem_ptr(&mut self.body, &regs[ESP], &t, self.addresses.is_folded());
                let _ = writeln!(
                    self.body,
                    "  {t}w = load i32, ptr {p}, align 1, !tbaa !4\n  {t}ok = icmp eq i32 {t}w, %entry_ret\n  br i1 {t}ok, label %{on}, label %{away}, !prof !5"
                );
                self.label(away);
                self.leave(regs, EXIT_JUMP, pc);
                self.label(on);
            }
            if let Some(site_at) = at {
                let live = self.call_live(site_at);
                if live != crate::facts::ALL {
                    let masked = Self::mask_regs(regs, live);
                    return self.tail_body(&masked, &name, pc);
                }
            }
            return self.tail_body(regs, &name, pc);
        }
        let to_ret = to.is_none()
            && at.is_some_and(|at| {
                (self.facts).is_some_and(|f| f.to_ret.contains(&(self.r.pc, at)))
            });
        if to_ret {
            let (back, on) = (self.fresh("probed"), self.fresh("on"));
            let _ = writeln!(self.body, "  %{back}r = icmp eq i32 {pc}, %entry_ret");
            let cond = if has_mid {
                let _ = writeln!(self.body, "  %{back}both = and i1 %at_start, %{back}r");
                "both"
            } else {
                "r"
            };
            let _ = writeln!(
                self.body,
                "  br i1 %{back}{cond}, label %{back}, label %{on}, !prof !5"
            );
            self.label(back);
            self.hand_ret_flags(regs, flags);
            self.leave_normal(regs);
            self.label(on);
        }
        // Indirect jump, middle entry, split chunk, or unlowered target.
        let (up, on) = (self.fresh("up"), self.fresh("stay"));
        let t = format!("%{up}");
        let _ = writeln!(
            self.body,
            "  {t}d = sub i32 {}, %esp\n  {t}a = icmp sgt i32 {t}d, 0",
            regs[ESP]
        );
        let cond = if has_mid {
            let _ = writeln!(self.body, "  {t}both = and i1 %at_start, {t}a");
            "both"
        } else {
            "a"
        };
        let _ = writeln!(
            self.body,
            "  br i1 {t}{cond}, label %{up}, label %{on}, !prof !19"
        );
        self.label(up);
        if to.is_none() {
            self.hand_ret_flags(regs, flags);
        }
        if to.is_none() && !to_ret {
            // A return by `pop reg; jmp reg` matches the return address from entry.
            let (back, away) = (self.fresh("back"), self.fresh("away"));
            let _ = writeln!(
                self.body,
                "  {t}r = icmp eq i32 {pc}, %entry_ret\n  br i1 {t}r, label %{back}, label %{away}"
            );
            self.label(back);
            self.leave_normal(regs);
            self.label(away);
        }
        if to.is_some() || !self.returns_flags {
            self.hand_flags(flags, flags_need && self.flags_in(to));
        }
        self.leave(regs, EXIT_JUMP, pc);
        self.label(on);
        self.hand_flags(flags, flags_need && self.flags_in(to));
        let Some(name) = to.and_then(|to| self.body_of(to)) else {
            // The runtime's wrappers have the depth check, so such jumps nest only so far.
            let (regs, w) = self.runtime(regs, "i64", "tcir_jump", &[pc]);
            return self.leave_normalized(&regs, &w);
        };
        // Middle entry or split chunk with ESP <= entry ESP.
        let saved_depth = self.begin_bounded_call(regs, pc);
        let (res_regs, res_st, res_mem, w) = self.call_body_dyn(&name, regs, pc);
        self.end_bounded_call(&res_st, &saved_depth);
        self.leave_normalized_state(&res_regs, &res_st, &res_mem, &w, "%entry_ret");
    }

    /// Whether `EXIT_RET` `x` in a split chunk is a sibling-chunk transfer (encoded by `front.rs`
    /// as a constant `EXIT_RET` when `with_siblings` was used, or `EXIT_CHUNK` when `with_chunks`
    /// was used) rather than a real `ret` or intra-frame `push T; ret` (H431).
    pub(super) fn is_sibling_ret(&self, x: &Exit) -> bool {
        self.r.split
            && matches!(self.r.blocks[self.bi].ops[x.pc as usize], Op::Const(t) if {
                if self.r.chunks.is_empty() {
                    self.primary_target(Some(t)).is_none()
                } else {
                    self.r.chunks.contains_key(&t)
                }
            })
    }

    /// Op::Br or Op::BrIf out of the function.
    pub(super) fn exit_body(&mut self, x: &Exit) {
        let regs = self.regs(&x.state);
        let (pc, flags) = (self.val(x.pc), self.val(x.state[FLAGS]));
        let tag = self.fresh("vo");
        self.park(&tag);
        let exit_plan = self.frame.exit_plan(self.at);
        self.materialize_slots(exit_plan.spill, &format!("{tag}fs"));
        let to = self.constant(x.pc);
        match x.kind {
            // The portable IR represents a transfer to a sibling as a constant RET, but only for
            // sibling chunks (`is_sibling_ret`). A real `push T; ret` inside a split chunk folds
            // `x.pc` to `Const(T)` too and must NOT be treated as a sibling `EXIT_CHUNK` tail-call
            // into a non-split primary body `tr_T` (which returns 0, not `EXIT_RET | pc`).
            EXIT_RET if self.is_sibling_ret(x) => {
                self.jump(&regs, &flags, EXIT_CHUNK, &pc, to, x.flags != 0, None)
            }
            EXIT_RET => {
                let store_wild_flags = !self.returns_flags && self.r.drop_ret_flags && x.flags != 0;
                if self.returns_flags
                    && (x.flags != 0 || self.writes_direction || self.pointer_returns_flags)
                {
                    self.store_state(S_FLAGS, &flags);
                }
                if self.pointer_returns_flags {
                    self.store_ret_flags_esp(&regs[ESP]);
                }
                if self.r.split || self.is_separate_mid() {
                    if store_wild_flags {
                        self.store_state(S_FLAGS, &flags);
                    }
                    self.leave(&regs, EXIT_RET, &pc);
                } else if self.returns_normal() {
                    let has_mid =
                        self.is_shared_mid() && self.r.entries.iter().any(|e| e.0 != self.r.pc);
                    if has_mid {
                        let tag = self.fresh("out");
                        let fp = self.load_ret_fp(&tag);
                        let masked = Self::mask_regs(&regs, self.ret_live());
                        let _ = writeln!(
                            self.body,
                            "  %{tag}z = zext i32 {pc} to i64\n  %{tag}w = select i1 %at_start, i64 0, i64 %{tag}z"
                        );
                        let text = self.row().ret_word(
                            &tag,
                            &call_args(&masked, "0"),
                            &format!("%{tag}w"),
                            &fp,
                        );
                        self.body += &text;
                    } else {
                        self.leave_normal(&regs);
                    }
                } else {
                    self.leave_checked_ret(&regs, &pc, &flags, store_wild_flags);
                }
            }
            EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK => {
                self.jump(&regs, &flags, x.kind, &pc, to, x.flags != 0, Some(x.at))
            }
            kind => {
                self.store_state(S_FLAGS, &flags);
                // The interpreter's step in place, or its report and panic; a gap's run.
                let kind_s = kind.to_string();
                let (regs, w) = self.runtime(&regs, "i64", "tcir_leave", &[&pc, &kind_s]);
                // (4b.5) Stepped instruction (`EXIT_TRAP`): if `tcir_leave` answers
                // `EXIT_JUMP | x.next` and `x.next` is a kept entry of THIS function, resume in
                // this function's own body instead of unwinding out to the trampoline.
                // Not at the function's own start: that is the primary body, which answers 0 for a
                // return instead of the middle's EXIT_RET, and a call of it would nest a frame
                // each round. It leaves to the trampoline.
                if kind == EXIT_TRAP
                    && x.next != 0
                    && x.next != self.r.pc
                    && self.r.entries.iter().any(|&(e, _)| e == x.next)
                    && self
                        .narrow
                        .is_none_or(|n| n.pc != self.r.pc || n.enter.contains(&x.next))
                {
                    let (go_step, pass_step) = (self.fresh("step_go"), self.fresh("step_pass"));
                    self.fn_rec.hand(x.next);
                    let want = (u64::from(EXIT_JUMP) << 32) | u64::from(x.next);
                    let _ = writeln!(
                        self.body,
                        "  %{go_step}ok = icmp eq i64 {w}, {want}\n  br i1 %{go_step}ok, label %{go_step}, label %{pass_step}, !prof !5"
                    );
                    self.label(go_step);
                    let row = self.row();
                    let name =
                        if self.frame.has_promoted() || self.wasm_mid_dispatch || self.internal_mid
                        {
                            mid_symbol(self.r.pc)
                        } else {
                            other_entries(row, self.r.pc)
                        };
                    self.resume_in_self(&regs, &(x.next as i32).to_string(), &name);
                    self.label(pass_step);
                }
                if self.facts.is_some_and(|f| f.owner(self.r.pc)) {
                    self.check_owner_resume(&regs, &w);
                }
                self.leave_normalized(&regs, &w);
            }
        }
    }

    /// Resume execution inside this function's own body (`name`, typically `tm_X` or `tr_X`) at
    /// `pc_val` without unwinding this activation or any outer host frames.
    fn resume_in_self(&mut self, regs: &Regs, pc_val: &str, name: &str) {
        self.fn_rec.narrow_str(pc_val);
        let tag = self.fresh("res");
        self.use_body(name);
        if self.r.split || self.is_separate_mid() {
            let text = self.row_call(
                &tag,
                How::Jump,
                &format!("@{name}"),
                &call_args(regs, pc_val),
            );
            self.body += &text;
        } else {
            let expected = if self.returns_normal() {
                let mtag = self.fresh("res_er");
                let p = emit_mem_ptr(
                    &mut self.body,
                    "%esp",
                    &format!("%{mtag}"),
                    self.addresses.is_folded(),
                );
                let _ = writeln!(
                    self.body,
                    "  %{mtag} = load i32, ptr {p}, align 1, !tbaa !4"
                );
                format!("%{mtag}")
            } else {
                "%entry_ret".into()
            };
            if self.is_shared_mid() {
                let (rs, rm) = (self.fresh("res_s"), self.fresh("res_m"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{rs}, label %{rm}");
                self.label(rm);
                let text = self.row_call(
                    &format!("{tag}m"),
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(regs, pc_val),
                );
                self.body += &text;
                self.label(rs);
                let (res_regs, res_st, res_mem, res_w) = self.call_body_dyn(name, regs, pc_val);
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, &expected);
            } else {
                let (res_regs, res_st, res_mem, res_w) = self.call_body_dyn(name, regs, pc_val);
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, &expected);
            }
        }
    }

    /// Check whether `word` (`EXIT_RET` or `EXIT_JUMP` with target `pc`) belongs to this live
    /// activation via `@frame_{self.r.pc:x}`. On match, resumes in this function's middle body;
    /// otherwise leaves the `pass` label current for the caller to propagate upward.
    fn check_owner_resume(&mut self, regs: &Regs, word: &str) {
        let tag = self.fresh("own");
        let pc = self.r.pc;
        let row = self.row();
        let name = if self.frame.has_promoted() || self.wasm_mid_dispatch || self.internal_mid {
            mid_symbol(pc)
        } else {
            other_entries(row, pc)
        };
        let _ = writeln!(
            self.body,
            "  %{tag}kind = lshr i64 {word}, 32
  %{tag}pc = trunc i64 {word} to i32
  %{tag}jump = icmp ule i64 %{tag}kind, {EXIT_JUMP}
  br i1 %{tag}jump, label %{tag}check, label %{tag}pass
{tag}check:
  %{tag}entry = call i64 @frame_{pc:x}(i32 %{tag}pc, i32 {}, i32 {})
  %{tag}same = icmp eq i64 %{tag}entry, %activation
  %{tag}known = icmp ne i64 %{tag}entry, -1
  %{tag}ok = and i1 %{tag}same, %{tag}known
  br i1 %{tag}ok, label %{tag}resume, label %{tag}pass
{tag}resume:",
            regs[ESP], regs[7]
        );
        self.resume_in_self(regs, &format!("%{tag}pc"), &name);
        self.label(format!("{tag}pass"));
    }

    /// Out after a divide error whose handler goes on elsewhere, at `pc`: the state is as the
    /// handler left it. If this activation owns `pc` (e.g., `__try/__except` in the same
    /// function), resume directly in our own middle body instead of unwinding.
    pub(super) fn leave_at(&mut self, pc: &str) {
        let regs = self.load_regs();
        let w = self.ask("i64", "tcir_left", &[pc]);
        if self.facts.is_some_and(|f| f.owner(self.r.pc)) {
            self.check_owner_resume(&regs, &w);
        }
        self.leave_normalized(&regs, &w);
    }

    /// On at the block at `pc`, where a plan of this body doesn't hold, in the body that takes
    /// the function's other entries. `args` are the block's parameters; `spill` is the promoted
    /// frame slot mask to materialize at this guard point.
    pub(super) fn enter_mid(&mut self, args: &[String], pc: u32, spill: super::frame::SpillMasks) {
        debug_assert_eq!(self.vmask, 0);
        self.fn_rec.narrow(pc);
        let regs: Regs = std::array::from_fn(|k| args[k].clone());
        let em_tag = self.fresh("em");
        self.materialize_slots(spill, &em_tag);
        self.store_state(S_FLAGS, &args[FLAGS]);
        let name = if self.frame.has_promoted() || self.wasm_mid_dispatch || self.internal_mid {
            mid_symbol(self.r.pc)
        } else {
            other_entries(self.row(), self.r.pc)
        };
        let pc = (pc as i32).to_string();
        // Internal bailout from this function's specialized body to its own unspecialized middle
        // body (`tm_X`) at `pc` (range guard, SMC guard, or dynamic-TSO OSR). `pc` is an internal
        // block that is not in `Kept`, so this transition must never emit `EXIT_UNWIND | pc` to
        // dispatch (qbench / qbench_asm). It cannot form an unbounded cross-form cycle: a primary
        // body enters `tm_X` at most once per activation, and any cross-function tail jump out of
        // `tm_X` is bounded by `begin_bounded_call` in `call_tail_as_ret` / `jump`.
        if self.r.split || self.is_separate_mid() {
            self.use_body(&name);
            let tag = self.fresh("mid");
            let text = self.row_call(&tag, How::Jump, &format!("@{name}"), &call_args(&regs, &pc));
            self.body += &text;
            return;
        }
        // When the function is proved normal_ret, `[%esp]` is still the untouched entry return
        // address: load it here on the cold bailout path rather than on the hot entry path.
        let expected = if self.returns_normal() {
            let mtag = self.fresh("mer");
            let p = emit_mem_ptr(
                &mut self.body,
                "%esp",
                &format!("%{mtag}"),
                self.addresses.is_folded(),
            );
            let _ = writeln!(
                self.body,
                "  %{mtag} = load i32, ptr {p}, align 1, !tbaa !4"
            );
            format!("%{mtag}")
        } else {
            "%entry_ret".into()
        };
        let (res_regs, res_st, res_mem, w) = self.call_body_dyn(&name, &regs, &pc);
        self.leave_normalized_state(&res_regs, &res_st, &res_mem, &w, &expected);
    }

    fn constant(&self, v: V) -> Option<u32> {
        match self.r.blocks[self.bi].ops.get(v as usize) {
            Some(Op::Const(k)) => Some(*k),
            _ => None,
        }
    }

    /// The return address goes where the guest looks for it. Gives the ESP after it.
    fn push_return(&mut self, me: &str, sp: V, esp: &str, next: u32) -> String {
        let _ = writeln!(self.body, "  {me}sp = sub i32 {esp}, 4");
        let slot = self.return_slot(sp, me);
        let _ = writeln!(
            self.body,
            "  store i32 {}, ptr {slot}, align 1, !tbaa !4",
            next as i32
        );
        format!("{me}sp")
    }

    /// One more or one less in the count of calls in progress.
    fn count_call(&mut self, by: i32) {
        self.count_on("%st", by);
    }

    /// `count_call` on the state pointer `st`: the one a callee handed back, where the caller's
    /// needn't live through the call.
    fn count_on(&mut self, st: &str, by: i32) {
        let d = format!("%{}", self.fresh("depth"));
        let _ = writeln!(
            self.body,
            "  {d} = getelementptr i8, ptr {st}, i64 {DEPTH_OFF}\n  {d}v = load i32, ptr {d}, align 4, !tbaa !9\n  {d}n = add i32 {d}v, {by}\n  store i32 {d}n, ptr {d}, align 4, !tbaa !9"
        );
    }

    /// Call the body `name`. The caller has room for it.
    fn call_body(&mut self, name: &str, regs: &Regs, pc: u32) -> (Regs, Back) {
        let tag = self.fresh("call");
        let row = self.row();
        // A separate primary body always starts at its own address. Its pc
        // operand is unused, unlike a middle entry or wasm's shared switch.
        let pc = if row.mid_apart && name == symbol(pc) {
            "poison".into()
        } else {
            (pc as i32).to_string()
        };
        let text = self.row_call(&tag, How::Call, &format!("@{name}"), &call_args(regs, &pc));
        self.body += &text;
        let row = self.row();
        let (text, res) = row.results(&tag, "%st", "%mem");
        self.body += &text;
        if res.st != "%st" {
            let _ = write!(
                self.body,
                "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8\n{STATE_MARK}",
                res.st, res.mem
            );
        }
        (res.regs, Back::Body(tag))
    }

    /// The return protocol. A non-split primary body hands back word 0 on a normal return, and
    /// at `next` the caller goes on, under the label this leaves current. With any other word
    /// this activation is over as well and hands it up as it came, with the callee's registers,
    /// until the trampoline takes it; but a longjmp back to this activation, or its exception
    /// handler (`BodyFacts::owners`), goes on here, in the function's middle body.
    ///
    /// A runtime call (or a split/middle body) still returns `next` on a normal return; on
    /// mismatch any `EXIT_RET` is promoted to `EXIT_JUMP` before propagating up.
    fn come_back(
        &mut self,
        regs: &Regs,
        back: &Back,
        next: u32,
        carried: Carried,
        call_plan: frame::CallPlan,
    ) {
        let (go, cold) = (self.fresh("ret"), self.fresh("cold"));
        let row = self.row();
        let here = match back {
            Back::Body(tag) => {
                self.body += &row.returned(tag);
                format!("%{tag}here")
            }
            Back::Zero(w) => {
                let _ = writeln!(self.body, "  {w}here = icmp eq i64 {w}, 0");
                format!("{w}here")
            }
            Back::Runtime(w) => {
                let _ = writeln!(self.body, "  {w}here = icmp eq i64 {w}, {next}");
                format!("{w}here")
            }
        };
        if let Some(post_esp) = call_plan.check_esp {
            let et = self.fresh("cesp");
            let _ = writeln!(
                self.body,
                "  %{et}e = add i32 %esp, {post_esp}\n  %{et}ok = icmp eq i32 {}, %{et}e\n  %{et}both = and i1 {here}, %{et}ok\n  br i1 %{et}both, label %{go}, label %{cold}, !prof !5",
                regs[ESP]
            );
        } else {
            let _ = writeln!(
                self.body,
                "  br i1 {here}, label %{go}, label %{cold}, !prof !5"
            );
        }
        self.label(cold);
        let word = match back {
            Back::Body(tag) => {
                self.body += &row.word(tag);
                format!("%{tag}w64")
            }
            Back::Zero(w) | Back::Runtime(w) => w.clone(),
        };
        let tag = self.fresh("po");
        self.carry_rest(carried, &tag);
        let pc = self.r.pc;
        let is_owner = self.facts.is_some_and(|f| f.owner(pc));
        if self.vmask == 0
            && !is_owner
            && call_plan.check_esp.is_none()
            && (call_plan.cold_spill.0 | call_plan.cold_spill.1) != 0
        {
            const { assert!(EXIT_RET | EXIT_JUMP == EXIT_JUMP && EXIT_UNWIND & EXIT_JUMP != 0) };
            let _ = writeln!(
                self.body,
                "  %{tag}up = or i64 {word}, {}",
                u64::from(EXIT_JUMP) << 32
            );
            self.branch_leave_spill(regs, format!("%{tag}up"), call_plan.cold_spill);
            self.label(go);
            return;
        }
        self.materialize_slots(call_plan.cold_spill, &format!("{tag}fs"));
        // If the callee returned normally to `next` (`here` is true) and only the promoted-frame
        // ESP check failed, hand off directly to this function's own unpromoted middle body at
        // `next` instead of unwinding to the trampoline (keeps outer frames live and avoids
        // requiring `next` in the dispatch map K).
        if call_plan.check_esp.is_some() {
            let (mid_go, mid_pass) = (self.fresh("cesp_mid"), self.fresh("cesp_pass"));
            let _ = writeln!(
                self.body,
                "  br i1 {here}, label %{mid_go}, label %{mid_pass}, !prof !19"
            );
            self.label(mid_go);
            let name = if self.frame.has_promoted() || self.wasm_mid_dispatch || self.internal_mid {
                mid_symbol(pc)
            } else {
                other_entries(row, pc)
            };
            self.resume_in_self(regs, &(next as i32).to_string(), &name);
            self.label(mid_pass);
        }
        if is_owner {
            self.check_owner_resume(regs, &word);
        }
        // A return elsewhere is a jump from here on: no caller further up may take the
        // address for the return of its own callee. EXIT_UNWIND and EXIT_TERMINATE keep bit 0
        // set so this bitwise OR leaves them unchanged.
        const {
            assert!(
                EXIT_RET | EXIT_JUMP == EXIT_JUMP
                    && EXIT_UNWIND & EXIT_JUMP != 0
                    && EXIT_TERMINATE & EXIT_JUMP != 0
                    && EXIT_UNWIND > EXIT_JUMP
                    && EXIT_TERMINATE > EXIT_JUMP
            )
        };
        let _ = writeln!(
            self.body,
            "  %{tag}up = or i64 {word}, {}",
            u64::from(EXIT_JUMP) << 32
        );
        self.leave_with(regs, &format!("%{tag}up"));
        self.label(go);
    }

    /// A call of what has no body here (a pointer's target, an import, a function in Rust
    /// mode): the registers in the state, one call of the runtime, which gives the word a body
    /// would, and the registers back. `t` is the target, constant or not.
    fn call_runtime(&mut self, regs: &Regs, target: Option<u32>, t: &str) -> (Regs, String) {
        self.store_regs(regs);
        let word = match target.and_then(|t| self.tc?(t)) {
            // A function in Rust mode, by its C entry.
            Some(name) => {
                let pc = self.ask("i32", &name, &[t]);
                // A redirect can name this very continuation. Consume the runtime's
                // unwinding bit even then, before another call can inherit it.
                self.ask("i64", "tcir_left", &[&pc])
            }
            None => self.ask("i64", "tcir_call", &[t]),
        };
        (self.load_regs(), word)
    }

    /// The bodies of the targets predicted for the call `c` through a pointer
    /// (`Links::predicted`), each with its pc; a target without a non-split primary body here
    /// is left out.
    fn predicted_bodies(&self, c: &Call) -> Vec<(u32, String)> {
        let Some(pcs) = self.predicted.and_then(|m| m.get(&c.exit.at)) else {
            return vec![];
        };
        (pcs.iter())
            .filter_map(|&pc| self.primary_target(Some(pc)))
            .collect()
    }

    /// A call through a pointer with predicted targets: the target is compared with each, and
    /// one of them is called directly, the registers in host registers, as a direct call is.
    /// Any other target goes through the runtime (`call_runtime`). All come back with word 0 on
    /// normal return (`Back::Zero`).
    fn call_predicted(
        &mut self,
        me: &str,
        regs: &Regs,
        t: &str,
        next: u32,
        bodies: &[(u32, String)],
        carried: Carried,
    ) -> (Regs, Back) {
        let tag = &me[1..];
        let checked = self.row().depth_checked;
        if checked {
            let (run, full) = self.depth_guard(me);
            // Refused: the trampoline makes the call, with the return address on the stack.
            self.label(full);
            self.carry_rest(carried, &format!("{tag}fo"));
            self.leave(regs, EXIT_UNWIND, t);
            self.label(run);
        }
        let (miss, join) = (self.fresh("miss"), self.fresh("joined"));
        let hits: Vec<String> = bodies.iter().map(|_| self.fresh("hit")).collect();
        let _ = writeln!(self.body, "  switch i32 {t}, label %{miss} [");
        for ((pc, _), hit) in bodies.iter().zip(&hits) {
            let _ = writeln!(self.body, "    i32 {}, label %{hit}", *pc as i32);
        }
        self.body += "  ]\n";
        let row = self.row();
        let packed_join = row.packed() && row.native_shared_entry();
        let mut incoming: Vec<(Regs, String, Option<String>, String)> = Vec::new();
        let mut state = false;
        for ((pc, name), hit) in bodies.iter().zip(hits) {
            self.label(hit);
            self.use_body(name);
            let is_return_leaf = self
                .by_pc
                .and_then(|m| m.get(pc))
                .is_some_and(|r| leaf::inline_return(r));
            // Only a non-leaf body counts on depth-checked rows: the runtime counts what it
            // enters itself, and a return-only leaf cannot inspect depth, call out, or trap.
            if checked && !is_return_leaf {
                self.count_call(1);
            }
            let call = self.fresh("call");
            // A separate primary body always starts at its own address (`call_body`).
            let at = if row.mid_apart && *name == symbol(*pc) {
                "poison".to_string()
            } else {
                (*pc as i32).to_string()
            };
            let text = self.row_call(&call, How::Call, &format!("@{name}"), &call_args(regs, &at));
            self.body += &text;
            let (text, res) = row.results(&call, "%st", "%mem");
            self.body += &text;
            if res.st != "%st" {
                // After the join the state pointer and memory base come from the slots
                // (`thread_state`), whichever body came back.
                let _ = writeln!(
                    self.body,
                    "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8",
                    res.st, res.mem
                );
                state = true;
            }
            if checked && !is_return_leaf {
                self.count_on(&res.st, -1);
            }
            if packed_join {
                incoming.push((
                    res.regs,
                    format!("%{call}word"),
                    Some(format!("%{call}x_edi")),
                    self.cur.clone(),
                ));
            } else {
                self.body += &row.word(&call);
                incoming.push((res.regs, format!("%{call}w64"), None, self.cur.clone()));
            }
            let _ = writeln!(self.body, "  br label %{join}");
        }
        self.label(miss);
        if row.native_shared_entry() {
            self.use_body("tr_via");
            let call = self.fresh("via");
            let text = self.row_call(&call, How::Call, "@tr_via", &call_args(regs, t));
            self.body += &text;
            let (text, res) = row.results(&call, "%st", "%mem");
            self.body += &text;
            if res.st != "%st" {
                let _ = writeln!(
                    self.body,
                    "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8",
                    res.st, res.mem
                );
                state = true;
            }
            if packed_join {
                incoming.push((
                    res.regs,
                    format!("%{call}word"),
                    Some(format!("%{call}x_edi")),
                    self.cur.clone(),
                ));
            } else {
                self.body += &row.word(&call);
                incoming.push((res.regs, format!("%{call}w64"), None, self.cur.clone()));
            }
            let _ = writeln!(self.body, "  br label %{join}");
        } else {
            let (back, word) = self.call_runtime(regs, None, t);
            let mtag = self.fresh("missw");
            const { assert!(EXIT_RET | EXIT_JUMP == EXIT_JUMP && EXIT_UNWIND & EXIT_JUMP != 0) };
            let _ = writeln!(
                self.body,
                "  %{mtag}h = icmp eq i64 {word}, {next}\n  %{mtag}u = or i64 {word}, {}\n  %{mtag} = select i1 %{mtag}h, i64 0, i64 %{mtag}u",
                u64::from(EXIT_JUMP) << 32
            );
            incoming.push((back, format!("%{mtag}"), None, self.cur.clone()));
            let _ = writeln!(self.body, "  br label %{join}");
        }
        self.label(join.clone());
        let regs: Regs = std::array::from_fn(|k| {
            let arms: Vec<String> = (incoming.iter())
                .map(|(r, _, _, from)| format!("[ {}, %{from} ]", r[k]))
                .collect();
            let v = format!("%{join}r{k}");
            let _ = writeln!(self.body, "  {v} = phi i32 {}", arms.join(", "));
            v
        });
        if packed_join {
            let w_arms: Vec<String> = (incoming.iter())
                .map(|(_, w, _, from)| format!("[ {w}, %{from} ]"))
                .collect();
            let e_arms: Vec<String> = (incoming.iter())
                .map(|(_, _, e, from)| format!("[ {}, %{from} ]", e.as_deref().unwrap()))
                .collect();
            let _ = writeln!(
                self.body,
                "  %{join}word = phi i64 {}\n  %{join}x_edi = phi i64 {}",
                w_arms.join(", "),
                e_arms.join(", ")
            );
            if state {
                self.body += STATE_MARK;
            }
            return (regs, Back::Body(join));
        }
        let arms: Vec<String> = (incoming.iter())
            .map(|(_, w, _, from)| format!("[ {w}, %{from} ]"))
            .collect();
        let word = format!("%{join}w");
        let _ = writeln!(self.body, "  {word} = phi i64 {}", arms.join(", "));
        if state {
            self.body += STATE_MARK;
        }
        (regs, Back::Zero(word))
    }

    /// Call the shared x86-64 register-form indirect/runtime dispatch stub `@tr_via`: keeps all
    /// 8 guest registers in host registers (~8 B at the call site), directly invokes cached
    /// primary IR bodies (`tr_X`), and falls back to `@tcir_call` on miss. Returns word 0 on
    /// normal return (`Back::Body`).
    fn call_via(&mut self, regs: &Regs, pc: &str) -> (Regs, Back) {
        self.use_body("tr_via");
        let tag = self.fresh("via");
        let text = self.row_call(&tag, How::Call, "@tr_via", &call_args(regs, pc));
        self.body += &text;
        let row = self.row();
        let (text, res) = row.results(&tag, "%st", "%mem");
        self.body += &text;
        if res.st != "%st" {
            let _ = write!(
                self.body,
                "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8\n{STATE_MARK}",
                res.st, res.mem
            );
        }
        (res.regs, Back::Body(tag))
    }

    /// Direct verified IAT import call on x86-64: verify the runtime-loaded IAT target `t` still
    /// equals `expected_pc` (catching runtime IAT hooks/overwrites); on match invoke the shared
    /// `@tr_via_iat` stub with `iat_idx` (calling `@tcir_builtin` directly with no `dispatch`
    /// hash lookup), otherwise fall back to `@tr_via` with the actual runtime `t`.
    fn call_iat(&mut self, regs: &Regs, t: &str, expected_pc: u32, iat_idx: u32) -> (Regs, Back) {
        self.use_body("tr_via_iat");
        self.use_body("tr_via");
        let row = self.row();
        let (hit, miss, join) = (
            self.fresh("iathit"),
            self.fresh("iatmiss"),
            self.fresh("iatjoin"),
        );
        let _ = writeln!(
            self.body,
            "  %{hit}ok = icmp eq i32 {t}, {}\n  br i1 %{hit}ok, label %{hit}, label %{miss}, !prof !5",
            expected_pc as i32
        );
        let packed_join = row.packed();
        let mut incoming: Vec<(Regs, String, Option<String>, String)> = Vec::new();
        let mut state = false;

        self.label(hit);
        let htag = self.fresh("iat");
        let idx_s = (iat_idx as i32).to_string();
        let htext = self.row_call(&htag, How::Call, "@tr_via_iat", &call_args(regs, &idx_s));
        self.body += &htext;
        let (text, hres) = row.results(&htag, "%st", "%mem");
        self.body += &text;
        if hres.st != "%st" {
            let _ = writeln!(
                self.body,
                "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8",
                hres.st, hres.mem
            );
            state = true;
        }
        if packed_join {
            incoming.push((
                hres.regs,
                format!("%{htag}word"),
                Some(format!("%{htag}x_edi")),
                self.cur.clone(),
            ));
        } else {
            self.body += &row.word(&htag);
            incoming.push((hres.regs, format!("%{htag}w64"), None, self.cur.clone()));
        }
        let _ = writeln!(self.body, "  br label %{join}");

        self.label(miss);
        let mtag = self.fresh("via");
        let mtext = self.row_call(&mtag, How::Call, "@tr_via", &call_args(regs, t));
        self.body += &mtext;
        let (text, mres) = row.results(&mtag, "%st", "%mem");
        self.body += &text;
        if mres.st != "%st" {
            let _ = writeln!(
                self.body,
                "  store ptr {}, ptr %st_at, align 8\n  store ptr {}, ptr %mem_at, align 8",
                mres.st, mres.mem
            );
            state = true;
        }
        if packed_join {
            incoming.push((
                mres.regs,
                format!("%{mtag}word"),
                Some(format!("%{mtag}x_edi")),
                self.cur.clone(),
            ));
        } else {
            self.body += &row.word(&mtag);
            incoming.push((mres.regs, format!("%{mtag}w64"), None, self.cur.clone()));
        }
        let _ = writeln!(self.body, "  br label %{join}");

        self.label(join.clone());
        let regs: Regs = std::array::from_fn(|k| {
            let arms: Vec<String> = (incoming.iter())
                .map(|(r, _, _, from)| format!("[ {}, %{from} ]", r[k]))
                .collect();
            let v = format!("%{join}r{k}");
            let _ = writeln!(self.body, "  {v} = phi i32 {}", arms.join(", "));
            v
        });
        if packed_join {
            let w_arms: Vec<String> = (incoming.iter())
                .map(|(_, w, _, from)| format!("[ {w}, %{from} ]"))
                .collect();
            let e_arms: Vec<String> = (incoming.iter())
                .map(|(_, _, e, from)| format!("[ {}, %{from} ]", e.as_deref().unwrap()))
                .collect();
            let _ = writeln!(
                self.body,
                "  %{join}word = phi i64 {}\n  %{join}x_edi = phi i64 {}",
                w_arms.join(", "),
                e_arms.join(", ")
            );
            if state {
                self.body += STATE_MARK;
            }
            return (regs, Back::Body(join));
        }
        let arms: Vec<String> = (incoming.iter())
            .map(|(_, w, _, from)| format!("[ {w}, %{from} ]"))
            .collect();
        let word = format!("%{join}w");
        let _ = writeln!(self.body, "  {word} = phi i64 {}", arms.join(", "));
        if state {
            self.body += STATE_MARK;
        }
        (regs, Back::Zero(word))
    }

    /// tc's call in this form. A lowered callee is called by its body, anything else through the runtime.
    pub(super) fn call_registers(&mut self, c: &Call, me: &str) {
        let target = self.constant(c.exit.pc);
        let next = c.exit.next;
        let call_plan = self.frame.call_plan(self.at);
        let tag = &me[1..];
        // For unknown-arity calls, materialize live promoted slots before pushing the return
        // address or checking call depth (so both the callee and any refused-call unwind see them).
        self.materialize_slots(call_plan.pre_spill, &format!("{tag}fp"));
        let mut regs = self.regs(&c.exit.state);
        let body = target.and_then(|t| self.body_of(t));
        let closed_callee = body.is_some()
            && call_plan.check_esp.is_none()
            && target.is_some_and(|t| self.is_closed_callee(t));
        let elide_ret_store = closed_callee && target.is_some_and(|t| self.is_unread_ret_addr(t));
        regs[ESP] = if elide_ret_store {
            let _ = writeln!(self.body, "  {me}sp = sub i32 {}, 4", regs[ESP]);
            format!("{me}sp")
        } else {
            self.push_return(me, c.exit.state[ESP], &regs[ESP], next)
        };
        if c.cont.is_some() && self.primary_target(target).is_some() {
            let live = self.call_live(c.exit.at);
            if live != crate::facts::ALL {
                regs = Self::mask_regs(&regs, live);
            }
        }
        // A return-only primary leaf cannot inspect depth, call out, or touch x87 when integer-only.
        let return_leaf = target
            .filter(|&t| body.is_some() && self.owner(t) == Some(t))
            .and_then(|t| self.by_pc?.get(&t).copied())
            .filter(|r| leaf::inline_return(r));
        let carried = self.carried(return_leaf);
        self.carry_out(carried, &format!("{tag}vo"));
        // Through a pointer, into Windows or into Rust mode the flags are undefined; without
        // the facts, anything may read them.
        let flags_go = c.exit.flags != 0
            && match (target, &body) {
                (Some(t), Some(_)) => self.flags_in(Some(t)),
                _ => self.reads_flags.is_none(),
            };
        let flags = self.val(c.exit.state[FLAGS]);
        self.hand_flags(&flags, flags_go);
        let ptr_flag_call = target.is_none() && self.is_pointer_flag_call(c.exit.at);
        if ptr_flag_call {
            self.store_ret_flags_esp("0");
        }
        let predicted = match target {
            None => self.predicted_bodies(c),
            Some(_) => vec![],
        };
        let (regs, back) = if let (Some(name), Some(t)) = (&body, target) {
            let checked = self.row().depth_checked;
            if checked {
                let (run, full) = self.depth_guard(me);
                // Refused: the trampoline makes the call, with the return address on the stack.
                self.label(full);
                if elide_ret_store {
                    let p = emit_mem_ptr(
                        &mut self.body,
                        &regs[ESP],
                        &format!("{me}r"),
                        self.addresses.is_folded(),
                    );
                    let _ = writeln!(
                        self.body,
                        "  store i32 {}, ptr {p}, align 1, !tbaa !4",
                        next as i32
                    );
                }
                self.carry_rest(carried, &format!("{tag}fo"));
                self.leave_unwind_spill(&regs, t, call_plan.cold_spill, tag);
                self.label(run);
            }
            self.use_body(name);
            if return_leaf.is_none() && checked {
                self.count_call(1);
            }
            let (res_regs, back) = self.call_body(name, &regs, t);
            if return_leaf.is_none() && checked {
                self.count_call(-1);
            }
            let normal_callee = return_leaf.is_some() || self.primary_target(Some(t)).is_some();
            let back = if normal_callee {
                back
            } else {
                let Back::Body(ctag) = back else {
                    unreachable!()
                };
                self.body += &self.row().word(&ctag);
                Back::Runtime(format!("%{ctag}w64"))
            };
            (res_regs, back)
        } else if !predicted.is_empty() {
            let t = self.val(c.exit.pc);
            self.call_predicted(me, &regs, &t, next, &predicted, carried)
        } else if self.row().native_shared_entry()
            && target.is_none()
            && let Some(&(expected_pc, iat_idx)) = self.iat_calls.and_then(|m| m.get(&c.exit.at))
        {
            let t = self.val(c.exit.pc);
            self.call_iat(&regs, &t, expected_pc, iat_idx)
        } else if self.row().native_shared_entry() && target.and_then(|t| self.tc?(t)).is_none() {
            let t = self.val(c.exit.pc);
            self.call_via(&regs, &t)
        } else {
            let t = self.val(c.exit.pc);
            let (regs, word) = self.call_runtime(&regs, target, &t);
            (regs, Back::Runtime(word))
        };
        if !closed_callee {
            self.come_back(&regs, &back, next, carried, call_plan);
            self.emit_tso_reload();
        }
        if ptr_flag_call {
            self.check_ret_flags_esp(c.exit.at, &regs[ESP]);
        }
        // The flags of a return a caller reads: the callee stored them.
        let returned = ptr_flag_call
            || match self.flag_returns {
                None => true,
                Some(marks) => (target.filter(|_| body.is_some()))
                    .is_some_and(|t| marks.contains(&self.owner(t).unwrap_or(t))),
            };
        let flags = if returned {
            self.load_state(S_FLAGS)
        } else {
            "0".into()
        };
        match c.cont {
            Some(to) => {
                if self.tso_mode == tso::TsoMode::SerialOsr && return_leaf.is_none() {
                    let osr_ok = self.fresh("tso_ok");
                    let osr_mt = self.fresh("tso_osr");
                    let osr_p = format!("%{}", self.fresh("tso_p"));
                    let load = self.shared_load(Shared::Parallel);
                    let _ = writeln!(
                        self.body,
                        "  {osr_p} = {load}\n  {osr_p}z = icmp eq i8 {osr_p}, 0\n  br i1 {osr_p}z, label %{osr_ok}, label %{osr_mt}, !prof !5"
                    );
                    self.label(osr_mt);
                    self.carry_rest(carried, &format!("{tag}to"));
                    let mut osr_args: Vec<String> = regs.iter().cloned().collect();
                    osr_args.push(flags.clone());
                    self.enter_mid(&osr_args, next, call_plan.cold_spill);
                    self.label(osr_ok);
                }
                self.carry_back(carried, &format!("{tag}vi"), to);
                self.reload_slots(call_plan.post_reload, &format!("{tag}fr"));
                // A return-only leaf cannot take a redirect that supplied no
                // f64. Keep the slots authoritative for every other path.
                if let Back::Body(call) = &back
                    && let Some(t) = target
                    && self.facts.is_some_and(|f| f.fp.contains(&t))
                    && self
                        .by_pc
                        .and_then(|m| m.get(&t))
                        .is_some_and(|r| leaf::inline_return(r))
                    && let Some(depths) = self.depths
                    && let d @ 1.. = depths[&self.r.blocks[to as usize].pc]
                {
                    let _ = writeln!(
                        self.body,
                        "  store double %{call}fp, ptr %f{}, align 8",
                        d - 1
                    );
                }
                let regs = Self::mask_regs(&regs, self.cont_live(c.exit.at));
                self.edge(to, regs.into_iter().chain([flags]).collect());
            }
            None => {
                self.carry_rest(carried, &format!("{tag}no"));
                self.materialize_slots(call_plan.cold_spill, &format!("{tag}fn"));
                let pc = (next as i32).to_string();
                self.jump(&regs, &flags, c.after, &pc, Some(next), true, None);
            }
        }
    }
    /// Compact per-thread attention poll at the entry of block `bi` (loop header or call-graph
    /// cycle cut on native unchecked rows). Fast path: one aligned volatile atomic load at
    /// `ATTN_OFF` (-8 from `%st`) and a predicted-not-taken branch. Slow path: spill live GPRs,
    /// flags (including DF), x87 and XMM/MMX, call `tcir_attention(st, pc)`, reload and continue
    /// in place when `0` is returned, or unwind / resume owner on `EXIT_JUMP` / `EXIT_TERMINATE`.
    pub(super) fn emit_attention_poll(&mut self, bi: usize) {
        let pc = self.r.blocks[bi].pc;
        let go = format!("b{bi}_ago");
        let slow = format!("b{bi}_aslow");
        let cont = format!("b{bi}_acont");
        let leave = format!("b{bi}_aleave");
        let pfx = format!("%b{bi}_a");
        if self.r.blocks[bi]
            .ops
            .iter()
            .any(|op| matches!(op, Op::Barrier))
        {
            let _ = writeln!(self.body, "  fence syncscope(\"singlethread\") seq_cst");
        }
        let _ = writeln!(
            self.body,
            "  {pfx}p = getelementptr i8, ptr %st, i64 {ATTN_OFF}
  {pfx}w = load atomic volatile i32, ptr {pfx}p monotonic, align 4, !tbaa !9
  {pfx}z = icmp eq i32 {pfx}w, 0
  br i1 {pfx}z, label %{go}, label %{slow}, !prof !5"
        );
        self.label(slow);
        let in_regs: Regs = std::array::from_fn(|k| format!("%b{bi}_pin{k}"));
        let in_flags = format!("%b{bi}_pin{FLAGS}");
        self.store_state(S_FLAGS, &in_flags);
        let tag = self.fresh("ap");
        let poll_plan = self.frame.poll_plan();
        self.materialize_slots(poll_plan.spill, &format!("{tag}mp"));
        self.spill_fpu(&format!("{tag}fo"));
        let vec_lanes = self.vec.map(|flow| flow.block_start_lanes(bi));
        if let Some((spill, _)) = vec_lanes {
            self.vec_copy_lanes(spill, false);
        }
        let ctag = self.fresh("ac");
        let ctext = self.row_call(
            &ctag,
            How::Call,
            "@tcir_attn_slow",
            &call_args(&in_regs, &(pc as i32).to_string()),
        );
        self.body += &ctext;
        let row = self.row();
        let (rtext, res) = row.results(&ctag, "%st", "%mem");
        self.body += &rtext;
        self.body += &row.word(&ctag);
        let out_regs = res.regs;
        let ares = format!("%{ctag}w64");
        let _ = writeln!(
            self.body,
            "  {pfx}ok = icmp eq i64 {ares}, 0
  br i1 {pfx}ok, label %{cont}, label %{leave}, !prof !5"
        );
        self.label(leave);
        let fpc = self.r.pc;
        if self.facts.is_some_and(|f| f.owner(fpc)) {
            let row = self.row();
            let name = if self.frame.has_promoted() || self.wasm_mid_dispatch || self.internal_mid {
                mid_symbol(fpc)
            } else {
                other_entries(row, fpc)
            };
            let _ = writeln!(
                self.body,
                "  %{tag}kind = lshr i64 {ares}, 32
  %{tag}pc = trunc i64 {ares} to i32
  %{tag}jump = icmp eq i64 %{tag}kind, {EXIT_JUMP}
  br i1 %{tag}jump, label %{tag}check, label %{tag}pass
{tag}check:
  %{tag}entry = call i64 @frame_{fpc:x}(i32 %{tag}pc, i32 {}, i32 {})
  %{tag}same = icmp eq i64 %{tag}entry, %activation
  %{tag}known = icmp ne i64 %{tag}entry, -1
  %{tag}ok = and i1 %{tag}same, %{tag}known
  br i1 %{tag}ok, label %{tag}resume, label %{tag}pass
{tag}resume:",
                out_regs[ESP], out_regs[7]
            );
            if self.is_separate_mid() {
                self.use_body(&name);
                let text = self.row_call(
                    &tag,
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(&out_regs, &format!("%{tag}pc")),
                );
                self.body += &text;
            } else if self.is_shared_mid() {
                let (rs, rm) = (self.fresh("res_s"), self.fresh("res_m"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{rs}, label %{rm}");
                self.label(rm);
                self.use_body(&name);
                let text = self.row_call(
                    &format!("{tag}m"),
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(&out_regs, &format!("%{tag}pc")),
                );
                self.body += &text;
                self.label(rs);
                let (res_regs, res_st, res_mem, res_w) =
                    self.call_body_dyn(&name, &out_regs, &format!("%{tag}pc"));
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, "%entry_ret");
            } else {
                let (res_regs, res_st, res_mem, res_w) =
                    self.call_body_dyn(&name, &out_regs, &format!("%{tag}pc"));
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, "%entry_ret");
            }
            self.label(format!("{tag}pass"));
        }
        self.leave_with_state(&out_regs, &res.st, &res.mem, &ares);
        self.label(cont.clone());
        self.emit_tso_reload();
        let out_flags = self.load_state(S_FLAGS);
        if self.tso_mode == tso::TsoMode::SerialOsr && self.r.entries.iter().any(|&(e, _)| e == pc)
        {
            let osr_ok = self.fresh("tso_aok");
            let osr_mt = self.fresh("tso_aosr");
            let osr_p = format!("%{}", self.fresh("tso_ap"));
            let load = self.shared_load(Shared::Parallel);
            let _ = writeln!(
                self.body,
                "  {osr_p} = {load}\n  {osr_p}z = icmp eq i8 {osr_p}, 0\n  br i1 {osr_p}z, label %{osr_ok}, label %{osr_mt}, !prof !5"
            );
            self.label(osr_mt);
            let mut osr_args: Vec<String> = out_regs.iter().cloned().collect();
            osr_args.push(out_flags.clone());
            self.enter_mid(&osr_args, pc, (0, 0));
            self.label(osr_ok);
        }
        self.reload_slots(poll_plan.reload, &format!("{tag}mr"));
        if let Some(d) = self.depth {
            exchange(&mut self.body, d, true, &format!("{tag}fi"));
        }
        if let Some((_, reload)) = vec_lanes {
            self.vec_copy_lanes(reload, true);
        }
        let cont_end = self.cur.clone();
        let _ = writeln!(self.body, "  br label %{go}");
        self.label(go);
        for k in 0..8 {
            let _ = writeln!(
                self.body,
                "  %b{bi}_p{k} = phi i32 [ %b{bi}_pin{k}, %b{bi} ], [ {}, %{cont_end} ]",
                out_regs[k]
            );
        }
        let _ = writeln!(
            self.body,
            "  %b{bi}_p{FLAGS} = phi i32 [ %b{bi}_pin{FLAGS}, %b{bi} ], [ {out_flags}, %{cont_end} ]"
        );
    }
}

/// Prepend `%at_start` and `%entry_ret` to `entry` when any block references them.
pub(super) fn prepend_entry_ret(
    row: Option<&Row>,
    pc: u32,
    addresses: Addresses,
    entry: &mut String,
    blocks: &[&mut String],
) {
    if row.is_none() {
        return;
    }
    let mut head = String::new();
    if (blocks.iter().any(|b| b.contains("%at_start")) || entry.contains("%at_start"))
        && !entry.contains("%at_start =")
    {
        let _ = writeln!(head, "  %at_start = icmp eq i32 %pc_in, {}", pc as i32);
    }
    if blocks.iter().any(|b| b.contains("%entry_ret")) || entry.contains("%entry_ret") {
        let p = emit_mem_ptr(&mut head, "%esp", "%er_", addresses.is_folded());
        let _ = writeln!(head, "  %entry_ret = load i32, ptr {p}, align 1, !tbaa !4");
    }
    if !head.is_empty() {
        entry.insert_str(0, &head);
    }
}

/// The text after a function's head: `entry` and its blocks. Where callees hand the state
/// pointer and memory base back, each part of a block uses those of the call before it, so
/// that neither has to survive a call.
pub(super) fn thread_state(row: Option<&Row>, entry: &mut String, blocks: &mut [&mut String]) {
    let calls = blocks.iter().any(|b| b.contains(STATE_MARK));
    if !row.is_some_and(|r| r.returns_state()) || !calls {
        return;
    }
    entry.insert_str(0, STATE_SLOTS);
    for (k, block) in blocks.iter_mut().enumerate() {
        let parts = block.split(STATE_MARK).enumerate();
        **block = parts
            .map(|(n, part)| state_part(part, &format!(".{k}_{n}")))
            .collect();
    }
}

/// The names a function's entry derives from the state pointer, with the lines for each.
fn derived(name: &str) -> Option<String> {
    let gep = |from: &str, off: &str| {
        format!("  {name} = getelementptr inbounds i8, ptr {from}, i64 {off}\n")
    };
    let load = |v: &str, global: &str| {
        format!("  {v} = load i64, ptr @{global}, align 8, !invariant.load !{{}}\n")
    };
    Some(match name {
        "%st" => "  %st = load ptr, ptr %st_at, align 8\n".into(),
        "%mem" => "  %mem = load ptr, ptr %mem_at, align 8\n".into(),
        "%vst" => gep("%st", &TC_FPU_ST.to_string()),
        "%topb" => gep("%st", &TC_FPU_TOP.to_string()),
        "%fccb" => "  %fccb = getelementptr inbounds ptr, ptr %topb, i32 1\n".into(),
        "%xmmb" => load("%xmmo", "tcir_xmm_off") + &gep("%st", "%xmmo"),
        _ => {
            let r = name.strip_prefix("%mmb")?.parse::<u32>().ok()?;
            load("%mmo", "tcir_mmx_off")
                + &load("%mms", "tcir_mmx_stride")
                + &format!("  %mmk{r} = mul i64 %mms, {r}\n  %mmq{r} = add i64 %mmo, %mmk{r}\n")
                + &gep("%st", &format!("%mmq{r}"))
        }
    })
}

/// `text` with the state pointer, the memory base and what comes of them under names that end
/// in `suffix`, defined ahead of it.
fn state_part(text: &str, suffix: &str) -> String {
    let mut used = std::collections::BTreeSet::new();
    let body = rename(text, |name| {
        let ours = derived(name).is_some();
        if ours {
            used.insert(name.to_string());
        }
        ours.then(|| format!("{name}{suffix}"))
    });
    if used.contains("%fccb") {
        used.insert("%topb".into());
    }
    if used.iter().any(|n| n != "%mem") {
        used.insert("%st".into());
    }
    let mut head = String::new();
    let mut loaded = std::collections::BTreeSet::new();
    let first = ["%st", "%mem", "%topb"].map(String::from);
    let order = (first.iter().filter(|n| used.contains(*n)))
        .chain(used.iter().filter(|n| !first.contains(n)));
    for name in order {
        for line in derived(name).unwrap_or_default().lines() {
            // %mmo and %mms serve every mm register.
            if loaded.insert(line.to_string()) {
                let line = rename(line, |n| {
                    (!n.ends_with("_at")).then(|| format!("{n}{suffix}"))
                });
                head += &line;
                head.push('\n');
            }
        }
    }
    head + &body
}

/// `text` with the local names `new` has another one for.
fn rename(text: &str, mut new: impl FnMut(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        let (before, name) = rest.split_at(at);
        out += before;
        let end = name[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-$".contains(c)))
            .map_or(name.len(), |n| n + 1);
        let (name, after) = name.split_at(end);
        match new(name) {
            Some(n) => out += &n,
            None => out += name,
        }
        rest = after;
    }
    out + rest
}

/// `t_X`: the function as Rust calls it, with the registers in the state: the trampoline, the
/// runtime's callbacks and the interpreter enter by it. Whether a body for the middle exists
/// (`mid`), whether the first takes any entry (`any`), and whether this is a split chunk
/// (`split`, which never returns word 0).
pub(super) fn wrapper(
    row: &Row,
    pc: u32,
    mid: bool,
    any: bool,
    split: bool,
    folded: bool,
    record: &mut check::Record,
) -> String {
    let mut s =
        format!("define dso_local i64 @t_{pc:x}(ptr %st, ptr %mem, i32 %pc_in) {{\nentry:\n");
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r} = load i32, ptr %{r}_p, align 4, !tbaa !2"
        );
    }
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    let mut run = |tag: &str, name: String, expect_zero: bool| {
        let mut s = String::new();
        if expect_zero {
            let p = emit_mem_ptr(&mut s, "%esp", &format!("%{tag}e"), folded);
            let _ = writeln!(
                s,
                "  %{tag}er = load i32, ptr {p}, align 1, !tbaa !4\n  %{tag}er64 = zext i32 %{tag}er to i64"
            );
        }
        record.call_static(&name, row.param_types());
        s += &row.call(
            tag,
            How::FromC,
            &format!("@{name}"),
            &call_args(&regs, "%pc_in"),
        );
        let (text, res) = row.results(tag, "%st", "%mem");
        s += &text;
        for (k, v) in res.regs.iter().enumerate() {
            let p = format!("%{tag}{}_p", REGS[k]);
            let _ = writeln!(
                s,
                "  {p} = getelementptr inbounds i8, ptr {}, i64 {}\n  store i32 {v}, ptr {p}, align 4, !tbaa !2",
                res.st,
                param_off(k as u32)
            );
        }
        // A jump that no caller took goes on at the trampoline. Word 0 is a normal return to
        // the return address saved at entry ESP.
        s += &row.word(tag);
        let _ = writeln!(
            s,
            "  %{tag}w32 = lshr i64 %{tag}w64, 32
  %{tag}jump = icmp eq i64 %{tag}w32, {EXIT_JUMP}
  %{tag}bare = and i64 %{tag}w64, 4294967295
  %{tag}up = or i64 %{tag}bare, {}
  %{tag}non0 = select i1 %{tag}jump, i64 %{tag}up, i64 %{tag}w64",
            u64::from(EXIT_UNWIND) << 32
        );
        if expect_zero {
            let _ = writeln!(
                s,
                "  %{tag}norm = icmp eq i64 %{tag}w64, 0\n  %{tag}ret = select i1 %{tag}norm, i64 %{tag}er64, i64 %{tag}non0\n  ret i64 %{tag}ret"
            );
        } else {
            let _ = writeln!(s, "  ret i64 %{tag}non0");
        }
        s
    };
    let out = if any {
        s + &run("a", symbol(pc), !split) + "}\n\n"
    } else {
        let _ = write!(
            s,
            "  %start = icmp eq i32 %pc_in, {}\n  br i1 %start, label %first, label %middle, !prof !5\nfirst:\n",
            pc as i32
        );
        s += &run("a", symbol(pc), !split);
        s += "middle:\n";
        s += &if mid {
            run("m", mid_symbol(pc), false)
        } else {
            // No block of the function that anything enters.
            format!(
                "  %none = call i64 @tcir_leave(ptr %st, i32 %pc_in, i32 {EXIT_ENTRY})\n  ret i64 %none\n"
            )
        };
        s + "}\n\n"
    };
    record.check_functions(&out);
    out
}

/// The block a function starts at.
pub(super) fn start(r: &Region) -> B {
    let at = r.entries.iter().find(|e| e.0 == r.pc);
    at.map_or(0, |e| e.1)
}

/// The bodies of `r` in a module of its own, with the wrapper Rust calls.
pub(super) fn emit_bodies(
    out: &mut String,
    r: &Region,
    resolve: &dyn Fn(u32) -> Option<String>,
    decls: &mut Decls,
    native_sse: bool,
    links: Links<'_>,
    record: &mut check::Record,
    handed: &mut BTreeSet<u32>,
) {
    let Some(row) = links.row else { return };
    let narrow_r = links.narrow.filter(|n| n.pc == r.pc);
    if let Some(f) = links.facts.filter(|f| f.owner(r.pc)) {
        let start = out.len();
        f.frame(out, r.pc);
        record.check_functions(&out[start..]);
        if let Some(n) = narrow_r {
            let mut used = n.used.borrow_mut();
            used.insert(r.pc);
            used.extend(f.owners[&r.pc].keys().copied());
        }
    }
    let dyn_tso = if links.tso && !r.dos && tso::has_guest_mem(r) {
        tso::TsoMode::Dynamic
    } else {
        tso::TsoMode::Off
    };
    let mid_sym = mid_symbol(r.pc);
    if !row.mid_apart {
        let links = Links {
            tso_mode: dyn_tso,
            ..links
        };
        let live_all = vec![true; r.blocks.len()];
        let split = !r.hooked
            && !r.split
            && frame::will_promote(
                links.frames.and_then(|f| f.get(&r.pc)),
                r,
                &live_all,
                row.arch != "wasm32",
            );
        if split {
            let plan = (vec_mask(r) & TC_X87 == 0)
                .then(|| primary_entry(r, &[], links.addresses, &|t| links.ret_pop(t)))
                .flatten();
            let mode = plan.map_or(EntryMode::Normal, EntryMode::Primary);
            let mut first = String::new();
            let mut first_rec = check::FnRecord::default();
            let tc = Some(resolve);
            let prim_links = Links {
                wasm_mid_dispatch: true,
                ..links
            };
            emit_with(
                &mut first,
                r,
                tc,
                decls,
                mode,
                native_sse,
                &[],
                prim_links,
                &mut first_rec,
            );
            let resumes = first_rec.calls_name(&mid_sym);
            record.commit(first_rec, handed, narrow_r);
            record.check_functions(&first);
            let mid_call = format!("@{}(", mid_symbol(r.pc));
            let start_arg = format!(", i32 {})", r.pc as i32);
            let start_arg_lead = format!(", i32 {}, i64 ", r.pc as i32);
            let needs_mid_start = links.facts.is_some_and(|f| f.owner(r.pc))
                || first.lines().any(|l| {
                    l.contains(&mid_call) && (l.contains(&start_arg) || l.contains(&start_arg_lead))
                });
            *out += &first;
            if resumes {
                let mid_links = Links {
                    mid_start: needs_mid_start,
                    internal_mid: true,
                    ..links
                };
                let start = out.len();
                let mut mid_rec = check::FnRecord::default();
                emit_with(
                    out,
                    r,
                    tc,
                    decls,
                    EntryMode::OtherEntry,
                    native_sse,
                    &[],
                    mid_links,
                    &mut mid_rec,
                );
                record.commit(mid_rec, handed, narrow_r);
                record.check_functions(&out[start..]);
            }
            *out += &wrapper(
                row,
                r.pc,
                false,
                true,
                r.split,
                links.addresses.is_folded(),
                record,
            );
            return;
        }
        let links = Links {
            mid_start: true,
            ..links
        };
        let start = out.len();
        let mut fn_rec = check::FnRecord::default();
        emit_with(
            out,
            r,
            Some(resolve),
            decls,
            EntryMode::OtherEntry,
            native_sse,
            &[],
            links,
            &mut fn_rec,
        );
        record.commit(fn_rec, handed, narrow_r);
        record.check_functions(&out[start..]);
        *out += &wrapper(
            row,
            r.pc,
            false,
            true,
            r.split,
            links.addresses.is_folded(),
            record,
        );
        return;
    }
    let plan = (vec_mask(r) & TC_X87 == 0)
        .then(|| primary_entry(r, &[], links.addresses, &|t| links.ret_pop(t)))
        .flatten();
    let mode = || plan.map_or(EntryMode::Normal, EntryMode::Primary);
    let tc = Some(resolve);
    let leaf_split = links.tso
        && !r.dos
        && !tso::can_spawn_thread(r)
        && tso::has_guest_mem(r)
        && r.blocks.len() <= 256;
    let osr_split = !leaf_split && tso::can_split_serial_osr(r, &links);
    let can_split = !r.hooked && (leaf_split || osr_split);
    let resumes = if can_split {
        let mut tso_body = String::new();
        let mut tso_rec = check::FnRecord::default();
        let tso_links = Links {
            tso_mode: tso::TsoMode::Always,
            tso_suffix: Some("tso"),
            ..links
        };
        emit_with(
            &mut tso_body,
            r,
            tc,
            decls,
            mode(),
            native_sse,
            &[],
            tso_links,
            &mut tso_rec,
        );
        if tso::contains_ordered_op(&tso_body) {
            let mut st_body = String::new();
            let mut st_rec = check::FnRecord::default();
            let st_links = Links {
                tso_mode: if osr_split {
                    tso::TsoMode::SerialOsr
                } else {
                    tso::TsoMode::Off
                },
                tso_suffix: Some("st"),
                ..links
            };
            emit_with(
                &mut st_body,
                r,
                tc,
                decls,
                mode(),
                native_sse,
                &[],
                st_links,
                &mut st_rec,
            );
            let sym = symbol(r.pc);
            let load = shared_load(Shared::Parallel, links.wasm);
            let regs: Regs = REGS.map(|r| format!("%{r}"));
            let args = call_args(&regs, "%pc_in");
            let disp_start = out.len();
            *out += &row.define_as(&sym, "dso_local ", "");
            let _ = writeln!(
                out,
                "entry:\n  %tso_p = {load}\n  %tso_st = icmp eq i8 %tso_p, 0\n  br i1 %tso_st, label %tso_serial, label %tso_parallel, !prof !5\ntso_serial:"
            );
            let st_sym = format!("{sym}_st");
            let tso_sym = format!("{sym}_tso");
            record.call_static(&st_sym, row.param_types());
            *out += &row.call("tso_sr", How::Jump, &format!("@{st_sym}"), &args);
            *out += "tso_parallel:\n";
            record.call_static(&tso_sym, row.param_types());
            *out += &row.call("tso_pr", How::Jump, &format!("@{tso_sym}"), &args);
            *out += "}\n\n";
            record.check_functions(&out[disp_start..]);
            let resumes = st_rec.calls_name(&mid_sym) || tso_rec.calls_name(&mid_sym);
            record.commit(st_rec, handed, narrow_r);
            record.commit(tso_rec, handed, narrow_r);
            record.check_functions(&st_body);
            record.check_functions(&tso_body);
            *out += &st_body;
            *out += &tso_body;
            resumes
        } else {
            // Discard `tso_rec` cleanly: `tso_body` is never emitted.
            drop(tso_rec);
            let mut first = String::new();
            let mut first_rec = check::FnRecord::default();
            let plain_links = Links {
                tso_mode: tso::TsoMode::Off,
                tso_suffix: None,
                ..links
            };
            emit_with(
                &mut first,
                r,
                tc,
                decls,
                mode(),
                native_sse,
                &[],
                plain_links,
                &mut first_rec,
            );
            let resumes = first_rec.calls_name(&mid_sym);
            record.commit(first_rec, handed, narrow_r);
            record.check_functions(&first);
            *out += &first;
            resumes
        }
    } else {
        let mut first = String::new();
        let mut first_rec = check::FnRecord::default();
        let prim_links = Links {
            tso_mode: dyn_tso,
            ..links
        };
        emit_with(
            &mut first,
            r,
            tc,
            decls,
            mode(),
            native_sse,
            &[],
            prim_links,
            &mut first_rec,
        );
        let resumes = first_rec.calls_name(&mid_sym);
        record.commit(first_rec, handed, narrow_r);
        record.check_functions(&first);
        *out += &first;
        resumes
    };
    let kept = |pc: &u32| (links.narrow).is_none_or(|n| n.pc != r.pc || n.enter.contains(pc));
    let mid = resumes || r.entries.iter().any(|e| e.0 != r.pc && kept(&e.0));
    if mid {
        let links = Links {
            mid_start: resumes,
            tso_mode: dyn_tso,
            ..links
        };
        let mode = EntryMode::OtherEntry;
        let start = out.len();
        let mut mid_rec = check::FnRecord::default();
        emit_with(
            out,
            r,
            tc,
            decls,
            mode,
            native_sse,
            &[],
            links,
            &mut mid_rec,
        );
        record.commit(mid_rec, handed, narrow_r);
        record.check_functions(&out[start..]);
    }
    if !row.native_shared_entry() {
        *out += &wrapper(
            row,
            r.pc,
            mid,
            false,
            r.split,
            links.addresses.is_folded(),
            record,
        );
    }
}

/// One shared C-to-body entry adapter `@tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr %body)`,
/// replacing per-function `t_X` wrappers on native register-form targets (x86-64 and ARM64).
/// `weak_odr` keeps one copy per linked binary while surviving opt DCE when called only from
/// Rust; COMDAT is emitted on x86-64 ELF/COFF and omitted on ARM64 because Mach-O rejects COMDATs.
pub(super) fn shared_enter(row: &Row) -> String {
    let mut s = if row.arch == "x86_64" {
        String::from(
            "$tcir_enter = comdat any\n\
             define weak_odr i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr %body) comdat {\n\
             entry:\n",
        )
    } else {
        String::from(
            "define weak_odr i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr %body) {\n\
             entry:\n",
        )
    };
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r} = load i32, ptr %{r}_p, align 4"
        );
    }
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    s += &row.call("a", How::FromC, "%body", &call_args(&regs, "%pc_in"));
    let (text, res) = row.results("a", "%st", "%mem");
    s += &text;
    for (k, v) in res.regs.iter().enumerate() {
        let p = format!("%a{}_p", REGS[k]);
        let _ = writeln!(
            s,
            "  {p} = getelementptr inbounds i8, ptr {}, i64 {}\n  store i32 {v}, ptr {p}, align 4",
            res.st,
            param_off(k as u32)
        );
    }
    s + &row.word("a")
        + &format!(
            "  %aw32 = lshr i64 %aw64, 32
  %ajump = icmp eq i64 %aw32, {EXIT_JUMP}
  %abare = and i64 %aw64, 4294967295
  %aup = or i64 %abare, {}
  %aret = select i1 %ajump, i64 %aup, i64 %aw64
  ret i64 %aret
}}\n",
            u64::from(EXIT_UNWIND) << 32
        )
}

/// Shared x86-64 register-form indirect/runtime dispatch stub `@tr_via`: probes
/// `Context::func_cache` directly in register ABI for primary IR entries (`fast_ir == 1`),
/// checks `depth < tcir_max_depth`, and calls `*body` without spilling guest registers or
/// crossing into Rust. Misses (uncached, builtins/imports, Rust funcs, middle/split bodies,
/// hooks) spill once inside the shared stub, call `@tcir_call`, reload, and normalize against
/// `[%mem + %esp]` so both hit and miss return word 0 on normal return.
pub(super) fn shared_via(row: &Row, existing: &str, folded: bool) -> String {
    let mut s = String::new();
    if !existing.contains("@tcir_func_cache_off") {
        s += "@tcir_func_cache_off = external global i64\n";
    }
    if row.depth_checked && !existing.contains("@tcir_max_depth") {
        s += "@tcir_max_depth = external hidden global i32\n";
    }
    if !existing.contains("declare i64 @tcir_call(") && !existing.contains("define i64 @tcir_call(")
    {
        s += "declare i64 @tcir_call(ptr, i32)\n";
    }
    if !existing.contains("declare i64 @tcir_builtin(")
        && !existing.contains("define i64 @tcir_builtin(")
    {
        s += "declare i64 @tcir_builtin(ptr, ptr)\n";
    }
    let ty = row.result();
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    let shift = 32 - runtime::FUNC_CACHE.trailing_zeros();
    if row.arch == "x86_64" {
        s += "$tr_via = comdat any\n";
        s += &row.define_as("tr_via", "weak_odr hidden ", " noinline comdat");
    } else {
        s += &row.define_as("tr_via", "weak_odr hidden ", " noinline");
    }
    let fast_ir_tag: u64 = 1u64 << 32; // exit-kind-lint: ok
    let fast_builtin_tag: u64 = 2u64 << 32; // exit-kind-lint: ok
    let hit_label = if row.depth_checked {
        "check_depth"
    } else {
        "fast"
    };
    let _ = writeln!(
        s,
        "entry:\n  \
           %h = mul i32 %pc_in, -1640531535\n  \
           %idx = lshr i32 %h, {shift}\n  \
           %idx64 = zext i32 %idx to i64\n  \
           %off_slot = mul nuw nsw i64 %idx64, 24\n  \
           %fc_off = load i64, ptr @tcir_func_cache_off, align 8, !invariant.load !{{}}\n  \
           %fc_base = getelementptr i8, ptr %st, i64 %fc_off\n  \
           %slot = getelementptr i8, ptr %fc_base, i64 %off_slot\n  \
           %hdr = load i64, ptr %slot, align 8\n  \
           %pc64 = zext i32 %pc_in to i64\n  \
           %want = or i64 %pc64, {fast_ir_tag}\n  \
           %hit = icmp eq i64 %hdr, %want\n  \
           br i1 %hit, label %{hit_label}, label %miss"
    );
    if row.depth_checked {
        let _ = writeln!(
            s,
            "check_depth:\n  \
               %dp = getelementptr i8, ptr %st, i64 {DEPTH_OFF}\n  \
               %d = load i32, ptr %dp, align 4\n  \
               %lim = load volatile i32, ptr @tcir_max_depth, align 4\n  \
               %full = icmp uge i32 %d, %lim\n  \
               br i1 %full, label %refused, label %fast\n\
             refused:"
        );
        s += &row.ret(
            "ref",
            &call_args(&regs, "0"),
            &Leave {
                kind: EXIT_UNWIND,
                pc: "%pc_in",
            },
            "poison",
        );
        let _ = writeln!(
            s,
            "fast:\n  \
               %d1 = add i32 %d, 1\n  \
               store i32 %d1, ptr %dp, align 4\n  \
               %bp = getelementptr i8, ptr %slot, i64 8\n  \
               %body = load ptr, ptr %bp, align 8"
        );
        s += &row.call("f", How::Call, "%body", &call_args(&regs, "poison"));
        if row.returns_state() {
            let _ = writeln!(s, "  %fst = extractvalue {ty} %f, 8");
        }
        let fst = if row.returns_state() { "%fst" } else { "%st" };
        let _ = writeln!(
            s,
            "  %dp2 = getelementptr i8, ptr {fst}, i64 {DEPTH_OFF}\n  \
               %d2 = load i32, ptr %dp2, align 4\n  \
               %d3 = add i32 %d2, -1\n  \
               store i32 %d3, ptr %dp2, align 4\n  \
               ret {ty} %f"
        );
    } else {
        let _ = writeln!(
            s,
            "fast:\n  \
               %bp = getelementptr i8, ptr %slot, i64 8\n  \
               %body = load ptr, ptr %bp, align 8"
        );
        s += &row.call("f", How::Jump, "%body", &call_args(&regs, "poison"));
    }
    s += "miss:\n";
    let ep = emit_mem_ptr(&mut s, "%esp", "%e", folded);
    let _ = writeln!(s, "  %expected = load i32, ptr {ep}, align 1");
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %ms_{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %{r}, ptr %ms_{r}_p, align 4"
        );
    }
    let _ = writeln!(
        s,
        "  %bwant = or i64 %pc64, {fast_builtin_tag}\n  \
           %bhit = icmp eq i64 %hdr, %bwant\n  \
           br i1 %bhit, label %do_builtin, label %do_call\n\
         do_builtin:\n  \
           %bfp = getelementptr i8, ptr %slot, i64 8\n  \
           %bfn = load ptr, ptr %bfp, align 8\n  \
           %wb = call i64 @tcir_builtin(ptr %st, ptr %bfn)\n  \
           br label %after_slow\n\
         do_call:\n  \
           %wc = call i64 @tcir_call(ptr %st, i32 %pc_in)\n  \
           br label %after_slow\n\
         after_slow:\n  \
           %w = phi i64 [%wb, %do_builtin], [%wc, %do_call]"
    );
    let mut loaded: [String; 8] = Default::default();
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %ml_{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %ml_{r} = load i32, ptr %ml_{r}_p, align 4"
        );
        loaded[k] = format!("%ml_{r}");
    }
    let _ = writeln!(
        s,
        "  %exp64 = zext i32 %expected to i64\n  \
           %ok = icmp eq i64 %w, %exp64\n  \
           %up = or i64 %w, {}\n  \
           %nw = select i1 %ok, i64 0, i64 %up",
        u64::from(EXIT_JUMP) << 32
    );
    s += &row.ret_word("m", &call_args(&loaded, "0"), "%nw", "poison");
    s += "}\n";
    s
}

/// Shared x86-64 register-form direct IAT import stub `@tr_via_iat`: called after the caller
/// verifies the loaded IAT slot still matches its expected thunk PC. `%pc_in` carries the index
/// into `@{table_sym}` (`[ContFn; K]`), calling `@tcir_builtin(st, func)` directly without
/// `Context::dispatch` hash lookup or `func_cache` probing. Returns word 0 on normal return.
pub(super) fn shared_via_iat(row: &Row, table_sym: &str, existing: &str, folded: bool) -> String {
    let mut s = String::new();
    let global_pat = format!("@{table_sym}");
    if !existing.contains(&global_pat) {
        let _ = writeln!(s, "@{table_sym} = external constant [0 x ptr]");
    }
    if !existing.contains("declare i64 @tcir_builtin(")
        && !existing.contains("define i64 @tcir_builtin(")
    {
        s += "declare i64 @tcir_builtin(ptr, ptr)\n";
    }
    if row.arch == "x86_64" {
        s += "$tr_via_iat = comdat any\n";
        s += &row.define_as("tr_via_iat", "weak_odr hidden ", " noinline comdat");
    } else {
        s += &row.define_as("tr_via_iat", "weak_odr hidden ", " noinline");
    }
    s += "entry:\n";
    let ep = emit_mem_ptr(&mut s, "%esp", "%e", folded);
    let _ = writeln!(s, "  %expected = load i32, ptr {ep}, align 1");
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %is_{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %{r}, ptr %is_{r}_p, align 4"
        );
    }
    let _ = writeln!(
        s,
        "  %idx = zext i32 %pc_in to i64\n  \
           %fslot = getelementptr inbounds ptr, ptr @{table_sym}, i64 %idx\n  \
           %func = load ptr, ptr %fslot, align 8, !invariant.load !{{}}\n  \
           %w = call i64 @tcir_builtin(ptr %st, ptr %func)"
    );
    let mut loaded: [String; 8] = Default::default();
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %il_{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %il_{r} = load i32, ptr %il_{r}_p, align 4"
        );
        loaded[k] = format!("%il_{r}");
    }
    let _ = writeln!(
        s,
        "  %exp64 = zext i32 %expected to i64\n  \
           %ok = icmp eq i64 %w, %exp64\n  \
           %up = or i64 %w, {}\n  \
           %nw = select i1 %ok, i64 0, i64 %up",
        u64::from(EXIT_JUMP) << 32
    );
    s += &row.ret_word("i", &call_args(&loaded, "0"), "%nw", "poison");
    s += "}\n";
    s
}

/// Shared per-module cold attention trampoline: stores the 8 GPRs to `%st`, calls
/// `tcir_attention(st, pc)`, reloads the 8 GPRs, and returns the word in the body's register
/// convention. Keeps every poll site's cold edge compact (~25 B instead of ~115 B).
pub(super) fn attention_helper(row: &Row) -> String {
    let mut s = row.define_as("tcir_attn_slow", "internal ", " noinline cold");
    s += "entry:\n";
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_sp = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %{r}, ptr %{r}_sp, align 4, !tbaa !2"
        );
    }
    s += "  %w = call i64 @tcir_attention(ptr %st, i32 %pc_in)\n";
    let mut out_regs: [String; 8] = Default::default();
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_lp = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r}_o = load i32, ptr %{r}_lp, align 4, !tbaa !2"
        );
        out_regs[k] = format!("%{r}_o");
    }
    s += &row.ret_word("o", &call_args(&out_regs, "0"), "%w", "poison");
    s + "}\n\n"
}

/// Shared cold trampoline for intra-frame `push target; ...; ret` dispatches: stores the 8 GPRs
/// to `%st`, calls `tcir_ret_dispatch(st, pc)`, reloads the 8 GPRs, and returns the exit word.
pub(super) fn ret_jump_helper(row: &Row) -> String {
    let mut s = String::new();
    if row.arch == "x86_64" {
        s += "$tcir_ret_jump = comdat any\n";
        s += &row.define_as("tcir_ret_jump", "weak_odr hidden ", " noinline cold comdat");
    } else {
        s += &row.define_as("tcir_ret_jump", "internal ", " noinline cold");
    }
    s += "entry:\n";
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_sp = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %{r}, ptr %{r}_sp, align 4, !tbaa !2"
        );
    }
    s += "  %w = call i64 @tcir_ret_dispatch(ptr %st, i32 %pc_in)\n";
    let mut out_regs: [String; 8] = Default::default();
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_lp = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r}_o = load i32, ptr %{r}_lp, align 4, !tbaa !2"
        );
        out_regs[k] = format!("%{r}_o");
    }
    s += &row.ret_word("o", &call_args(&out_regs, "0"), "%w", "poison");
    s + "}\n\n"
}

/// `module` without its declarations of what `more`, the text to append to it, defines: LLVM
/// refuses a module that has both.
pub(super) fn undeclared(module: &str, more: &str) -> String {
    let defined: std::collections::HashSet<&str> = (more.lines())
        .filter_map(check::introduced)
        .filter_map(|(name, defines)| defines.then_some(name))
        .collect();
    let stays = |line: &&str| {
        check::introduced(line).is_none_or(|(name, defines)| defines || !defined.contains(name))
    };
    module.split_inclusive('\n').filter(stays).collect()
}

/// The declarations a module of bodies needs: not of what it has itself.
pub(super) fn declarations(
    text: &str,
    defined: &std::collections::HashSet<String>,
    decls: &mut Decls,
) {
    fn decl_name(line: &str) -> Option<&str> {
        Some(line.split_once('@')?.1.split_once('(')?.0)
    }
    // The wrapper also reports unknown entries when there is no middle body.
    for d in [
        "declare i64 @tcir_attention(ptr, i32) cold",
        "declare i64 @tcir_leave(ptr, i32, i32)",
        "declare i64 @tcir_call(ptr, i32)",
        "declare i64 @tcir_jump(ptr, i32)",
        "declare i64 @tcir_ret_dispatch(ptr, i32)",
        "declare i64 @tcir_left(ptr, i32)",
    ] {
        if decl_name(d).is_some_and(|n| text.contains(&format!("@{n}("))) {
            decls.push(d.into());
        }
    }
    decls.retain(|d| decl_name(d).is_none_or(|n| !defined.contains(n)));
}

/// Prove which non-split functions may return word 0 at every `EXIT_RET` without comparing the
/// popped address against `[entry_esp]`: every reachable `EXIT_RET` pops `[entry_esp]` directly,
/// every tail jump leaves at `entry_esp` to another proved function, and nothing visible through
/// `ESP` or `EBP` writes or escapes `[entry_esp, entry_esp+4)`.
pub fn prove_normal_returns<'a>(regions: impl IntoIterator<Item = &'a Region>) -> BTreeSet<u32> {
    const EBP: usize = 7;
    const EDI: usize = 5;
    const ROUNDS: usize = 40;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Av {
        Entry(u8, i32),
        Const(u32),
        Stack,
        Other,
    }
    impl Av {
        fn stacky(self) -> bool {
            matches!(self, Av::Entry(r, _) if r as usize == ESP || r as usize == EBP)
                || matches!(self, Av::Stack)
        }
        fn join(self, other: Av) -> Av {
            if self == other {
                self
            } else if self.stacky() || other.stacky() {
                Av::Stack
            } else {
                Av::Other
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct St {
        regs: [Av; 8],
        saved_ebp: Option<i32>,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Clean {
        Unseen,
        Known(i32),
        Varies,
        Unsafe,
    }
    impl Clean {
        fn merge(self, other: Clean) -> Clean {
            match (self, other) {
                (Clean::Unsafe, _) | (_, Clean::Unsafe) => Clean::Unsafe,
                (Clean::Varies, _) | (_, Clean::Varies) => Clean::Varies,
                (Clean::Unseen, x) | (x, Clean::Unseen) => x,
                (Clean::Known(a), Clean::Known(b)) if a == b => Clean::Known(a),
                _ => Clean::Varies,
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Sum {
        clean: Clean,
        keeps_ebp: bool,
        max_arg_write: i32,
    }
    const UNSAFE: Sum = Sum {
        clean: Clean::Unsafe,
        keeps_ebp: false,
        max_arg_write: i32::MAX,
    };

    let all: Vec<&Region> = regions.into_iter().collect();
    let mut block_owners: HashMap<u32, u32> = HashMap::new();
    let mut shared_funcs: BTreeSet<u32> = BTreeSet::new();
    for r in &all {
        for b in &r.blocks {
            if let Some(&prev) = block_owners.get(&b.pc) {
                if prev != r.pc {
                    shared_funcs.insert(prev);
                    shared_funcs.insert(r.pc);
                }
            } else {
                block_owners.insert(b.pc, r.pc);
            }
        }
    }

    let mut by_pc: BTreeMap<u32, &Region> = BTreeMap::new();
    for &r in &all {
        if r.split || r.dos || r.hooked || shared_funcs.contains(&r.pc) {
            continue;
        }
        let has_fs = r
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::LoadState(o) if *o == S_FS));
        if !has_fs {
            by_pc.insert(r.pc, r);
        }
    }

    let mut sums: BTreeMap<u32, Sum> = by_pc
        .keys()
        .map(|&pc| {
            (
                pc,
                Sum {
                    clean: Clean::Unseen,
                    keeps_ebp: true,
                    max_arg_write: 0,
                },
            )
        })
        .collect();

    let check_store_addr =
        |addr: Av, size: Option<i32>, st: &mut St, bad: &mut bool, max_arg: &mut i32| match (
            addr, size,
        ) {
            (Av::Entry(r, d), Some(n)) if r as usize == ESP => {
                if let Some(hi) = d.checked_add(n) {
                    if d < 4 && hi > 0 {
                        *bad = true;
                    }
                    if hi > 4 {
                        *max_arg = (*max_arg).max(hi);
                    }
                    if st
                        .saved_ebp
                        .is_some_and(|se| d < se.saturating_add(4) && hi > se)
                    {
                        st.saved_ebp = None;
                    }
                } else {
                    *bad = true;
                }
            }
            (a, _) if a.stacky() => {
                *bad = true;
                st.saved_ebp = None;
                *max_arg = i32::MAX;
            }
            _ => {}
        };

    let check_escape = |v: Av, st: &mut St, bad: &mut bool, max_arg: &mut i32| match v {
        Av::Entry(r, d) if r as usize == ESP => {
            if (0..4).contains(&d) {
                *bad = true;
                *max_arg = i32::MAX;
            } else if d >= 4 {
                *max_arg = i32::MAX;
            } else if st.saved_ebp == Some(d) {
                st.saved_ebp = None;
            }
        }
        Av::Stack => {
            *bad = true;
            st.saved_ebp = None;
            *max_arg = i32::MAX;
        }
        _ => {}
    };

    for round in 0..=ROUNDS {
        let mut changed = false;
        let prev = sums.clone();
        for (&pc, &r) in &by_pc {
            if prev[&pc] == UNSAFE {
                continue;
            }
            let entry_b = start(r) as usize;
            let mut states: Vec<Option<St>> = vec![None; r.blocks.len()];
            states[entry_b] = Some(St {
                regs: std::array::from_fn(|k| Av::Entry(k as u8, 0)),
                saved_ebp: None,
            });
            let mut todo = vec![entry_b];
            let mut bad = false;
            let mut clean = Clean::Unseen;
            let mut keeps_ebp = true;
            let mut max_arg = 0i32;
            let mut vals: Vec<Av> = Vec::new();

            while let Some(bi) = todo.pop() {
                let mut st = states[bi].unwrap();
                let ops = &r.blocks[bi].ops;
                vals.clear();
                vals.reserve(ops.len());
                let push_edge = |to: usize,
                                 next_st: St,
                                 states: &mut [Option<St>],
                                 todo: &mut Vec<usize>| {
                    match &mut states[to] {
                        None => {
                            states[to] = Some(next_st);
                            todo.push(to);
                        }
                        Some(old) => {
                            let joined = St {
                                regs: std::array::from_fn(|k| old.regs[k].join(next_st.regs[k])),
                                saved_ebp: if old.saved_ebp == next_st.saved_ebp {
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
                    }
                };

                for op in ops {
                    let v = match op {
                        Op::Param(k) if (*k as usize) < 8 => st.regs[*k as usize],
                        Op::Const(c) => Av::Const(*c),
                        Op::Bin(Bin::Add, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                            (Av::Entry(r, d), Av::Const(c)) | (Av::Const(c), Av::Entry(r, d)) => {
                                Av::Entry(r, d.wrapping_add(c as i32))
                            }
                            (Av::Const(a), Av::Const(b)) => Av::Const(a.wrapping_add(b)),
                            (a, b) if a.stacky() || b.stacky() => Av::Stack,
                            _ => Av::Other,
                        },
                        Op::Bin(Bin::Sub, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                            (Av::Entry(r, d), Av::Const(c)) => {
                                Av::Entry(r, d.wrapping_sub(c as i32))
                            }
                            (Av::Entry(r1, d1), Av::Entry(r2, d2)) if r1 == r2 => {
                                Av::Const(d1.wrapping_sub(d2) as u32)
                            }
                            (Av::Const(a), Av::Const(b)) => Av::Const(a.wrapping_sub(b)),
                            (a, _) if a.stacky() => Av::Stack,
                            _ => Av::Other,
                        },
                        Op::Bin(_, x, y) => {
                            if vals[*x as usize].stacky() || vals[*y as usize].stacky() {
                                Av::Stack
                            } else {
                                Av::Other
                            }
                        }
                        Op::Select(_, x, y) => vals[*x as usize].join(vals[*y as usize]),
                        Op::Load { size: 4, addr, .. } => match vals[*addr as usize] {
                            Av::Entry(r, d) if r as usize == ESP && st.saved_ebp == Some(d) => {
                                Av::Entry(EBP as u8, 0)
                            }
                            _ => Av::Other,
                        },
                        Op::Store { size, addr, val } => {
                            let a = vals[*addr as usize];
                            let v = vals[*val as usize];
                            if *size == 4
                                && matches!(a, Av::Entry(r, d) if r as usize == ESP && d < 0)
                                && v == Av::Entry(EBP as u8, 0)
                                && st.saved_ebp.is_none()
                            {
                                let Av::Entry(_, d) = a else { unreachable!() };
                                st.saved_ebp = Some(d);
                            } else {
                                check_store_addr(
                                    a,
                                    Some(*size as i32),
                                    &mut st,
                                    &mut bad,
                                    &mut max_arg,
                                );
                            }
                            check_escape(v, &mut st, &mut bad, &mut max_arg);
                            Av::Other
                        }
                        Op::Store64(addr, vs) => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(8),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            for &v in vs {
                                check_escape(vals[v as usize], &mut st, &mut bad, &mut max_arg);
                            }
                            Av::Other
                        }
                        Op::Store128(addr, vs) => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(16),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            for &v in vs {
                                check_escape(vals[v as usize], &mut st, &mut bad, &mut max_arg);
                            }
                            Av::Other
                        }
                        Op::X87(X87::StoreF64(addr)) => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(8),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::RepStr { state, .. } => {
                            check_store_addr(
                                vals[state[EDI] as usize],
                                None,
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::FpuImage(_, addr) => {
                            check_store_addr(
                                vals[*addr as usize],
                                None,
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::Swap { size, addr, .. }
                        | Op::Locked { size, addr, .. }
                        | Op::CmpXchg { size, addr, .. } => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(*size as i32),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::CmpXchg8 { addr, .. } => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(8),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::MaskMov { addr, .. } => {
                            check_store_addr(
                                vals[*addr as usize],
                                Some(4),
                                &mut st,
                                &mut bad,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::DivError { .. }
                        | Op::Fallback { .. }
                        | Op::Ext { .. }
                        | Op::Dos { .. } => {
                            bad = true;
                            st.saved_ebp = None;
                            max_arg = i32::MAX;
                            Av::Other
                        }
                        Op::Call(c) => {
                            let esp = vals[c.exit.state[ESP] as usize];
                            for k in (0..8).filter(|&k| k != ESP) {
                                check_escape(
                                    vals[c.exit.state[k] as usize],
                                    &mut st,
                                    &mut bad,
                                    &mut max_arg,
                                );
                            }
                            let Av::Entry(r_sp, d) = esp else {
                                bad = true;
                                max_arg = i32::MAX;
                                st.saved_ebp = None;
                                vals.push(Av::Other);
                                continue;
                            };
                            if r_sp as usize != ESP || d > 0 {
                                bad = true;
                                max_arg = i32::MAX;
                                st.saved_ebp = None;
                                vals.push(Av::Other);
                                continue;
                            }
                            let callee = match vals[c.exit.pc as usize] {
                                Av::Const(t) => prev.get(&t).copied(),
                                _ => None,
                            };
                            let Some(csum) = callee else {
                                bad = true;
                                max_arg = i32::MAX;
                                st.saved_ebp = None;
                                vals.push(Av::Other);
                                continue;
                            };
                            let reach = d.saturating_sub(4).saturating_add(csum.max_arg_write);
                            if reach > 0 {
                                bad = true;
                            }
                            if reach > 4 {
                                max_arg = max_arg.max(reach);
                            }
                            if st.saved_ebp.is_some_and(|se| d > se || reach > se) {
                                st.saved_ebp = None;
                            }
                            if let Some(to) = c.cont {
                                match csum.clean {
                                    Clean::Unseen => {}
                                    Clean::Known(n) => {
                                        let mut regs = [Av::Other; 8];
                                        regs[ESP] = Av::Entry(ESP as u8, d.wrapping_add(n));
                                        regs[EBP] = if csum.keeps_ebp {
                                            vals[c.exit.state[EBP] as usize]
                                        } else {
                                            Av::Stack
                                        };
                                        push_edge(
                                            to as usize,
                                            St {
                                                regs,
                                                saved_ebp: st.saved_ebp,
                                            },
                                            &mut states,
                                            &mut todo,
                                        );
                                    }
                                    Clean::Varies | Clean::Unsafe => {
                                        bad = true;
                                    }
                                }
                            }
                            Av::Other
                        }
                        Op::Br(t) | Op::BrIf(_, t) => {
                            match t {
                                Target::Block(e) => {
                                    let regs = std::array::from_fn(|k| vals[e.args[k] as usize]);
                                    push_edge(
                                        e.to as usize,
                                        St {
                                            regs,
                                            saved_ebp: st.saved_ebp,
                                        },
                                        &mut states,
                                        &mut todo,
                                    );
                                }
                                Target::Out(x) => match x.kind {
                                    EXIT_RET => {
                                        let pops_entry = matches!(
                                            ops.get(x.pc as usize),
                                            Some(Op::Load { size: 4, addr, .. })
                                                if vals[*addr as usize] == Av::Entry(ESP as u8, 0)
                                        );
                                        if pops_entry
                                            && let Av::Entry(r_sp, n) = vals[x.state[ESP] as usize]
                                            && r_sp as usize == ESP
                                            && n >= 4
                                        {
                                            clean = clean.merge(Clean::Known(n - 4));
                                            if vals[x.state[EBP] as usize]
                                                != Av::Entry(EBP as u8, 0)
                                            {
                                                keeps_ebp = false;
                                            }
                                        } else {
                                            bad = true;
                                        }
                                    }
                                    EXIT_JUMP | EXIT_NEXT => {
                                        if let Av::Const(t) = vals[x.pc as usize]
                                            && vals[x.state[ESP] as usize]
                                                == Av::Entry(ESP as u8, 0)
                                            && let Some(&tsum) = prev.get(&t)
                                        {
                                            max_arg = max_arg.max(tsum.max_arg_write);
                                            clean = clean.merge(tsum.clean);
                                            if tsum.clean == Clean::Unsafe {
                                                bad = true;
                                            }
                                            if !tsum.keeps_ebp
                                                || vals[x.state[EBP] as usize]
                                                    != Av::Entry(EBP as u8, 0)
                                            {
                                                keeps_ebp = false;
                                            }
                                        } else {
                                            bad = true;
                                            max_arg = i32::MAX;
                                        }
                                    }
                                    EXIT_TRAP | EXIT_GAP | EXIT_GUARD | EXIT_UNWIND
                                    | EXIT_ENTRY => {}
                                    _ => bad = true,
                                },
                            }
                            Av::Other
                        }
                        _ => Av::Other,
                    };
                    vals.push(v);
                }
            }

            let next = if bad {
                UNSAFE
            } else {
                Sum {
                    clean,
                    keeps_ebp,
                    max_arg_write: max_arg,
                }
            };
            if next != prev[&pc] {
                sums.insert(pc, if round == ROUNDS { UNSAFE } else { next });
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    sums.into_iter()
        .filter_map(|(pc, s)| matches!(s.clean, Clean::Known(_) | Clean::Varies).then_some(pc))
        .collect()
}

/// True when every block reachable from `start(r)` has no calls, tail-jumps, traps, divide
/// errors, guards, polls, spin checks, or barriers, and every exit is `EXIT_RET`.
fn is_return_only_leaf(r: &Region) -> bool {
    if r.split || r.dos || r.blocks.is_empty() {
        return false;
    }
    let live = reachable(r, std::iter::once(start(r) as usize));
    let mut has_ret = false;
    for (bi, &is_live) in live.iter().enumerate() {
        if !is_live {
            continue;
        }
        for op in &r.blocks[bi].ops {
            match op {
                Op::Call(_)
                | Op::DivError { .. }
                | Op::Fallback { .. }
                | Op::Ext { .. }
                | Op::Dos { .. }
                | Op::Spin(_)
                | Op::Barrier => return false,
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    if e.poll.is_some() {
                        return false;
                    }
                }
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => {
                    if x.kind != EXIT_RET {
                        return false;
                    }
                    has_ret = true;
                }
                _ => {}
            }
        }
    }
    has_ret
}

/// Prove which non-split lowered primary bodies are **closed** on `row` (`!row.depth_checked`
/// native targets): when entered at `tr_X`, they can ONLY exit via normal `EXIT_RET` returning
/// word `0` — never via `EXIT_JUMP`, `EXIT_UNWIND`, `EXIT_TERMINATE`, `EXIT_TRAP`, `EXIT_GAP`,
/// `EXIT_GUARD`, `DivError`, attention polls, or open/runtime calls. Direct callers may omit
/// the post-call `icmp eq i64 %word, 0` compare and cold exit edge.
pub fn prove_closed_callees<'a>(
    regions: impl IntoIterator<Item = &'a Region>,
    normal_ret: &BTreeSet<u32>,
    poll_entries: &BTreeSet<u32>,
    predicted: Option<&HashMap<u32, Vec<u32>>>,
    row: &Row,
    direct: &dyn Fn(u32) -> bool,
) -> BTreeSet<u32> {
    let all: Vec<&Region> = regions.into_iter().collect();
    let by_pc: HashMap<u32, &Region> = all.iter().map(|&r| (r.pc, r)).collect();
    if row.depth_checked {
        return all
            .into_iter()
            .filter(|r| {
                !r.hooked && normal_ret.contains(&r.pc) && direct(r.pc) && is_return_only_leaf(r)
            })
            .map(|r| r.pc)
            .collect();
    }
    let poll_facts = BodyFacts {
        poll_entries: Some(poll_entries.clone()),
        ..BodyFacts::default()
    };
    // Start from every locally clean `normal_ret` candidate with zero attention polls, and track
    // its direct call and tail-jump dependencies.
    let mut deps: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &r in &all {
        if !normal_ret.contains(&r.pc) || !direct(r.pc) || r.split || r.dos || r.hooked {
            continue;
        }
        if !poll_blocks(
            r,
            Some(&by_pc),
            Some(&poll_facts),
            predicted,
            None,
            row,
            false,
        )
        .is_empty()
        {
            continue;
        }
        let live = reachable(r, std::iter::once(start(r) as usize));
        let mut ok = true;
        let mut out_deps = Vec::new();
        for (bi, &is_live) in live.iter().enumerate() {
            if !is_live || !ok {
                continue;
            }
            let ops = &r.blocks[bi].ops;
            for op in ops {
                match op {
                    Op::DivError { .. }
                    | Op::Fallback { .. }
                    | Op::Ext { .. }
                    | Op::Dos { .. }
                    | Op::Spin(_)
                    | Op::Barrier => {
                        ok = false;
                        break;
                    }
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        if e.poll.is_some() {
                            ok = false;
                            break;
                        }
                    }
                    Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => match x.kind {
                        EXIT_RET => {}
                        EXIT_JUMP | EXIT_NEXT => {
                            if let Some(Op::Const(t)) = ops.get(x.pc as usize)
                                && direct(*t)
                                && by_pc.contains_key(t)
                            {
                                out_deps.push(*t);
                            } else {
                                ok = false;
                                break;
                            }
                        }
                        _ => {
                            ok = false;
                            break;
                        }
                    },
                    Op::Call(c) => {
                        if c.cont.is_some()
                            && let Some(Op::Const(t)) = ops.get(c.exit.pc as usize)
                            && direct(*t)
                            && by_pc.contains_key(t)
                        {
                            out_deps.push(*t);
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        if ok {
            deps.insert(r.pc, out_deps);
        }
    }
    // Greatest fixed point: remove any function whose direct call or tail-jump target is not
    // closed.
    let mut closed: BTreeSet<u32> = deps.keys().copied().collect();
    loop {
        let drop_list: Vec<u32> = closed
            .iter()
            .copied()
            .filter(|pc| !deps[pc].iter().all(|t| closed.contains(t)))
            .collect();
        if drop_list.is_empty() {
            break;
        }
        for pc in drop_list {
            closed.remove(&pc);
        }
    }
    closed
}

/// True iff op `vi` (an `Op::Load { size: 4, .. }` at `[entry_esp]`) is ONLY ever used as the
/// `pc` operand of an `EXIT_RET` exit in `ops`, and nowhere else.
fn used_only_as_ret_pc(ops: &[Op], vi: usize) -> bool {
    let target = vi as V;
    let mut seen_ret = false;
    for op in &ops[vi + 1..] {
        match op {
            Op::Br(Target::Out(x)) if x.kind == EXIT_RET => {
                if x.state.contains(&target) {
                    return false;
                }
                if x.pc == target {
                    seen_ret = true;
                }
            }
            Op::BrIf(cond, Target::Out(x)) if x.kind == EXIT_RET => {
                if *cond == target || x.state.contains(&target) {
                    return false;
                }
                if x.pc == target {
                    seen_ret = true;
                }
            }
            _ => {
                let mut used = false;
                inputs(op, |v| used |= v == target);
                if used {
                    return false;
                }
            }
        }
    }
    seen_ret
}

/// Prove which **closed** primary bodies NEVER read, write, or escape their return-address slot
/// `[entry_esp, entry_esp+4)` (other than popping it solely for `EXIT_RET`), nor expose it to
/// any nested call's stack-argument reads or a tail-jump that reads it. Direct callers of these
/// functions may elide storing the 4-byte guest return address in `push_return` (still
/// decrementing `ESP` by 4, and storing the return address on any `depth_checked` refusal path).
pub fn prove_unread_ret_addr<'a>(
    regions: impl IntoIterator<Item = &'a Region>,
    closed: &BTreeSet<u32>,
) -> BTreeSet<u32> {
    const EBP: usize = 7;
    const ESI: usize = 4;
    const ROUNDS: usize = 40;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Av {
        Entry(u8, i32),
        Const(u32),
        Stack,
        Other,
    }
    impl Av {
        fn stacky(self) -> bool {
            matches!(self, Av::Entry(r, _) if r as usize == ESP || r as usize == EBP)
                || matches!(self, Av::Stack)
        }
        fn join(self, other: Av) -> Av {
            if self == other {
                self
            } else if self.stacky() || other.stacky() {
                Av::Stack
            } else {
                Av::Other
            }
        }
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct St {
        regs: [Av; 8],
        saved_ebp: Option<i32>,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct RSum {
        reads_ret: bool,
        max_arg_read: i32,
        clean: Option<i32>,
        keeps_ebp: bool,
    }
    const UNSAFE: RSum = RSum {
        reads_ret: true,
        max_arg_read: i32::MAX,
        clean: None,
        keeps_ebp: false,
    };

    let by_pc: BTreeMap<u32, &Region> = regions
        .into_iter()
        .filter(|r| !r.hooked && closed.contains(&r.pc))
        .map(|r| (r.pc, r))
        .collect();
    if by_pc.is_empty() {
        return BTreeSet::new();
    }

    // Seed with optimistic summary (no return-slot reads, 0 arg reads) and iterate to fixed
    // point. Because `closed` is strictly acyclic on `!depth_checked`, this converges quickly.
    let mut sums: BTreeMap<u32, RSum> = by_pc
        .keys()
        .map(|&pc| {
            (
                pc,
                RSum {
                    reads_ret: false,
                    max_arg_read: 0,
                    clean: None,
                    keeps_ebp: true,
                },
            )
        })
        .collect();

    let check_read =
        |addr: Av, size: Option<i32>, reads_ret: &mut bool, max_arg: &mut i32| match (addr, size) {
            (Av::Entry(r, d), Some(n)) if r as usize == ESP => {
                if let Some(hi) = d.checked_add(n) {
                    if d < 4 && hi > 0 {
                        *reads_ret = true;
                    }
                    if hi > 4 {
                        *max_arg = (*max_arg).max(hi);
                    }
                } else {
                    *reads_ret = true;
                    *max_arg = i32::MAX;
                }
            }
            (a, _) if a.stacky() => {
                *reads_ret = true;
                *max_arg = i32::MAX;
            }
            _ => {}
        };

    for round in 0..=ROUNDS {
        let mut changed = false;
        let prev = sums.clone();
        for (&pc, &r) in &by_pc {
            let entry_b = start(r) as usize;
            let mut states: Vec<Option<St>> = vec![None; r.blocks.len()];
            states[entry_b] = Some(St {
                regs: std::array::from_fn(|k| Av::Entry(k as u8, 0)),
                saved_ebp: None,
            });
            let mut todo = vec![entry_b];
            let mut reads_ret = false;
            let mut max_arg = 0i32;
            let mut clean: Option<Option<i32>> = None; // None=unseen, Some(Some(n))=known, Some(None)=varies
            let mut keeps_ebp = true;
            let mut vals: Vec<Av> = Vec::new();

            while let Some(bi) = todo.pop() {
                let mut st = states[bi].unwrap();
                let ops = &r.blocks[bi].ops;
                vals.clear();
                vals.reserve(ops.len());
                let push_edge = |to: usize,
                                 next_st: St,
                                 states: &mut [Option<St>],
                                 todo: &mut Vec<usize>| {
                    match &mut states[to] {
                        None => {
                            states[to] = Some(next_st);
                            todo.push(to);
                        }
                        Some(old) => {
                            let joined = St {
                                regs: std::array::from_fn(|k| old.regs[k].join(next_st.regs[k])),
                                saved_ebp: if old.saved_ebp == next_st.saved_ebp {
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
                    }
                };

                for (vi, op) in ops.iter().enumerate() {
                    let v = match op {
                        Op::Param(k) if (*k as usize) < 8 => st.regs[*k as usize],
                        Op::Const(c) => Av::Const(*c),
                        Op::Bin(Bin::Add, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                            (Av::Entry(r, d), Av::Const(c)) | (Av::Const(c), Av::Entry(r, d)) => {
                                Av::Entry(r, d.wrapping_add(c as i32))
                            }
                            (Av::Const(a), Av::Const(b)) => Av::Const(a.wrapping_add(b)),
                            (a, b) if a.stacky() || b.stacky() => Av::Stack,
                            _ => Av::Other,
                        },
                        Op::Bin(Bin::Sub, x, y) => match (vals[*x as usize], vals[*y as usize]) {
                            (Av::Entry(r, d), Av::Const(c)) => {
                                Av::Entry(r, d.wrapping_sub(c as i32))
                            }
                            (Av::Entry(r1, d1), Av::Entry(r2, d2)) if r1 == r2 => {
                                Av::Const(d1.wrapping_sub(d2) as u32)
                            }
                            (Av::Const(a), Av::Const(b)) => Av::Const(a.wrapping_sub(b)),
                            (a, _) if a.stacky() => Av::Stack,
                            _ => Av::Other,
                        },
                        Op::Bin(_, x, y) => {
                            if vals[*x as usize].stacky() || vals[*y as usize].stacky() {
                                Av::Stack
                            } else {
                                Av::Other
                            }
                        }
                        Op::Select(_, x, y) => vals[*x as usize].join(vals[*y as usize]),
                        Op::Load { size, addr, .. } => {
                            let a = vals[*addr as usize];
                            if *size == 4
                                && a == Av::Entry(ESP as u8, 0)
                                && used_only_as_ret_pc(ops, vi)
                            {
                                // Normal `ret` popping `[entry_esp]`: `leave_normal` omits the
                                // load, so `[entry_esp]` is never observed.
                                Av::Other
                            } else {
                                check_read(a, Some(*size as i32), &mut reads_ret, &mut max_arg);
                                match a {
                                    Av::Entry(r, d)
                                        if *size == 4
                                            && r as usize == ESP
                                            && st.saved_ebp == Some(d) =>
                                    {
                                        Av::Entry(EBP as u8, 0)
                                    }
                                    _ => Av::Other,
                                }
                            }
                        }
                        Op::Load64(addr) => {
                            check_read(vals[*addr as usize], Some(8), &mut reads_ret, &mut max_arg);
                            Av::Other
                        }
                        Op::Load128(addr) => {
                            check_read(
                                vals[*addr as usize],
                                Some(16),
                                &mut reads_ret,
                                &mut max_arg,
                            );
                            Av::Other
                        }
                        Op::X87(
                            X87::LoadF64(addr)
                            | X87::Arith(_, _, FSrc::Mem64(addr))
                            | X87::Com(FSrc::Mem64(addr)),
                        ) => {
                            check_read(vals[*addr as usize], Some(8), &mut reads_ret, &mut max_arg);
                            Av::Other
                        }
                        Op::Swap { size, addr, val }
                        | Op::Locked {
                            size, addr, val, ..
                        } => {
                            let a = vals[*addr as usize];
                            check_read(a, Some(*size as i32), &mut reads_ret, &mut max_arg);
                            if vals[*val as usize].stacky() {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if a.stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::CmpXchg {
                            size, addr, new, ..
                        } => {
                            let a = vals[*addr as usize];
                            check_read(a, Some(*size as i32), &mut reads_ret, &mut max_arg);
                            if vals[*new as usize].stacky() {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if a.stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::CmpXchg8 { addr, new, .. } => {
                            let a = vals[*addr as usize];
                            check_read(a, Some(8), &mut reads_ret, &mut max_arg);
                            if vals[new[0] as usize].stacky() || vals[new[1] as usize].stacky() {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if a.stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::MaskMov { addr, val, .. } => {
                            if vals[*val as usize].stacky() {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if vals[*addr as usize].stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::RepStr { movs, state, .. } => {
                            if *movs {
                                check_read(
                                    vals[state[ESI] as usize],
                                    None,
                                    &mut reads_ret,
                                    &mut max_arg,
                                );
                            }
                            Av::Other
                        }
                        Op::FpuImage(_, addr) => {
                            check_read(vals[*addr as usize], None, &mut reads_ret, &mut max_arg);
                            Av::Other
                        }
                        Op::Store { size, addr, val } => {
                            let a = vals[*addr as usize];
                            let v = vals[*val as usize];
                            if *size == 4
                                && matches!(a, Av::Entry(r, d) if r as usize == ESP && d < 0)
                                && v == Av::Entry(EBP as u8, 0)
                                && st.saved_ebp.is_none()
                            {
                                let Av::Entry(_, d) = a else { unreachable!() };
                                st.saved_ebp = Some(d);
                            } else {
                                // Storing any stack-derived address (other than the prologue's
                                // saved caller EBP) escapes a pointer into/below `[entry_esp]`
                                // that a callee or later load could dereference (H23).
                                if v.stacky() {
                                    reads_ret = true;
                                    max_arg = i32::MAX;
                                }
                                if let Av::Entry(r, d) = a
                                    && r as usize == ESP
                                    && st.saved_ebp.is_some_and(|se| {
                                        d.checked_add(*size as i32)
                                            .is_none_or(|hi| d < se.saturating_add(4) && hi > se)
                                    })
                                {
                                    st.saved_ebp = None;
                                } else if a.stacky() {
                                    st.saved_ebp = None;
                                }
                            }
                            Av::Other
                        }
                        Op::Store64(addr, val) => {
                            if val.iter().any(|&v| vals[v as usize].stacky()) {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if vals[*addr as usize].stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::Store128(addr, val) => {
                            if val.iter().any(|&v| vals[v as usize].stacky()) {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            if vals[*addr as usize].stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::X87(X87::StoreF64(addr)) => {
                            if vals[*addr as usize].stacky() {
                                st.saved_ebp = None;
                            }
                            Av::Other
                        }
                        Op::LoadSlot(_) | Op::StoreSlot(..) => {
                            reads_ret = true;
                            max_arg = i32::MAX;
                            Av::Other
                        }
                        Op::Call(c) => {
                            // Passing a stack-derived pointer in any non-ESP/non-EBP register
                            // escapes `[entry_esp]` because the callee doesn't treat those
                            // entry registers as stacky (H23). (EBP is tracked as stacky in
                            // every callee via `Av::Entry(EBP, 0)`.)
                            let reg_escapes = (0..8).any(|k| {
                                k != ESP && k != EBP && vals[c.exit.state[k] as usize].stacky()
                            });
                            let esp = vals[c.exit.state[ESP] as usize];
                            let callee = match vals[c.exit.pc as usize] {
                                Av::Const(t) => prev.get(&t).copied(),
                                _ => None,
                            };
                            if !reg_escapes
                                && let (Av::Entry(r_sp, d), Some(csum)) = (esp, callee)
                                && r_sp as usize == ESP
                                && d <= 0
                            {
                                let reach = d.saturating_sub(4).saturating_add(csum.max_arg_read);
                                if reach > 0 {
                                    reads_ret = true;
                                }
                                if reach > 4 {
                                    max_arg = max_arg.max(reach);
                                }
                                if st.saved_ebp.is_some_and(|se| reach > se || d > se) {
                                    if st.saved_ebp.is_some_and(|se| reach > se) {
                                        reads_ret = true;
                                        max_arg = i32::MAX;
                                    }
                                    st.saved_ebp = None;
                                }
                                if let Some(to) = c.cont
                                    && let Some(n) = csum.clean
                                {
                                    let mut regs = [Av::Other; 8];
                                    regs[ESP] = Av::Entry(ESP as u8, d.wrapping_add(n));
                                    regs[EBP] = if csum.keeps_ebp {
                                        vals[c.exit.state[EBP] as usize]
                                    } else {
                                        Av::Stack
                                    };
                                    push_edge(
                                        to as usize,
                                        St {
                                            regs,
                                            saved_ebp: st.saved_ebp,
                                        },
                                        &mut states,
                                        &mut todo,
                                    );
                                } else if c.cont.is_some() {
                                    reads_ret = true;
                                    max_arg = i32::MAX;
                                }
                            } else {
                                reads_ret = true;
                                max_arg = i32::MAX;
                            }
                            Av::Other
                        }
                        Op::Br(t) | Op::BrIf(_, t) => {
                            match t {
                                Target::Block(e) => {
                                    let regs = std::array::from_fn(|k| vals[e.args[k] as usize]);
                                    push_edge(
                                        e.to as usize,
                                        St {
                                            regs,
                                            saved_ebp: st.saved_ebp,
                                        },
                                        &mut states,
                                        &mut todo,
                                    );
                                }
                                Target::Out(x) => match x.kind {
                                    EXIT_RET => {
                                        let ret_escapes = (0..8).any(|k| {
                                            if k == ESP {
                                                false
                                            } else if k == EBP {
                                                let v = vals[x.state[EBP] as usize];
                                                v != Av::Entry(EBP as u8, 0) && v.stacky()
                                            } else {
                                                vals[x.state[k] as usize].stacky()
                                            }
                                        });
                                        if !ret_escapes
                                            && let Av::Entry(r_sp, n) = vals[x.state[ESP] as usize]
                                            && r_sp as usize == ESP
                                            && n >= 4
                                        {
                                            let adj = n - 4;
                                            clean = match clean {
                                                None => Some(Some(adj)),
                                                Some(Some(prev_n)) if prev_n == adj => {
                                                    Some(Some(prev_n))
                                                }
                                                _ => Some(None),
                                            };
                                            if vals[x.state[EBP] as usize]
                                                != Av::Entry(EBP as u8, 0)
                                            {
                                                keeps_ebp = false;
                                            }
                                        } else {
                                            reads_ret = true;
                                            max_arg = i32::MAX;
                                        }
                                    }
                                    EXIT_JUMP | EXIT_NEXT => {
                                        let tail_escapes = (0..8).any(|k| {
                                            if k == ESP {
                                                false
                                            } else if k == EBP {
                                                let v = vals[x.state[EBP] as usize];
                                                v != Av::Entry(EBP as u8, 0) && v.stacky()
                                            } else {
                                                vals[x.state[k] as usize].stacky()
                                            }
                                        });
                                        if !tail_escapes
                                            && let Av::Const(t) = vals[x.pc as usize]
                                            && vals[x.state[ESP] as usize]
                                                == Av::Entry(ESP as u8, 0)
                                            && let Some(&tsum) = prev.get(&t)
                                        {
                                            reads_ret |= tsum.reads_ret;
                                            max_arg = max_arg.max(tsum.max_arg_read);
                                            clean = match (clean, tsum.clean) {
                                                (None, Some(n)) => Some(Some(n)),
                                                (Some(Some(a)), Some(b)) if a == b => Some(Some(a)),
                                                (c, None) if c.is_none() => None,
                                                _ => Some(None),
                                            };
                                            if !tsum.keeps_ebp
                                                || vals[x.state[EBP] as usize]
                                                    != Av::Entry(EBP as u8, 0)
                                            {
                                                keeps_ebp = false;
                                            }
                                        } else {
                                            reads_ret = true;
                                            max_arg = i32::MAX;
                                        }
                                    }
                                    _ => {
                                        reads_ret = true;
                                        max_arg = i32::MAX;
                                    }
                                },
                            }
                            Av::Other
                        }
                        _ => Av::Other,
                    };
                    vals.push(v);
                }
            }

            let next = RSum {
                reads_ret,
                max_arg_read: max_arg,
                clean: clean.flatten(),
                keeps_ebp,
            };
            if next != prev[&pc] {
                sums.insert(pc, if round == ROUNDS { UNSAFE } else { next });
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    sums.into_iter()
        .filter_map(|(pc, s)| (!s.reads_ret).then_some(pc))
        .collect()
}

/// Interprocedural dataflow proof identifying lowered `setjmp`-like functions and tail-call
/// wrappers around them (design2-03-code-size §3 & §4b.2):
///
/// - A function is directly `setjmp`-like iff along some path from its primary entry it loads
///   its own return address `[entry_esp]` (`Av::Entry(ESP, 0)`) and stores that value through
///   a non-stack pointer (neither `Av::Entry(ESP, _)` nor `Av::Stack`). This detects linked-in
///   `setjmp` / `_setjmp` / `_setjmp3` and custom inline-asm context savers while NOT firing on
///   `__SEH_prolog`, `__EH_prolog`, or `_chkstk` (which only move `[entry_esp]` on the stack or
///   return/jump through it).
/// - Least fixed point: any function that tail-jumps (`EXIT_JUMP`/`EXIT_NEXT` with
///   `esp == entry_esp`) to a proved `setjmp` function or an external `imports_setjmp` target is
///   also in the set (handling user wrappers around `setjmp`).
pub fn prove_setjmp<'a>(
    regions: impl IntoIterator<Item = &'a Region>,
    imports_setjmp: &dyn Fn(u32) -> bool,
) -> BTreeSet<u32> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Av {
        Const(u32),
        Entry(u8, i32),
        Stack,
        Other,
    }
    impl Av {
        fn join(self, other: Self) -> Self {
            if self == other {
                self
            } else if self.stacky() && other.stacky() {
                Av::Stack
            } else {
                Av::Other
            }
        }
        fn stacky(self) -> bool {
            matches!(self, Av::Entry(r, _) if r as usize == ESP || r as usize == 7)
                || matches!(self, Av::Stack)
        }
    }
    #[derive(Clone, PartialEq, Eq)]
    struct St {
        regs: [Av; 8],
        taint: [bool; 8],
        slots: BTreeMap<i32, bool>,
    }

    let regions: Vec<&Region> = regions.into_iter().collect();
    let mut found: BTreeSet<u32> = BTreeSet::new();
    let mut tail_edges: Vec<(u32, u32)> = Vec::new();

    for &r in &regions {
        if r.split {
            continue;
        }
        let entry_b = start(r) as usize;
        let mut states: Vec<Option<St>> = vec![None; r.blocks.len()];
        states[entry_b] = Some(St {
            regs: std::array::from_fn(|k| Av::Entry(k as u8, 0)),
            taint: [false; 8],
            slots: BTreeMap::new(),
        });
        let mut todo = vec![entry_b];
        let mut stores_ret = false;

        while let Some(bi) = todo.pop() {
            let mut st = states[bi].clone().unwrap();
            let ops = &r.blocks[bi].ops;
            let mut vals: Vec<Av> = Vec::with_capacity(ops.len());
            let mut tv: Vec<bool> = Vec::with_capacity(ops.len());

            let push_edge =
                |to: usize, next_st: St, states: &mut [Option<St>], todo: &mut Vec<usize>| {
                    match &mut states[to] {
                        None => {
                            states[to] = Some(next_st);
                            todo.push(to);
                        }
                        Some(old) => {
                            let mut slots = old.slots.clone();
                            for (&k, &v) in &next_st.slots {
                                if v {
                                    slots.insert(k, true);
                                }
                            }
                            let joined = St {
                                regs: std::array::from_fn(|k| old.regs[k].join(next_st.regs[k])),
                                taint: std::array::from_fn(|k| old.taint[k] || next_st.taint[k]),
                                slots,
                            };
                            if joined != *old {
                                *old = joined;
                                todo.push(to);
                            }
                        }
                    }
                };

            for op in ops {
                let (v, t) = match op {
                    Op::Param(k) if (*k as usize) < 8 => {
                        (st.regs[*k as usize], st.taint[*k as usize])
                    }
                    Op::Const(c) => (Av::Const(*c), false),
                    Op::Bin(Bin::Add, a, b) => {
                        let (va, vb) = (vals[*a as usize], vals[*b as usize]);
                        let (ta, tb) = (tv[*a as usize], tv[*b as usize]);
                        let v = match (va, vb) {
                            (Av::Entry(reg, d), Av::Const(c))
                            | (Av::Const(c), Av::Entry(reg, d)) => {
                                Av::Entry(reg, d.wrapping_add(c as i32))
                            }
                            (Av::Const(x), Av::Const(y)) => Av::Const(x.wrapping_add(y)),
                            (x, y) if x.stacky() || y.stacky() => Av::Stack,
                            _ => Av::Other,
                        };
                        let t = (ta && matches!(vb, Av::Const(0)))
                            || (tb && matches!(va, Av::Const(0)));
                        (v, t)
                    }
                    Op::Bin(Bin::Sub, a, b) => {
                        let (va, vb) = (vals[*a as usize], vals[*b as usize]);
                        let ta = tv[*a as usize];
                        let v = match (va, vb) {
                            (Av::Entry(reg, d), Av::Const(c)) => {
                                Av::Entry(reg, d.wrapping_sub(c as i32))
                            }
                            (Av::Const(x), Av::Const(y)) => Av::Const(x.wrapping_sub(y)),
                            (x, _) if x.stacky() => Av::Stack,
                            _ => Av::Other,
                        };
                        (v, ta && matches!(vb, Av::Const(0)))
                    }
                    Op::Bin(Bin::Or | Bin::Xor, a, b) => {
                        let (va, vb) = (vals[*a as usize], vals[*b as usize]);
                        let (ta, tb) = (tv[*a as usize], tv[*b as usize]);
                        let t = (ta && matches!(vb, Av::Const(0)))
                            || (tb && matches!(va, Av::Const(0)));
                        (Av::Other, t)
                    }
                    Op::Bin(Bin::And, a, b) => {
                        let (va, vb) = (vals[*a as usize], vals[*b as usize]);
                        let (ta, tb) = (tv[*a as usize], tv[*b as usize]);
                        let v = match (va, vb) {
                            (x, y) if x.stacky() || y.stacky() => Av::Stack,
                            _ => Av::Other,
                        };
                        let t = (ta && matches!(vb, Av::Const(u32::MAX)))
                            || (tb && matches!(va, Av::Const(u32::MAX)));
                        (v, t)
                    }
                    Op::Select(_, a, b) => (
                        vals[*a as usize].join(vals[*b as usize]),
                        tv[*a as usize] || tv[*b as usize],
                    ),
                    Op::Load { size, addr, .. } => {
                        let a = vals[*addr as usize];
                        let t = if *size == 4 {
                            match a {
                                Av::Entry(reg, 0) if reg as usize == ESP => true,
                                Av::Entry(reg, d) if reg as usize == ESP => {
                                    st.slots.get(&d).copied().unwrap_or(false)
                                }
                                _ => false,
                            }
                        } else {
                            false
                        };
                        (Av::Other, t)
                    }
                    Op::Store { size, addr, val } => {
                        let a = vals[*addr as usize];
                        let vt = tv[*val as usize];
                        if vt {
                            if let Av::Entry(reg, d) = a
                                && reg as usize == ESP
                                && *size == 4
                            {
                                st.slots.insert(d, true);
                            } else if !a.stacky() {
                                stores_ret = true;
                            }
                        } else if let Av::Entry(reg, d) = a
                            && reg as usize == ESP
                        {
                            st.slots.remove(&d);
                        }
                        (Av::Other, false)
                    }
                    Op::Store64(addr, [lo, hi]) => {
                        let a = vals[*addr as usize];
                        if (tv[*lo as usize] || tv[*hi as usize]) && !a.stacky() {
                            stores_ret = true;
                        }
                        (Av::Other, false)
                    }
                    Op::Br(target) | Op::BrIf(_, target) => {
                        match target {
                            Target::Block(e) => {
                                let next_st = St {
                                    regs: std::array::from_fn(|k| vals[e.args[k] as usize]),
                                    taint: std::array::from_fn(|k| tv[e.args[k] as usize]),
                                    slots: st.slots.clone(),
                                };
                                push_edge(e.to as usize, next_st, &mut states, &mut todo);
                            }
                            Target::Out(x) => {
                                if matches!(x.kind, EXIT_JUMP | EXIT_NEXT)
                                    && let Av::Const(t) = vals[x.pc as usize]
                                    && vals[x.state[ESP] as usize] == Av::Entry(ESP as u8, 0)
                                {
                                    tail_edges.push((r.pc, t));
                                }
                            }
                        }
                        (Av::Other, false)
                    }
                    _ => (Av::Other, false),
                };
                vals.push(v);
                tv.push(t);
            }
        }
        if stores_ret {
            found.insert(r.pc);
        }
    }

    // Least fixed point: any function that tail-jumps at entry ESP to a setjmp import or a
    // proved setjmp function is itself a setjmp wrapper.
    loop {
        let mut added = false;
        for &(from, to) in &tail_edges {
            if !found.contains(&from) && (found.contains(&to) || imports_setjmp(to)) {
                found.insert(from);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    found
}

/// Detect lowered functions that may switch guest stacks before returning (e.g. hand-written
/// coroutines/fibers executing `mov esp, [waits]; ret` or `xchg esp, reg; ret`).
///
/// A function is flagged when it has an `EXIT_RET` whose final `ESP` is neither derived from
/// `entry_esp` nor from `entry_ebp` (ignoring normal dynamic `alloca` frames that restore `ESP`
/// from `EBP` before `ret`). Return addresses of calls to these functions stay enterable in `K`.
pub fn prove_stack_switch<'a>(
    regions: impl IntoIterator<Item = &'a Region>,
) -> std::collections::BTreeSet<u32> {
    let mut switched = BTreeSet::new();
    for r in regions {
        if r.split || r.blocks.is_empty() {
            continue;
        }
        let n = r.blocks.len();
        // Abstract value: true = derived from entry ESP or entry EBP (stacky), false = foreign.
        let mut states: Vec<Option<[bool; 8]>> = vec![None; n];
        let mut entry = [false; 8];
        entry[ESP] = true;
        entry[7] = true; // EBP
        states[0] = Some(entry);
        let mut todo = vec![0usize];
        let mut is_switch = false;
        while let Some(bi) = todo.pop() {
            let Some(st) = states[bi] else { continue };
            let ops = &r.blocks[bi].ops;
            let mut stacky = vec![false; ops.len()];
            let mut div_bad: Option<V> = None;
            for (vi, op) in ops.iter().enumerate() {
                let s = match op {
                    Op::Param(k) if (*k as usize) < 8 => st[*k as usize],
                    Op::Bin(Bin::Add | Bin::Sub | Bin::And, a, b) => {
                        stacky[*a as usize] || stacky[*b as usize]
                    }
                    Op::DivError { bad, .. } => {
                        div_bad = Some(*bad);
                        false
                    }
                    Op::Select(c, a, b) => {
                        // `after_divide_error` rebuilds each GPR right after `Op::DivError` as
                        // `rt = LoadState(param_off(k)); Select(bad, rt, cur)`. Follow `cur` so
                        // functions containing `div`/`idiv` are not falsely marked as stack
                        // switchers: a handler that unwinds exits via `EXIT_UNWIND` (never
                        // `EXIT_RET`), and one that repairs and continues returns to the caller's
                        // return address (with any `at` retry stepping through the interpreter).
                        if div_bad == Some(*c)
                            && *a as usize + 1 == vi
                            && matches!(
                                ops.get(*a as usize),
                                Some(Op::LoadState(off)) if *off < 4 * 8 && *off % 4 == 0
                            )
                        {
                            stacky[*b as usize]
                        } else {
                            stacky[*a as usize] && stacky[*b as usize]
                        }
                    }
                    Op::Call(c) => {
                        if let Some(to) = c.cont {
                            let mut next = [false; 8];
                            next[ESP] = stacky[c.exit.state[ESP] as usize];
                            next[7] = stacky[c.exit.state[7] as usize];
                            let to = to as usize;
                            match &mut states[to] {
                                None => {
                                    states[to] = Some(next);
                                    todo.push(to);
                                }
                                Some(old) => {
                                    let joined = std::array::from_fn(|k| old[k] && next[k]);
                                    if joined != *old {
                                        *old = joined;
                                        todo.push(to);
                                    }
                                }
                            }
                        }
                        false
                    }
                    Op::Br(t) | Op::BrIf(_, t) => {
                        match t {
                            Target::Block(e) => {
                                let next = std::array::from_fn(|k| stacky[e.args[k] as usize]);
                                let to = e.to as usize;
                                match &mut states[to] {
                                    None => {
                                        states[to] = Some(next);
                                        todo.push(to);
                                    }
                                    Some(old) => {
                                        let joined = std::array::from_fn(|k| old[k] && next[k]);
                                        if joined != *old {
                                            *old = joined;
                                            todo.push(to);
                                        }
                                    }
                                }
                            }
                            Target::Out(x) if x.kind == EXIT_RET => {
                                if !stacky[x.state[ESP] as usize] {
                                    is_switch = true;
                                }
                            }
                            _ => {}
                        }
                        false
                    }
                    _ => false,
                };
                stacky[vi] = s;
            }
            if is_switch {
                break;
            }
        }
        if is_switch {
            switched.insert(r.pc);
        }
    }
    switched
}

/// Fast single-region stack cleanup (`ret n` bytes past the return address) for a non-split,
/// non-hooked call-free region whose reachable `EXIT_RET`s all agree on an exact `ESP = entry + d`
/// with `d >= 4`, with no unknown jumps/traps/gaps/guards. Fallback for `intra_frame_ret_blocks_with`
/// when module-wide `BodyFacts::ret_pop` is not populated (H281).
pub fn direct_ret_pop(r: &Region) -> Option<i32> {
    if r.split || r.hooked || r.blocks.is_empty() {
        return None;
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Esp {
        Exact(i32),
        Unknown,
    }
    let n = r.blocks.len();
    let mut states: Vec<Option<[Esp; 8]>> = vec![None; n];
    let s = start(r) as usize;
    let mut entry = [Esp::Unknown; 8];
    entry[ESP] = Esp::Exact(0);
    states[s] = Some(entry);
    let mut todo = vec![s];
    let mut pop: Option<i32> = None;
    while let Some(bi) = todo.pop() {
        let Some(st) = states[bi] else { continue };
        let ops = &r.blocks[bi].ops;
        let mut vals = vec![Esp::Unknown; ops.len()];
        let mut consts: Vec<Option<u32>> = vec![None; ops.len()];
        for (vi, op) in ops.iter().enumerate() {
            let v = match *op {
                Op::Param(k) if (k as usize) < 8 => st[k as usize],
                Op::Const(c) => {
                    consts[vi] = Some(c);
                    Esp::Unknown
                }
                Op::Bin(Bin::Add, a, b) => match (
                    vals[a as usize],
                    consts[b as usize],
                    vals[b as usize],
                    consts[a as usize],
                ) {
                    (Esp::Exact(d), Some(c), _, _) | (_, _, Esp::Exact(d), Some(c)) => {
                        Esp::Exact(d.wrapping_add(c as i32))
                    }
                    _ => Esp::Unknown,
                },
                Op::Bin(Bin::Sub, a, b) => match (vals[a as usize], consts[b as usize]) {
                    (Esp::Exact(d), Some(c)) => Esp::Exact(d.wrapping_sub(c as i32)),
                    _ => Esp::Unknown,
                },
                Op::Select(_, a, b) => {
                    let is_gpr_reload = |v: V| matches!(ops[v as usize], Op::LoadState(off) if off < 32 && off % 4 == 0);
                    if is_gpr_reload(a) {
                        vals[b as usize]
                    } else if is_gpr_reload(b) {
                        vals[a as usize]
                    } else if vals[a as usize] == vals[b as usize] {
                        vals[a as usize]
                    } else {
                        Esp::Unknown
                    }
                }
                Op::Call(_) => return None,
                Op::Br(ref t) | Op::BrIf(_, ref t) => {
                    match t {
                        Target::Block(e) => {
                            let next = std::array::from_fn(|k| vals[e.args[k] as usize]);
                            let to = e.to as usize;
                            match &mut states[to] {
                                None => {
                                    states[to] = Some(next);
                                    todo.push(to);
                                }
                                Some(old) => {
                                    let joined = std::array::from_fn(|k| {
                                        if old[k] == next[k] {
                                            old[k]
                                        } else {
                                            Esp::Unknown
                                        }
                                    });
                                    if joined != *old {
                                        *old = joined;
                                        todo.push(to);
                                    }
                                }
                            }
                        }
                        Target::Out(x) if x.kind == EXIT_RET => {
                            let Esp::Exact(d) = vals[x.state[ESP] as usize] else {
                                return None;
                            };
                            if d < 4 {
                                return None;
                            }
                            let p = d - 4;
                            if pop.is_some_and(|prev| prev != p) {
                                return None;
                            }
                            pop = Some(p);
                        }
                        Target::Out(x) if matches!(x.kind, EXIT_UNWIND | EXIT_ENTRY) => {}
                        Target::Out(_) => return None,
                    }
                    Esp::Unknown
                }
                _ => Esp::Unknown,
            };
            vals[vi] = v;
        }
    }
    pop
}

/// Per-block check for non-split regions: whether a block has an `EXIT_RET` whose final `ESP` is
/// statically bounded at `<= entry_esp` (`Esp(d)` with `d <= 0` or `Range(lo, hi)` with `lo <= 0`),
/// indicating an intra-frame `push target; ...; ret` while `[entry_esp]` is still live on the stack.
/// Excludes normal epilogues (`ESP > entry_esp`), coroutine stack switches (`Foreign`), unknown
/// stdcall post-call stacks (`AtLeast`), and dynamic stack allocations (`Stack`).
pub fn intra_frame_ret_blocks(r: &Region) -> Vec<bool> {
    intra_frame_ret_blocks_with(r, &|_| None)
}

/// `intra_frame_ret_blocks`, using `callee_pop(target)` (bytes popped past the return address by a
/// known direct callee, H281) to preserve exact `ESP` across direct calls instead of degrading to
/// `AtLeast`.
///
/// Scope note (H323, H366): intentionally skips flat DOS (`by_pc` / facts absent), pointer and
/// import calls (unknown cleanup), and dynamic frames for the inline `@tcir_ret_jump` /
/// `@tcir_ret_dispatch` fast path; control flow falls back to the runtime dispatcher. For flags,
/// `front.rs` keeps flags live where ESP is known or tracked after a call (`AfterCall`) and the
/// return slot was written or pushed below entry, spilling `S_FLAGS` on the cold mismatch path in
/// `leave_checked_ret` / portable `exit` (unknown-ESP `ret`s drop flags and are counted/warned).
pub fn intra_frame_ret_blocks_with(
    r: &Region,
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> Vec<bool> {
    let n = r.blocks.len();
    let mut out = vec![false; n];
    if r.split
        || n == 0
        || !r.blocks.iter().any(|b| {
            b.ops
                .iter()
                .any(|op| matches!(op, Op::Store { .. } | Op::Store64(..) | Op::Store128(..)))
        })
    {
        return out;
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Av {
        Esp(i32),
        Range(i32, i32),
        AtLeast(i32),
        Ebp(i32),
        Stack,
        Foreign,
    }
    impl Av {
        fn stacky(self) -> bool {
            !matches!(self, Av::Foreign)
        }
        /// Monotone join into `self` with bounded lattice height (`Esp -> Range -> AtLeast/Stack`)
        /// so loops that adjust `ESP` always converge in O(1) steps per block.
        fn join_into(self, other: Av) -> Av {
            use Av::*;
            if self == other {
                return self;
            }
            match (self, other) {
                (Esp(a), Esp(b)) => Range(a.min(b), a.max(b)),
                (Esp(a), Range(lo, hi)) => Range(lo.min(a), hi.max(a)),
                (Range(lo, hi), Esp(a)) => {
                    if a >= lo && a <= hi {
                        Range(lo, hi)
                    } else if a < lo {
                        Stack
                    } else {
                        AtLeast(lo)
                    }
                }
                (Range(l1, h1), Range(l2, h2)) => {
                    if l2 >= l1 && h2 <= h1 {
                        Range(l1, h1)
                    } else if l2 < l1 {
                        Stack
                    } else {
                        AtLeast(l1)
                    }
                }
                (Esp(a) | Range(a, _), AtLeast(b)) => AtLeast(a.min(b)),
                (AtLeast(a), Esp(b) | Range(b, _) | AtLeast(b)) => {
                    if b >= a {
                        AtLeast(a)
                    } else {
                        Stack
                    }
                }
                (a, b) if a.stacky() || b.stacky() => Stack,
                _ => Foreign,
            }
        }
        fn may_be_intra(self) -> bool {
            match self {
                Av::Esp(d) => d <= 0,
                Av::Range(lo, _) => lo <= 0,
                Av::AtLeast(_) | Av::Ebp(_) | Av::Stack | Av::Foreign => false,
            }
        }
    }

    let mut states: Vec<Option<[Av; 8]>> = vec![None; n];
    let s = start(r) as usize;
    let mut entry = [Av::Foreign; 8];
    entry[ESP] = Av::Esp(0);
    entry[7] = Av::Ebp(0);
    states[s] = Some(entry);
    let mut todo = vec![s];
    while let Some(bi) = todo.pop() {
        let Some(st) = states[bi] else { continue };
        let ops = &r.blocks[bi].ops;
        let mut vals = vec![Av::Foreign; ops.len()];
        let mut consts: Vec<Option<u32>> = vec![None; ops.len()];
        let mut div_bad: Option<V> = None;
        for (vi, op) in ops.iter().enumerate() {
            let v = match *op {
                Op::Param(k) if (k as usize) < 8 => st[k as usize],
                Op::Const(c) => {
                    consts[vi] = Some(c);
                    Av::Foreign
                }
                Op::Bin(Bin::Add, a, b) => {
                    let (va, vb) = (vals[a as usize], vals[b as usize]);
                    match (va, consts[b as usize], vb, consts[a as usize]) {
                        (Av::Esp(d), Some(c), _, _) | (_, _, Av::Esp(d), Some(c)) => {
                            Av::Esp(d.wrapping_add(c as i32))
                        }
                        (Av::Range(lo, hi), Some(c), _, _) | (_, _, Av::Range(lo, hi), Some(c)) => {
                            Av::Range(lo.saturating_add(c as i32), hi.saturating_add(c as i32))
                        }
                        (Av::AtLeast(d), Some(c), _, _) | (_, _, Av::AtLeast(d), Some(c)) => {
                            Av::AtLeast(d.saturating_add(c as i32))
                        }
                        (Av::Ebp(d), Some(c), _, _) | (_, _, Av::Ebp(d), Some(c)) => {
                            Av::Ebp(d.wrapping_add(c as i32))
                        }
                        _ if va.stacky() || vb.stacky() => Av::Stack,
                        _ => Av::Foreign,
                    }
                }
                Op::Bin(Bin::Sub, a, b) => {
                    let (va, vb) = (vals[a as usize], vals[b as usize]);
                    match (va, consts[b as usize]) {
                        (Av::Esp(d), Some(c)) => Av::Esp(d.wrapping_sub(c as i32)),
                        (Av::Range(lo, hi), Some(c)) => {
                            Av::Range(lo.saturating_sub(c as i32), hi.saturating_sub(c as i32))
                        }
                        (Av::AtLeast(d), Some(c)) => Av::AtLeast(d.saturating_sub(c as i32)),
                        (Av::Ebp(d), Some(c)) => Av::Ebp(d.wrapping_sub(c as i32)),
                        _ if va.stacky() || vb.stacky() => Av::Stack,
                        _ => Av::Foreign,
                    }
                }
                Op::Bin(Bin::And, a, b) => {
                    if vals[a as usize].stacky() || vals[b as usize].stacky() {
                        Av::Stack
                    } else {
                        Av::Foreign
                    }
                }
                Op::DivError { bad, .. } => {
                    div_bad = Some(bad);
                    Av::Foreign
                }
                Op::Select(c, a, b) => {
                    // front.rs's `after_divide_error` reloads each register right in front of its
                    // `Select(bad, LoadState(param_off(k)), cur)`; the way on after a divide error
                    // moves none of them, so `cur`'s offset stays known.
                    let reload = |v: V| matches!(ops[v as usize], Op::LoadState(off) if off < 32 && off % 4 == 0);
                    if div_bad == Some(c) && a as usize + 1 == vi && reload(a) {
                        vals[b as usize]
                    } else {
                        vals[a as usize].join_into(vals[b as usize])
                    }
                }
                Op::Call(ref c) => {
                    if let Some(to) = c.cont {
                        let mut next = [Av::Foreign; 8];
                        // `c.exit.state[ESP]` is pre-call ESP (before `call` pushes the return
                        // address); when the callee's stack cleanup (`ret n`) is statically known
                        // (H281), keep exact `Esp(d + n)` / `Range(lo + n, hi + n)`. Otherwise
                        // fall back to `AtLeast(d)` so unknown stdcall callees never cause false
                        // positives (H275).
                        let pop = c
                            .stack_adj
                            .map(|n| n as i32)
                            .or_else(|| consts[c.exit.pc as usize].and_then(callee_pop));
                        next[ESP] = match (vals[c.exit.state[ESP] as usize], pop) {
                            (Av::Esp(d), Some(p)) => Av::Esp(d.wrapping_add(p)),
                            (Av::Range(lo, hi), Some(p)) => {
                                Av::Range(lo.saturating_add(p), hi.saturating_add(p))
                            }
                            (Av::Esp(d) | Av::Range(d, _) | Av::AtLeast(d), _) => Av::AtLeast(d),
                            (Av::Ebp(_) | Av::Stack, _) => Av::Stack,
                            (Av::Foreign, _) => Av::Foreign,
                        };
                        // H277: preserve all x86-32 ABI callee-saved GPRs:
                        // ebx (3), esi (4), edi (5), ebp (7).
                        for k in [3, 4, 5, 7] {
                            next[k] = vals[c.exit.state[k] as usize];
                        }
                        let to = to as usize;
                        match &mut states[to] {
                            None => {
                                states[to] = Some(next);
                                todo.push(to);
                            }
                            Some(old) => {
                                let joined = std::array::from_fn(|k| old[k].join_into(next[k]));
                                if joined != *old {
                                    *old = joined;
                                    todo.push(to);
                                }
                            }
                        }
                    }
                    Av::Foreign
                }
                Op::Br(ref t) | Op::BrIf(_, ref t) => {
                    match t {
                        Target::Block(e) => {
                            let next = std::array::from_fn(|k| vals[e.args[k] as usize]);
                            let to = e.to as usize;
                            match &mut states[to] {
                                None => {
                                    states[to] = Some(next);
                                    todo.push(to);
                                }
                                Some(old) => {
                                    let joined = std::array::from_fn(|k| old[k].join_into(next[k]));
                                    if joined != *old {
                                        *old = joined;
                                        todo.push(to);
                                    }
                                }
                            }
                        }
                        Target::Out(x) if x.kind == EXIT_RET => {
                            if vals[x.state[ESP] as usize].may_be_intra() {
                                out[bi] = true;
                            }
                        }
                        _ => {}
                    }
                    Av::Foreign
                }
                _ => Av::Foreign,
            };
            vals[vi] = v;
        }
    }
    out
}

/// Compute the inter-procedural call / tail-jump / predicted-call cycle cut set over `regions`:
/// every DFS backedge target in the direct call + tail-jump + predicted-call graph is placed in
/// the returned set, guaranteeing that deleting the cut nodes leaves a strictly acyclic DAG.
pub fn compute_cycle_cuts<'a>(
    regions: impl IntoIterator<Item = &'a Region>,
    predicted: Option<&HashMap<u32, Vec<u32>>>,
) -> BTreeSet<u32> {
    let mut by_pc: BTreeMap<u32, &Region> = BTreeMap::new();
    let mut entry_owner: HashMap<u32, u32> = HashMap::new();
    for r in regions {
        by_pc.insert(r.pc, r);
        entry_owner.insert(r.pc, r.pc);
        for &(pc, _) in &r.entries {
            entry_owner.insert(pc, r.pc);
        }
    }
    let mut edges: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut mid_targets: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for (&pc, &r) in &by_pc {
        let out = edges.entry(pc).or_default();
        for b in &r.blocks {
            for op in &b.ops {
                match op {
                    Op::Call(c) => {
                        if let Some(Op::Const(t)) = b.ops.get(c.exit.pc as usize) {
                            if let Some(&o) = entry_owner.get(t) {
                                out.insert(o);
                                if *t != o {
                                    mid_targets.entry(o).or_default().insert(*t);
                                }
                            }
                        } else if let Some(targets) = predicted.and_then(|m| m.get(&c.exit.at)) {
                            for t in targets {
                                if let Some(&o) = entry_owner.get(t) {
                                    out.insert(o);
                                    if *t != o {
                                        mid_targets.entry(o).or_default().insert(*t);
                                    }
                                }
                            }
                        }
                    }
                    Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x))
                        if matches!(x.kind, EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK) =>
                    {
                        if let Some(Op::Const(t)) = b.ops.get(x.pc as usize)
                            && let Some(&o) = entry_owner.get(t)
                        {
                            out.insert(o);
                            if *t != o {
                                mid_targets.entry(o).or_default().insert(*t);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // Iterative 3-color DFS (0 = unvisited, 1 = on stack, 2 = done) in deterministic PC order.
    let mut color: HashMap<u32, u8> = HashMap::with_capacity(by_pc.len());
    let mut cuts: BTreeSet<u32> = BTreeSet::new();
    let mut stack: Vec<(u32, Vec<u32>, usize)> = Vec::new();
    for &start_pc in by_pc.keys() {
        if color.get(&start_pc).copied().unwrap_or(0) != 0 {
            continue;
        }
        color.insert(start_pc, 1);
        let succs: Vec<u32> = edges
            .get(&start_pc)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        stack.push((start_pc, succs, 0));
        while let Some((u, succs, idx)) = stack.last_mut() {
            if *idx < succs.len() {
                let v = succs[*idx];
                *idx += 1;
                match color.get(&v).copied().unwrap_or(0) {
                    1 => {
                        cuts.insert(v);
                    }
                    0 => {
                        color.insert(v, 1);
                        let vs: Vec<u32> = edges
                            .get(&v)
                            .map(|s| s.iter().copied().collect())
                            .unwrap_or_default();
                        stack.push((v, vs, 0));
                    }
                    _ => {}
                }
            } else {
                color.insert(*u, 2);
                stack.pop();
            }
        }
    }
    assert!(is_acyclic(&edges, &cuts), "call-graph cycle cut failed");
    // Include any explicit middle entry PCs targeted by direct calls/tail-jumps into a cut owner.
    let extra: Vec<u32> = cuts
        .iter()
        .filter_map(|o| mid_targets.get(o))
        .flatten()
        .copied()
        .collect();
    cuts.extend(extra);
    cuts
}

fn is_acyclic(edges: &BTreeMap<u32, BTreeSet<u32>>, cuts: &BTreeSet<u32>) -> bool {
    let mut color: HashMap<u32, u8> = HashMap::new();
    let mut stack: Vec<(u32, Vec<u32>, usize)> = Vec::new();
    for &node in edges.keys() {
        if cuts.contains(&node) || color.get(&node).copied().unwrap_or(0) != 0 {
            continue;
        }
        color.insert(node, 1);
        let succs: Vec<u32> = edges[&node]
            .iter()
            .copied()
            .filter(|v| !cuts.contains(v))
            .collect();
        stack.push((node, succs, 0));
        while let Some((u, succs, idx)) = stack.last_mut() {
            if *idx < succs.len() {
                let v = succs[*idx];
                *idx += 1;
                match color.get(&v).copied().unwrap_or(0) {
                    1 => return false,
                    0 => {
                        color.insert(v, 1);
                        let vs: Vec<u32> = edges
                            .get(&v)
                            .map(|s| s.iter().copied().filter(|w| !cuts.contains(w)).collect())
                            .unwrap_or_default();
                        stack.push((v, vs, 0));
                    }
                    _ => {}
                }
            } else {
                color.insert(*u, 2);
                stack.pop();
            }
        }
    }
    true
}

/// Which blocks of `r` get a compact per-thread attention poll in native unchecked bodies:
/// - empty on depth-checked rows (wasm32, `X86_64_CHECKED`) and flat DOS;
/// - entry block if `r.pc` is in the inter-procedural cycle-cut set (`compute_cycle_cuts`);
/// - intra-procedural DFS backedge targets whose loop contains a call, `Op::Spin`, `Op::Barrier`,
///   no exit, or a read-only loop-invariant memory load (spin wait `while (t == g_t);`);
/// - any block containing `Op::Spin(_)` or `Op::Barrier`.
pub(super) fn poll_blocks(
    r: &Region,
    by_pc: Option<&HashMap<u32, &Region>>,
    facts: Option<&BodyFacts>,
    predicted: Option<&HashMap<u32, Vec<u32>>>,
    iat_calls: Option<&HashMap<u32, (u32, u32)>>,
    row: &Row,
    mid: bool,
) -> BTreeSet<usize> {
    let mut polled = BTreeSet::new();
    if row.depth_checked || r.dos {
        return polled;
    }
    let cuts: std::borrow::Cow<'_, BTreeSet<u32>> =
        if let Some(cuts) = facts.and_then(|f| f.poll_entries.as_ref()) {
            std::borrow::Cow::Borrowed(cuts)
        } else if let Some(by_pc) = by_pc {
            std::borrow::Cow::Owned(compute_cycle_cuts(by_pc.values().copied(), predicted))
        } else {
            std::borrow::Cow::Owned(compute_cycle_cuts(std::iter::once(r), predicted))
        };
    let cut_entry = cuts.contains(&r.pc);
    let n = r.blocks.len();
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut block_has_runtime_or_cut_call = vec![false; n];
    for (bi, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Spin(_) | Op::Barrier => {
                    polled.insert(bi);
                }
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    let to = e.to as usize;
                    if !succs[bi].contains(&to) {
                        succs[bi].push(to);
                        preds[to].push(bi);
                    }
                }
                Op::Call(c) => {
                    if let Some(to) = c.cont.map(|b| b as usize)
                        && !succs[bi].contains(&to)
                    {
                        succs[bi].push(to);
                        preds[to].push(bi);
                    }
                    // A call that crosses a runtime transition (`tcir_call`, which polls
                    // `ctx.attention`) or enters a cycle-cut target already covers this block.
                    let covered_call = match b.ops.get(c.exit.pc as usize) {
                        Some(Op::Const(t)) => {
                            let lowered = by_pc.is_some_and(|m| m.contains_key(t));
                            !lowered || cuts.contains(t)
                        }
                        _ => {
                            // Indirect call: on x86_64/arm64 unpredicted sites route through
                            // `@tr_via`, which can invoke cached non-cut primary IR bodies
                            // directly without entering `tcir_call`. Verified IAT sites route
                            // through `@tr_via_iat` -> `@tcir_builtin`, which polls attention.
                            match predicted.and_then(|m| m.get(&c.exit.at)) {
                                Some(ts) => ts.iter().all(|t| cuts.contains(t)),
                                None => {
                                    !row.native_shared_entry()
                                        || iat_calls.is_some_and(|m| m.contains_key(&c.exit.at))
                                }
                            }
                        }
                    };
                    if covered_call {
                        block_has_runtime_or_cut_call[bi] = true;
                    }
                }
                _ => {}
            }
        }
    }
    if cut_entry && (!mid || !row.mid_apart) {
        polled.insert(start(r) as usize);
    }
    if mid {
        for &(pc, b) in &r.entries {
            if pc != r.pc && cuts.contains(&pc) {
                polled.insert(b as usize);
            }
        }
    }
    // DFS from entry blocks to find all intra-procedural backedges (u -> h), covering both
    // reducible and irreducible loops.
    let mut color = vec![0u8; n];
    let mut backedges: Vec<(usize, usize)> = Vec::new();
    let mut roots: Vec<usize> = vec![start(r) as usize];
    for &(_, b) in &r.entries {
        if !roots.contains(&(b as usize)) {
            roots.push(b as usize);
        }
    }
    for root in roots {
        if root >= n || color[root] != 0 {
            continue;
        }
        color[root] = 1;
        let mut stack = vec![(root, 0usize)];
        while let Some((u, idx)) = stack.last_mut() {
            let u = *u;
            if *idx < succs[u].len() {
                let v = succs[u][*idx];
                *idx += 1;
                match color[v] {
                    1 => backedges.push((u, v)),
                    0 => {
                        color[v] = 1;
                        stack.push((v, 0));
                    }
                    _ => {}
                }
            } else {
                color[u] = 2;
                stack.pop();
            }
        }
    }
    // Collect loop bodies and process inner (smaller) loops before outer loops so an outer loop
    // whose every trip crosses an inner loop's poll is elided.
    let mut loops: Vec<(usize, usize, usize, Vec<bool>)> = Vec::new();
    for (latch, head) in backedges {
        let mut from_head = vec![false; n];
        let mut q = vec![head];
        from_head[head] = true;
        while let Some(b) = q.pop() {
            for &s in &succs[b] {
                if !from_head[s] {
                    from_head[s] = true;
                    q.push(s);
                }
            }
        }
        let mut body = vec![false; n];
        body[head] = true;
        if !body[latch] && from_head[latch] {
            body[latch] = true;
            let mut rq = vec![latch];
            while let Some(b) = rq.pop() {
                for &p in &preds[b] {
                    if from_head[p] && !body[p] {
                        body[p] = true;
                        rq.push(p);
                    }
                }
            }
        }
        let size = body.iter().filter(|&&x| x).count();
        loops.push((size, latch, head, body));
    }
    loops.sort_by_key(|&(size, latch, head, _)| (size, head, latch));
    for (_, latch, head, body) in loops {
        if polled.contains(&head) {
            continue;
        }
        let mut has_call = false;
        let mut has_store = false;
        let mut has_exit = false;
        let mut invariant_load = false;
        let mut modified_params = 0u32;
        for (bi, &in_body) in body.iter().enumerate() {
            if !in_body {
                continue;
            }
            for op in &r.blocks[bi].ops {
                match op {
                    Op::Call(_) => has_call = true,
                    Op::Store { .. }
                    | Op::Store64(..)
                    | Op::Store128(..)
                    | Op::RepStr { .. }
                    | Op::Swap { .. }
                    | Op::Locked { .. }
                    | Op::CmpXchg { .. }
                    | Op::CmpXchg8 { .. }
                    | Op::MaskMov { .. } => has_store = true,
                    Op::Br(Target::Out(_)) | Op::BrIf(_, Target::Out(_)) => has_exit = true,
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        if !body[e.to as usize] {
                            has_exit = true;
                        } else {
                            for (k, &arg) in e.args.iter().enumerate().take(8) {
                                if !matches!(
                                    r.blocks[bi].ops.get(arg as usize),
                                    Some(Op::Param(p)) if *p as usize == k
                                ) {
                                    modified_params |= 1 << k;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !has_store {
            let is_inv = |ops: &[Op], v: V| -> bool {
                let mut cur = v;
                for _ in 0..4 {
                    match ops.get(cur as usize) {
                        Some(Op::Const(_)) => return true,
                        Some(Op::Param(k)) if (*k as usize) < 8 => {
                            return modified_params & (1 << *k) == 0;
                        }
                        Some(Op::Bin(Bin::Add | Bin::Sub, a, b)) => {
                            if matches!(ops.get(*b as usize), Some(Op::Const(_))) {
                                cur = *a;
                            } else if matches!(ops.get(*a as usize), Some(Op::Const(_))) {
                                cur = *b;
                            } else {
                                return false;
                            }
                        }
                        _ => return false,
                    }
                }
                false
            };
            for (bi, &in_body) in body.iter().enumerate() {
                if !in_body {
                    continue;
                }
                let ops = &r.blocks[bi].ops;
                if ops
                    .iter()
                    .any(|op| matches!(op, Op::Load { addr, .. } if is_inv(ops, *addr)))
                {
                    invariant_load = true;
                    break;
                }
            }
        }
        if has_call || !has_exit || (!has_store && invariant_load) {
            // Elide if every trip from `head` to `latch` inside `body` already crosses a
            // polled block, a runtime call (`tcir_call`), or a cycle-cut callee.
            let covered = |b: usize| polled.contains(&b) || block_has_runtime_or_cut_call[b];
            let mut seen = vec![false; n];
            let mut uncovered_trip = false;
            if !covered(head) {
                seen[head] = true;
                let mut wq = vec![head];
                while let Some(b) = wq.pop() {
                    if b == latch {
                        uncovered_trip = true;
                        break;
                    }
                    for &s in &succs[b] {
                        if body[s] && !seen[s] && !covered(s) {
                            seen[s] = true;
                            wq.push(s);
                        }
                    }
                }
            }
            if uncovered_trip {
                polled.insert(head);
            }
        }
    }
    polled
}

/// Which blocks can be reached from those in `from`.
pub(super) fn reachable(r: &Region, from: impl Iterator<Item = usize>) -> Vec<bool> {
    let mut live = vec![false; r.blocks.len()];
    let mut todo: Vec<usize> = from.collect();
    while let Some(b) = todo.pop() {
        if std::mem::replace(&mut live[b], true) {
            continue;
        }
        for op in &r.blocks[b].ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    todo.push(e.to as usize)
                }
                Op::Call(c) => todo.extend(c.cont.map(|b| b as usize)),
                _ => {}
            }
        }
    }
    live
}
