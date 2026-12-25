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
use runtime::exit_kind::{ATTN_OFF, DEPTH_OFF, EXIT_CHUNK, EXIT_TERMINATE};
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
    /// Function entries that cut direct call / tail-jump / predicted-call cycles
    /// (`compute_cycle_cuts`). `None`: compute on demand from `by_pc` / the region itself.
    pub poll_entries: Option<BTreeSet<u32>>,
}

impl BodyFacts {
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
/// (`Row::mid_apart`), at another of its entries; a copy of a leaf inside its caller's module
/// has a name of its own.
pub(super) fn symbol(pc: u32) -> String {
    format!("tr_{pc:x}")
}
pub(super) fn mid_symbol(pc: u32) -> String {
    format!("tm_{pc:x}")
}
pub(super) fn leaf_symbol(pc: u32) -> String {
    format!("tl_{pc:x}")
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

impl Lx<'_> {
    pub(super) fn row(&self) -> &'static Row {
        self.row.expect("a tc function has a target")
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
            Some(symbol(owner))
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
        let whole = self.by_pc.and_then(|m| m.get(&pc)).filter(|r| !r.split);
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

    /// Whether this function is proved to pop its entry return address at every `EXIT_RET` and
    /// keep `[entry_esp, entry_esp+4)` intact (and have every tail jump at `entry_esp`).
    fn returns_normal(&self) -> bool {
        if self.r.split || self.r.dos {
            return false;
        }
        if let Some(set) = self.facts.and_then(|f| f.normal_ret.as_ref()) {
            return set.contains(&self.r.pc);
        }
        if let Some(by_pc) = self.by_pc {
            prove_normal_returns(by_pc.values().copied()).contains(&self.r.pc)
        } else {
            prove_normal_returns(std::iter::once(self.r)).contains(&self.r.pc)
        }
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

    /// Out of the function on a normal return: word 0.
    fn leave_normal(&mut self, regs: &Regs) {
        let tag = self.fresh("out");
        let fp = self.load_ret_fp(&tag);
        let text = self.row().ret_normal(&tag, &call_args(regs, "0"), &fp);
        self.body += &text;
    }

    /// Out of the function on a `ret` that was not proved to pop `[entry_esp]`: compare the
    /// popped address with `%entry_ret`, returning 0 on match, `EXIT_JUMP | 0` if a wild return
    /// popped 0, and `EXIT_RET | pc` on any other mismatch (which a compiled caller's `come_back`
    /// promotes to `EXIT_JUMP | pc`, while `t_X` preserves `EXIT_RET` for standalone runs).
    /// On wasm's shared body, a middle entry still returns `EXIT_RET | pc`.
    fn leave_checked_ret(&mut self, regs: &Regs, pc: &str) {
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
        let word = if self.mid && !self.row().mid_apart {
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
    fn leave_with_state(&mut self, regs: &Regs, st: &str, mem: &str, word: &str) {
        let tag = self.fresh("out");
        let args = Args {
            regs: regs.each_ref().map(String::as_str),
            st,
            mem,
            pc: "0",
        };
        let text = self.row().ret_word(&tag, &args, word, "poison");
        self.body += &text;
    }

    /// Out of a primary body with a packed word from the runtime or a middle/split body: an
    /// `EXIT_RET` matching `expected` (an i32 operand, usually `%entry_ret`) becomes 0, and a
    /// mismatching 0 becomes `EXIT_JUMP | 0`. On wasm's shared body, a middle entry leaves the
    /// word as-is.
    fn leave_normalized_state(
        &mut self,
        regs: &Regs,
        st: &str,
        mem: &str,
        word: &str,
        expected: &str,
    ) {
        if self.r.split || (self.mid && self.row().mid_apart) {
            return self.leave_with_state(regs, st, mem, word);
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
        let out = if self.mid && !self.row().mid_apart {
            let _ = writeln!(
                self.body,
                "  %{tag}mw = select i1 %at_start, i64 %{tag}w, i64 {word}"
            );
            format!("%{tag}mw")
        } else {
            format!("%{tag}w")
        };
        self.leave_with_state(regs, st, mem, &out);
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
        let row = self.row();
        let text = row.call(&tag, How::Call, &format!("@{name}"), &call_args(regs, pc));
        self.body += &text;
        let (text, res) = row.results(&tag, "%st", "%mem");
        self.body += &text;
        self.body += &row.word(&tag);
        (res.regs, res.st, res.mem, format!("%{tag}w64"))
    }

    /// Tail-jump to `name`, stopping with `EXIT_UNWIND` if attention was requested on checked rows.
    fn tail_body(&mut self, regs: &Regs, name: &str, pc: &str) {
        if self.row().depth_checked {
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
        self.use_body(name);
        let tag = self.fresh("on");
        let text = (self.row()).call(&tag, How::Jump, &format!("@{name}"), &call_args(regs, pc));
        self.body += &text;
    }

    /// From a middle body or split chunk, jump to a non-split primary body `name`: translate
    /// its normal return word `0` back into `EXIT_RET | [regs[ESP]]`.
    fn call_tail_as_ret(&mut self, regs: &Regs, name: &str, pc: &str) {
        if self.row().depth_checked {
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
        let tag = self.fresh("tret");
        let _ = writeln!(
            self.body,
            "  %{tag}z = zext i32 {} to i64\n  %{tag}p = getelementptr i8, ptr %mem, i64 %{tag}z\n  %{tag}r = load i32, ptr %{tag}p, align 1, !tbaa !4\n  %{tag}r64 = zext i32 %{tag}r to i64",
            regs[ESP]
        );
        let (res_regs, res_st, res_mem, w) = self.call_body_dyn(name, regs, pc);
        let _ = writeln!(
            self.body,
            "  %{tag}norm = icmp eq i64 {w}, 0\n  %{tag}w = select i1 %{tag}norm, i64 %{tag}r64, i64 {w}"
        );
        self.leave_with_state(&res_regs, &res_st, &res_mem, &format!("%{tag}w"));
    }

    /// The program goes on at `pc`, outside this function. A tail jump to a lowered primary
    /// body runs in this host frame once its top-of-stack return address matches `%entry_ret`
    /// (proved statically when `returns_normal` holds). Otherwise, if ESP is above what it was
    /// at the function's entry the activation is over: a return by another way than `ret`
    /// (`pop ecx; jmp ecx`), or a longjmp, which goes up to the callers. Else it goes on in the
    /// target's body or through `tcir_jump`.
    fn jump(&mut self, regs: &Regs, flags: &str, kind: u32, pc: &str, to: Option<u32>) {
        let row = self.row();
        // Split chunk or separate middle body: %esp isn't the function's entry ESP.
        if kind == EXIT_CHUNK || self.r.split || (self.mid && row.mid_apart) {
            self.hand_flags(flags, self.flags_in(to));
            if kind != EXIT_CHUNK
                && let Some((_, name)) = self.primary_target(to)
            {
                return self.call_tail_as_ret(regs, &name, pc);
            }
            let Some(name) = to.and_then(|to| self.body_of(to)) else {
                let (regs, w) = self.runtime(regs, "i64", "tcir_jump", &[pc]);
                return self.leave_with(&regs, &w);
            };
            return self.tail_body(regs, &name, pc);
        }
        let any = self.mid && !row.mid_apart;
        let has_mid = any && self.r.entries.iter().any(|e| e.0 != self.r.pc);
        // Tail jump to a non-split primary body.
        if let Some((_, name)) = self.primary_target(to) {
            if has_mid {
                let (js, jm) = (self.fresh("js"), self.fresh("jm"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{js}, label %{jm}");
                self.label(jm);
                self.hand_flags(flags, self.flags_in(to));
                self.call_tail_as_ret(regs, &name, pc);
                self.label(js);
            }
            if !self.returns_normal() {
                let (on, away) = (self.fresh("tail"), self.fresh("away"));
                let t = format!("%{on}");
                let _ = writeln!(
                    self.body,
                    "  {t}z = zext i32 {} to i64\n  {t}p = getelementptr i8, ptr %mem, i64 {t}z\n  {t}w = load i32, ptr {t}p, align 1, !tbaa !4\n  {t}ok = icmp eq i32 {t}w, %entry_ret\n  br i1 {t}ok, label %{on}, label %{away}, !prof !5",
                    regs[ESP]
                );
                self.label(away);
                self.leave(regs, EXIT_JUMP, pc);
                self.label(on);
            }
            self.hand_flags(flags, self.flags_in(to));
            return self.tail_body(regs, &name, pc);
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
            if self.returns_flags {
                self.store_state(S_FLAGS, flags);
            }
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
        self.leave(regs, EXIT_JUMP, pc);
        self.label(on);
        self.hand_flags(flags, self.flags_in(to));
        let Some(name) = to.and_then(|to| self.body_of(to)) else {
            // The runtime's wrappers have the depth check, so such jumps nest only so far.
            let (regs, w) = self.runtime(regs, "i64", "tcir_jump", &[pc]);
            return self.leave_normalized(&regs, &w);
        };
        // Middle entry or split chunk with ESP <= entry ESP.
        if self.row().depth_checked {
            let (stop, go) = (self.fresh("stop"), self.fresh("on"));
            let limit = self.limit();
            let _ = writeln!(
                self.body,
                "  %{stop}c = icmp eq i32 {limit}, 0\n  br i1 %{stop}c, label %{stop}, label %{go}, !prof !19"
            );
            self.label(stop);
            self.leave(regs, EXIT_UNWIND, pc);
            self.label(go);
        }
        let (res_regs, res_st, res_mem, w) = self.call_body_dyn(&name, regs, pc);
        self.leave_normalized_state(&res_regs, &res_st, &res_mem, &w, "%entry_ret");
    }

    /// Op::Br or Op::BrIf out of the function.
    pub(super) fn exit_body(&mut self, x: &Exit) {
        let regs = self.regs(&x.state);
        let (pc, flags) = (self.val(x.pc), self.val(x.state[FLAGS]));
        let tag = self.fresh("vo");
        self.park(&tag);
        let to = self.constant(x.pc);
        match x.kind {
            // The portable IR represents a transfer to a sibling as a
            // constant RET. A real RET gets its pc from the guest stack.
            EXIT_RET if self.r.split && to.is_some() => {
                self.jump(&regs, &flags, EXIT_CHUNK, &pc, to)
            }
            EXIT_RET => {
                if self.returns_flags {
                    self.store_state(S_FLAGS, &flags);
                }
                if self.r.split || (self.mid && self.row().mid_apart) {
                    self.leave(&regs, EXIT_RET, &pc);
                } else if self.returns_normal() {
                    let has_mid = self.mid
                        && !self.row().mid_apart
                        && self.r.entries.iter().any(|e| e.0 != self.r.pc);
                    if has_mid {
                        let tag = self.fresh("out");
                        let fp = self.load_ret_fp(&tag);
                        let _ = writeln!(
                            self.body,
                            "  %{tag}z = zext i32 {pc} to i64\n  %{tag}w = select i1 %at_start, i64 0, i64 %{tag}z"
                        );
                        let text = self.row().ret_word(
                            &tag,
                            &call_args(&regs, "0"),
                            &format!("%{tag}w"),
                            &fp,
                        );
                        self.body += &text;
                    } else {
                        self.leave_normal(&regs);
                    }
                } else {
                    self.leave_checked_ret(&regs, &pc);
                }
            }
            EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK => self.jump(&regs, &flags, x.kind, &pc, to),
            kind => {
                self.store_state(S_FLAGS, &flags);
                // The interpreter's step in place, or its report and panic; a gap's run.
                let kind = kind.to_string();
                let (regs, w) = self.runtime(&regs, "i64", "tcir_leave", &[&pc, &kind]);
                self.leave_normalized(&regs, &w);
            }
        }
    }

    /// Out after a divide error whose handler goes on elsewhere, at `pc`: the state is as the
    /// handler left it.
    pub(super) fn leave_at(&mut self, pc: &str) {
        let regs = self.load_regs();
        let w = self.ask("i64", "tcir_left", &[pc]);
        self.leave_normalized(&regs, &w);
    }

    /// On at the block at `pc`, where a plan of this body doesn't hold, in the body that takes
    /// the function's other entries. `args` are the block's parameters.
    pub(super) fn enter_mid(&mut self, args: &[String], pc: u32) {
        debug_assert_eq!(self.vmask, 0);
        let regs: Regs = std::array::from_fn(|k| args[k].clone());
        self.store_state(S_FLAGS, &args[FLAGS]);
        let name = other_entries(self.row(), self.r.pc);
        let pc = (pc as i32).to_string();
        if self.r.split || (self.mid && self.row().mid_apart) {
            self.use_body(&name);
            let tag = self.fresh("mid");
            let text =
                (self.row()).call(&tag, How::Jump, &format!("@{name}"), &call_args(&regs, &pc));
            self.body += &text;
            return;
        }
        // When the function is proved normal_ret, `[%esp]` is still the untouched entry return
        // address: load it here on the cold bailout path rather than on the hot entry path.
        let expected = if self.returns_normal() {
            let mtag = self.fresh("mer");
            let _ = writeln!(
                self.body,
                "  %{mtag}z = zext i32 %esp to i64\n  %{mtag}p = getelementptr i8, ptr %mem, i64 %{mtag}z\n  %{mtag} = load i32, ptr %{mtag}p, align 1, !tbaa !4"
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
    fn push_return(&mut self, me: &str, esp: &str, next: u32) -> String {
        let _ = writeln!(
            self.body,
            "  {me}sp = sub i32 {esp}, 4\n  {me}spz = zext i32 {me}sp to i64\n  {me}spp = getelementptr i8, ptr %mem, i64 {me}spz\n  store i32 {}, ptr {me}spp, align 1, !tbaa !4",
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
        let text = row.call(&tag, How::Call, &format!("@{name}"), &call_args(regs, &pc));
        self.body += &text;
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
    fn come_back(&mut self, regs: &Regs, back: &Back, next: u32, carried: Carried) {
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
        let _ = writeln!(
            self.body,
            "  br i1 {here}, label %{go}, label %{cold}, !prof !5"
        );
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
        if self.facts.is_some_and(|f| f.owner(pc)) {
            let name = other_entries(row, pc);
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
            if self.mid && row.mid_apart {
                self.body += &row.call(
                    &tag,
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(regs, &format!("%{tag}pc")),
                );
            } else if self.mid && !row.mid_apart {
                let (rs, rm) = (self.fresh("res_s"), self.fresh("res_m"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{rs}, label %{rm}");
                self.label(rm);
                self.body += &row.call(
                    &format!("{tag}m"),
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(regs, &format!("%{tag}pc")),
                );
                self.label(rs);
                let (res_regs, res_st, res_mem, res_w) =
                    self.call_body_dyn(&name, regs, &format!("%{tag}pc"));
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, "%entry_ret");
            } else {
                let (res_regs, res_st, res_mem, res_w) =
                    self.call_body_dyn(&name, regs, &format!("%{tag}pc"));
                self.leave_normalized_state(&res_regs, &res_st, &res_mem, &res_w, "%entry_ret");
            }
            self.label(format!("{tag}pass"));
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
        let mut incoming: Vec<(Regs, String, String)> = Vec::new();
        let mut state = false;
        for ((pc, name), hit) in bodies.iter().zip(hits) {
            self.label(hit);
            self.use_body(name);
            // Only a body counts on depth-checked rows: the runtime counts what it enters itself.
            if checked {
                self.count_call(1);
            }
            let call = self.fresh("call");
            // A separate primary body always starts at its own address (`call_body`).
            let at = if row.mid_apart && *name == symbol(*pc) {
                "poison".to_string()
            } else {
                (*pc as i32).to_string()
            };
            let text = row.call(&call, How::Call, &format!("@{name}"), &call_args(regs, &at));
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
            if checked {
                self.count_on(&res.st, -1);
            }
            self.body += &row.word(&call);
            incoming.push((res.regs, format!("%{call}w64"), self.cur.clone()));
            let _ = writeln!(self.body, "  br label %{join}");
        }
        self.label(miss);
        let (back, word) = self.call_runtime(regs, None, t);
        let mtag = self.fresh("missw");
        const { assert!(EXIT_RET | EXIT_JUMP == EXIT_JUMP && EXIT_UNWIND & EXIT_JUMP != 0) };
        let _ = writeln!(
            self.body,
            "  %{mtag}h = icmp eq i64 {word}, {next}\n  %{mtag}u = or i64 {word}, {}\n  %{mtag} = select i1 %{mtag}h, i64 0, i64 %{mtag}u",
            u64::from(EXIT_JUMP) << 32
        );
        incoming.push((back, format!("%{mtag}"), self.cur.clone()));
        let _ = writeln!(self.body, "  br label %{join}");
        self.label(join.clone());
        let regs: Regs = std::array::from_fn(|k| {
            let arms: Vec<String> = (incoming.iter())
                .map(|(r, _, from)| format!("[ {}, %{from} ]", r[k]))
                .collect();
            let v = format!("%{join}r{k}");
            let _ = writeln!(self.body, "  {v} = phi i32 {}", arms.join(", "));
            v
        });
        let arms: Vec<String> = (incoming.iter())
            .map(|(_, w, from)| format!("[ {w}, %{from} ]"))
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
        let mut regs = self.regs(&c.exit.state);
        regs[ESP] = self.push_return(me, &regs[ESP], next);
        let leaf = target.and_then(|t| self.leaves.iter().find(|l| l.pc == t).copied());
        let carried = self.carried(leaf);
        let tag = &me[1..];
        self.carry_out(carried, &format!("{tag}vo"));
        let body = match (leaf, target) {
            (Some(l), _) => Some(leaf_symbol(l.pc)),
            (None, Some(t)) => self.body_of(t),
            (None, None) => None,
        };
        // Through a pointer, into Windows or into Rust mode the flags are undefined; without
        // the facts, anything may read them.
        let flags_go = match (target, &body) {
            (Some(t), Some(_)) => self.flags_in(Some(t)),
            _ => self.reads_flags.is_none(),
        };
        let flags = self.val(c.exit.state[FLAGS]);
        self.hand_flags(&flags, flags_go);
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
                self.carry_rest(carried, &format!("{tag}fo"));
                self.leave(&regs, EXIT_UNWIND, &(t as i32).to_string());
                self.label(run);
            }
            if leaf.is_none() {
                self.use_body(name);
                if checked {
                    self.count_call(1);
                }
            }
            let (res_regs, back) = self.call_body(name, &regs, t);
            if leaf.is_none() && checked {
                self.count_call(-1);
            }
            let normal_callee = leaf.is_some() || self.primary_target(Some(t)).is_some();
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
        } else {
            let t = self.val(c.exit.pc);
            let (regs, word) = self.call_runtime(&regs, target, &t);
            (regs, Back::Runtime(word))
        };
        self.come_back(&regs, &back, next, carried);
        // The flags of a return a caller reads: the callee stored them.
        let returned = match self.flag_returns {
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
                self.carry_back(carried, &format!("{tag}vi"), to);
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
                self.edge(to, regs.into_iter().chain([flags]).collect());
            }
            None => {
                self.carry_rest(carried, &format!("{tag}no"));
                let pc = (next as i32).to_string();
                self.jump(&regs, &flags, c.after, &pc, Some(next));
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
        self.spill_fpu(&format!("{tag}fo"));
        let vec_lanes = self.vec.map(|flow| flow.block_start_lanes(bi));
        if let Some((spill, _)) = vec_lanes {
            self.vec_copy_lanes(spill, false);
        }
        let row = self.row();
        let ctag = self.fresh("ac");
        self.body += &row.call(
            &ctag,
            How::Call,
            "@tcir_attn_slow",
            &call_args(&in_regs, &(pc as i32).to_string()),
        );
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
            let name = other_entries(row, fpc);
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
            if self.mid && row.mid_apart {
                self.body += &row.call(
                    &tag,
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(&out_regs, &format!("%{tag}pc")),
                );
            } else if self.mid && !row.mid_apart {
                let (rs, rm) = (self.fresh("res_s"), self.fresh("res_m"));
                let _ = writeln!(self.body, "  br i1 %at_start, label %{rs}, label %{rm}");
                self.label(rm);
                self.body += &row.call(
                    &format!("{tag}m"),
                    How::Jump,
                    &format!("@{name}"),
                    &call_args(&out_regs, &format!("%{tag}pc")),
                );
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
        let out_flags = self.load_state(S_FLAGS);
        if let Some(d) = self.depth {
            exchange(&mut self.body, d, true, &format!("{tag}fi"));
        }
        if let Some((_, reload)) = vec_lanes {
            self.vec_copy_lanes(reload, true);
        }
        let _ = writeln!(self.body, "  br label %{go}");
        self.label(go);
        for k in 0..8 {
            let _ = writeln!(
                self.body,
                "  %b{bi}_p{k} = phi i32 [ %b{bi}_pin{k}, %b{bi} ], [ {}, %{cont} ]",
                out_regs[k]
            );
        }
        let _ = writeln!(
            self.body,
            "  %b{bi}_p{FLAGS} = phi i32 [ %b{bi}_pin{FLAGS}, %b{bi} ], [ {out_flags}, %{cont} ]"
        );
    }
}

/// Prepend `%at_start` and `%entry_ret` to `entry` when any block references them.
pub(super) fn prepend_entry_ret(
    row: Option<&Row>,
    pc: u32,
    entry: &mut String,
    blocks: &[&mut String],
) {
    if row.is_none() {
        return;
    }
    let mut head = String::new();
    if blocks.iter().any(|b| b.contains("%at_start")) {
        let _ = writeln!(head, "  %at_start = icmp eq i32 %pc_in, {}", pc as i32);
    }
    if blocks.iter().any(|b| b.contains("%entry_ret")) {
        head += "  %er_z = zext i32 %esp to i64\n  %er_p = getelementptr i8, ptr %mem, i64 %er_z\n  %entry_ret = load i32, ptr %er_p, align 1, !tbaa !4\n";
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
pub(super) fn wrapper(row: &Row, pc: u32, mid: bool, any: bool, split: bool) -> String {
    let mut s = format!("define i64 @t_{pc:x}(ptr %st, ptr %mem, i32 %pc_in) {{\nentry:\n");
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r} = load i32, ptr %{r}_p, align 4, !tbaa !2"
        );
    }
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    let run = |tag: &str, name: String, expect_zero: bool| {
        let mut s = String::new();
        if expect_zero {
            let _ = writeln!(
                s,
                "  %{tag}ez = zext i32 %esp to i64\n  %{tag}ep = getelementptr i8, ptr %mem, i64 %{tag}ez\n  %{tag}er = load i32, ptr %{tag}ep, align 1, !tbaa !4\n  %{tag}er64 = zext i32 %{tag}er to i64"
            );
        }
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
    if any {
        return s + &run("a", symbol(pc), !split) + "}\n\n";
    }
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
}

/// The block a function starts at.
pub(super) fn start(r: &Region) -> B {
    let at = r.entries.iter().find(|e| e.0 == r.pc);
    at.map_or(0, |e| e.1)
}

/// The bodies of `r` in a module of its own, with the wrapper Rust calls; of a leaf (`leaves`)
/// only its copy for the module's function.
pub(super) fn emit_bodies(
    out: &mut String,
    r: &Region,
    resolve: &dyn Fn(u32) -> Option<String>,
    decls: &mut Vec<String>,
    native_sse: bool,
    leaves: &[&Region],
    links: Links<'_>,
) {
    let Some(row) = links.row else { return };
    if let Some(f) = links.facts.filter(|f| f.owner(r.pc)) {
        f.frame(out, r.pc);
    }
    if !row.mid_apart && !leaves.iter().any(|l| l.pc == r.pc) {
        let links = Links {
            mid_start: true,
            ..links
        };
        emit_with(
            out,
            r,
            Some(resolve),
            decls,
            EntryMode::OtherEntry,
            native_sse,
            leaves,
            links,
        );
        *out += &wrapper(row, r.pc, false, true, r.split);
        return;
    }
    let plan = (vec_mask(r) & TC_X87 == 0)
        .then(|| primary_entry(r, leaves))
        .flatten();
    let mode = plan.map_or(EntryMode::Normal, EntryMode::Primary);
    let mut first = String::new();
    let tc = Some(resolve);
    emit_with(&mut first, r, tc, decls, mode, native_sse, leaves, links);
    let resumes = first.contains(&format!("@{}(", mid_symbol(r.pc)));
    *out += &first;
    if leaves.iter().any(|l| l.pc == r.pc) {
        return;
    }
    let kept = |pc: &u32| (links.narrow).is_none_or(|n| n.pc != r.pc || n.enter.contains(pc));
    let mid = resumes || r.entries.iter().any(|e| e.0 != r.pc && kept(&e.0));
    if mid {
        let links = Links {
            mid_start: resumes,
            ..links
        };
        let mode = EntryMode::OtherEntry;
        emit_with(out, r, tc, decls, mode, native_sse, leaves, links);
    }
    *out += &wrapper(row, r.pc, mid, false, r.split);
}

/// The entries of a leaf at which its copies in its callers' modules go on in the leaf's own
/// (`enter_mid`). A module's text names those of its own bodies. One with a body per function
/// has none that gives up a plan, so they are read off a copy.
pub(super) fn copy_goes_on_at(
    r: &Region,
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
    links: Links<'_>,
) -> BTreeSet<u32> {
    if links.row.is_none_or(|row| row.mid_apart) || !leaf::inline_return(r) {
        return BTreeSet::new();
    }
    let mut copy = String::new();
    let mut decls = Vec::new();
    emit_bodies(&mut copy, r, resolve, &mut decls, native_sse, &[r], links);
    entries::named(&copy, &r.entries.iter().map(|e| e.0).collect())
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

/// The declarations a module of bodies needs: not of what it has itself.
pub(super) fn declarations(text: &str, decls: &mut Vec<String>) {
    let name = |line: &str| Some(line.split_once('@')?.1.split_once('(')?.0.to_string());
    let have: std::collections::HashSet<String> = (text.lines())
        .filter(|l| l.starts_with("define "))
        .filter_map(name)
        .collect();
    // The wrapper also reports unknown entries when there is no middle body.
    for d in [
        "declare i64 @tcir_attention(ptr, i32) cold",
        "declare i64 @tcir_leave(ptr, i32, i32)",
        "declare i64 @tcir_call(ptr, i32)",
        "declare i64 @tcir_jump(ptr, i32)",
        "declare i64 @tcir_left(ptr, i32)",
    ] {
        if name(d).is_some_and(|n| text.contains(&format!("@{n}("))) {
            decls.push(d.into());
        }
    }
    decls.retain(|d| name(d).is_none_or(|n| !have.contains(&n)));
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
        if r.split || r.dos || shared_funcs.contains(&r.pc) {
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
    row: &Row,
    leaf_copy: bool,
    mid: bool,
) -> BTreeSet<usize> {
    let mut polled = BTreeSet::new();
    if row.depth_checked || r.dos {
        return polled;
    }
    let (cut_entry, cuts) = if leaf_copy {
        (false, BTreeSet::new())
    } else if let Some(cuts) = facts.and_then(|f| f.poll_entries.as_ref()) {
        (cuts.contains(&r.pc), cuts.clone())
    } else if let Some(by_pc) = by_pc {
        let cuts = compute_cycle_cuts(by_pc.values().copied(), predicted);
        (cuts.contains(&r.pc), cuts)
    } else {
        let cuts = compute_cycle_cuts(std::iter::once(r), predicted);
        (cuts.contains(&r.pc), cuts)
    };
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
                            // Indirect call: covered if not predicted (always goes to `tcir_call`),
                            // or if every predicted target is itself in `cuts`.
                            predicted
                                .and_then(|m| m.get(&c.exit.at))
                                .is_none_or(|ts| ts.iter().all(|t| cuts.contains(t)))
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
