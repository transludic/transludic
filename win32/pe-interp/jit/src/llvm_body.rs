//! What a translated function's body does at its edges (deusex-web ticket 3023): how it calls,
//! how it leaves, and what it stores of the guest's state before either. Inside a body a guest
//! register is an SSA value; calls.rs has the form of a call on each target.
//!
//! Each of these has one place here:
//! - the return protocol (`come_back`): what a callee hands back and what the caller compares;
//! - the store of the guest's return address (`push_return`);
//! - a cold edge (`cold`, and the body it jumps to, `shared`);
//! - a runtime function that wants the registers in memory (`runtime`).
//!
//! A body leaves with one of three kinds. RET: to the address it popped. JUMP: its activation
//! is over and the program goes on at the address, in some caller's activation or in none's
//! (longjmp, an exception's handler). UNWIND: the call or jump to the address was refused (the
//! depth bound, a request for attention); every compiled caller passes it up as it is, and the
//! trampoline goes on there. Through a frame of Rust code it comes out as a JUMP, since
//! `Context::unwinding` has no kind: right too, the registers and the address are all there is.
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
use runtime::exit_kind::{DEPTH_OFF, EXIT_CHUNK, LEFT_OFF};
use std::collections::{BTreeMap, BTreeSet};

/// Facts shared by all modules. A continuation identifies the activation
/// by its ESP (or EBP) relative to the function's entry ESP.
#[derive(Default, Debug, PartialEq)]
pub struct BodyFacts {
    pub owners: BTreeMap<u32, BTreeMap<u32, (bool, i32)>>,
    pub fp: BTreeSet<u32>,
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
/// Every cold edge jumps to it (`shared`).
const COLD: &str = "tcir_cold";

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
    /// From a body: the name of the call's result.
    Body(String),
    /// From the runtime: the packed exit word.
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

    /// Out of the function with `regs`, the rest of the state already where it belongs.
    fn leave(&mut self, regs: &Regs, kind: u32, pc: &str) {
        let tag = self.fresh("out");
        let to = Leave { kind, pc };
        let fp = if kind == EXIT_RET
            && self.vmask & TC_X87 != 0
            && self.facts.is_some_and(|f| f.fp.contains(&self.r.pc))
        {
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
        };
        let text = self.row().ret(&tag, &call_args(regs, "0"), &to, &fp);
        self.body += &text;
    }

    /// Out of the function on a cold edge: a call came back somewhere else, with `kind` at `pc`
    /// (i32 operands). The kind is stored, and the shared body makes the word: an edge that
    /// only returned values would become selects on the hot path.
    fn cold(&mut self, regs: &Regs, kind: &str, pc: &str) {
        let p = format!("%{}", self.fresh("left"));
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr i8, ptr %st, i64 {LEFT_OFF}\n  store i32 {kind}, ptr {p}, align 4, !tbaa !9"
        );
        self.use_body(COLD);
        let tag = self.fresh("cold");
        let text = (self.row()).call(&tag, How::Jump, &format!("@{COLD}"), &call_args(regs, pc));
        self.body += &text;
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

    /// The program goes on at `pc`, outside this function. If ESP is above what it was at the
    /// function's entry the activation is over (a longjmp): up to the callers. Else it goes on
    /// in the target's body, which takes this one's place on the host stack. A loop of such
    /// jumps has no other test for attention than the one here.
    fn jump(&mut self, regs: &Regs, flags: &str, kind: u32, pc: &str, to: Option<u32>) {
        self.hand_flags(flags, self.flags_in(to));
        // Part of a function, or entered somewhere in its middle: %esp isn't the entry ESP.
        let any = self.mid && !self.row().mid_apart;
        if (!self.mid || any) && kind != EXIT_CHUNK && !self.r.split {
            let (up, on) = (self.fresh("up"), self.fresh("stay"));
            let t = format!("%{up}");
            let _ = writeln!(
                self.body,
                "  {t}d = sub i32 {}, %esp\n  {t}a = icmp sgt i32 {t}d, 0",
                regs[ESP]
            );
            let cond = if any {
                let _ = writeln!(
                    self.body,
                    "  {t}start = icmp eq i32 %pc_in, {}\n  {t}both = and i1 {t}start, {t}a",
                    self.r.pc
                );
                "both"
            } else {
                "a"
            };
            let _ = writeln!(
                self.body,
                "  br i1 {t}{cond}, label %{up}, label %{on}, !prof !19"
            );
            self.label(up);
            self.leave(regs, EXIT_JUMP, pc);
            self.label(on);
        }
        let Some(name) = to.and_then(|to| self.body_of(to)) else {
            // The runtime's wrappers have the depth check, so such jumps nest only so far.
            let (regs, w) = self.runtime(regs, "i64", "tcir_jump", &[pc]);
            return self.leave_with(&regs, &w);
        };
        let (stop, on) = (self.fresh("stop"), self.fresh("on"));
        let limit = self.limit();
        let _ = writeln!(
            self.body,
            "  %{stop}c = icmp eq i32 {limit}, 0\n  br i1 %{stop}c, label %{stop}, label %{on}, !prof !19"
        );
        self.label(stop);
        self.leave(regs, EXIT_UNWIND, pc);
        self.label(on);
        self.use_body(&name);
        let tag = self.fresh("on");
        let text = (self.row()).call(&tag, How::Jump, &format!("@{name}"), &call_args(regs, pc));
        self.body += &text;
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
                self.leave(&regs, EXIT_RET, &pc);
            }
            EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK => self.jump(&regs, &flags, x.kind, &pc, to),
            kind => {
                self.store_state(S_FLAGS, &flags);
                // The interpreter's step in place, or its report and panic; a gap's run.
                let kind = kind.to_string();
                let (regs, w) = self.runtime(&regs, "i64", "tcir_leave", &[&pc, &kind]);
                self.leave_with(&regs, &w);
            }
        }
    }

    /// Out after a divide error whose handler goes on elsewhere, at `pc`: the state is as the
    /// handler left it.
    pub(super) fn leave_at(&mut self, pc: &str) {
        let regs = self.load_regs();
        let w = self.ask("i64", "tcir_left", &[pc]);
        self.leave_with(&regs, &w);
    }

    /// On at the block at `pc`, where a plan of this body doesn't hold, in the body that takes
    /// the function's other entries. `args` are the block's parameters.
    pub(super) fn enter_mid(&mut self, args: &[String], pc: u32) {
        debug_assert_eq!(self.vmask, 0);
        let regs: Regs = std::array::from_fn(|k| args[k].clone());
        self.store_state(S_FLAGS, &args[FLAGS]);
        let tag = self.fresh("mid");
        let name = other_entries(self.row(), self.r.pc);
        self.use_body(&name);
        let callee = format!("@{name}");
        let pc = (pc as i32).to_string();
        let text = (self.row()).call(&tag, How::Jump, &callee, &call_args(&regs, &pc));
        self.body += &text;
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

    /// The return protocol. A callee hands back the address it popped, and at `next` the caller
    /// goes on, under the label this leaves current. Any other word leaves on the cold edge,
    /// but for a JUMP to `next`: a return that didn't use `ret` (`pop ecx; jmp ecx`), or a
    /// longjmp to an outer activation of this same call.
    fn come_back(&mut self, regs: &Regs, back: &Back, next: u32, carried: Carried) {
        let (go, cold, out) = (self.fresh("ret"), self.fresh("cold"), self.fresh("out"));
        let row = self.row();
        let here = match back {
            Back::Body(tag) => {
                self.body += &row.returned(tag, next);
                format!("%{tag}here")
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
        let left = match back {
            Back::Body(tag) => {
                self.body += &row.left(tag);
                format!("%{tag}")
            }
            Back::Runtime(w) => {
                let _ = writeln!(
                    self.body,
                    "  {w}k = lshr i64 {w}, 32\n  {w}kind = trunc i64 {w}k to i32\n  {w}pc = trunc i64 {w} to i32"
                );
                w.clone()
            }
        };
        // C4 must add the ESP test here (ticket 3044). A JUMP to `next` goes on in whichever
        // activation of this function takes it, the right one or one below it: the same thing,
        // while a body's host frame holds nothing of the guest's. Once a frame has guest values
        // of its own, only the activation whose return address was stored just below the new
        // ESP may take it.
        let _ = writeln!(
            self.body,
            "  %{out}j = icmp eq i32 {left}kind, {EXIT_JUMP}\n  %{out}n = icmp eq i32 {left}pc, {}\n  %{out}h = and i1 %{out}j, %{out}n\n  br i1 %{out}h, label %{go}, label %{out}, !prof !19",
            next as i32
        );
        self.label(out);
        let tag = self.fresh("po");
        self.carry_rest(carried, &tag);
        let pc = self.r.pc;
        if self.facts.is_some_and(|f| f.owner(pc)) {
            let name = other_entries(row, pc);
            let _ = writeln!(
                self.body,
                "  %{tag}jump = icmp ne i32 {left}kind, {EXIT_UNWIND}
  br i1 %{tag}jump, label %{tag}check, label %{tag}pass
{tag}check:
  %{tag}entry = call i64 @frame_{pc:x}(i32 {left}pc, i32 {}, i32 {})
  %{tag}same = icmp eq i64 %{tag}entry, %activation
  %{tag}known = icmp ne i64 %{tag}entry, -1
  %{tag}ok = and i1 %{tag}same, %{tag}known
  br i1 %{tag}ok, label %{tag}resume, label %{tag}pass
{tag}resume:",
                regs[ESP], regs[7]
            );
            self.body += &row.call(
                &tag,
                How::Jump,
                &format!("@{name}"),
                &call_args(regs, &format!("{left}pc")),
            );
            self.label(format!("{tag}pass"));
        }
        self.cold(regs, &format!("{left}kind"), &format!("{left}pc"));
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
    /// (`Links::predicted`), each with its pc; a target without a body here is left out.
    fn predicted_bodies(&self, c: &Call) -> Vec<(u32, String)> {
        let Some(pcs) = self.predicted.and_then(|m| m.get(&c.exit.at)) else {
            return vec![];
        };
        (pcs.iter())
            .filter(|&&pc| self.owner(pc) == Some(pc))
            .filter_map(|&pc| Some((pc, self.body_of(pc)?)))
            .collect()
    }

    /// A call through a pointer with predicted targets: the target is compared with each, and
    /// one of them is called directly, the registers in host registers, as a direct call is.
    /// Any other target goes through the runtime (`call_runtime`). All come back with a word.
    fn call_predicted(
        &mut self,
        me: &str,
        regs: &Regs,
        t: &str,
        bodies: &[(u32, String)],
        carried: Carried,
    ) -> (Regs, Back) {
        let tag = &me[1..];
        let (run, full) = self.depth_guard(me);
        // Refused: the trampoline makes the call, with the return address on the stack.
        self.label(full);
        self.carry_rest(carried, &format!("{tag}fo"));
        self.leave(regs, EXIT_UNWIND, t);
        self.label(run);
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
            // Only a body counts: the runtime counts what it enters itself.
            self.count_call(1);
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
            self.count_on(&res.st, -1);
            self.body += &row.word(&call);
            incoming.push((res.regs, format!("%{call}w64"), self.cur.clone()));
            let _ = writeln!(self.body, "  br label %{join}");
        }
        self.label(miss);
        let (back, word) = self.call_runtime(regs, None, t);
        incoming.push((back, word, self.cur.clone()));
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
        (regs, Back::Runtime(word))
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
            let (run, full) = self.depth_guard(me);
            // Refused: the trampoline makes the call, with the return address on the stack.
            self.label(full);
            self.carry_rest(carried, &format!("{tag}fo"));
            self.leave(&regs, EXIT_UNWIND, &(t as i32).to_string());
            self.label(run);
            if leaf.is_none() {
                self.use_body(name);
                self.count_call(1);
            }
            let back = self.call_body(name, &regs, t);
            if leaf.is_none() {
                self.count_call(-1);
            }
            back
        } else if !predicted.is_empty() {
            let t = self.val(c.exit.pc);
            self.call_predicted(me, &regs, &t, &predicted, carried)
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
}

/// The body every cold edge jumps to: out with the kind the edge stored and the pc it passed. A
/// return that no call took becomes a jump, so that no caller further up takes the word for a
/// return of its own callee. Each module that needs it has it, and the linker keeps one.
fn shared(row: &Row) -> String {
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    let mut s = format!("${COLD} = comdat any\n");
    s += &row.define_as(COLD, "linkonce_odr hidden ", " noinline comdat");
    let _ = writeln!(
        s,
        "  %left = getelementptr i8, ptr %st, i64 {LEFT_OFF}
  %kind = load i32, ptr %left, align 4
  %ret = icmp eq i32 %kind, {EXIT_RET}
  %up = select i1 %ret, i32 {EXIT_JUMP}, i32 %kind
  %hi = zext i32 %up to i64
  %hi32 = shl i64 %hi, 32
  %lo = zext i32 %pc_in to i64
  %w = or i64 %hi32, %lo"
    );
    s + &row.ret_word("o", &call_args(&regs, "0"), "%w", "poison") + "}\n"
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
/// (`mid`), and whether the first takes any entry (`any`).
pub(super) fn wrapper(row: &Row, pc: u32, mid: bool, any: bool) -> String {
    let mut s = format!("define i64 @t_{pc:x}(ptr %st, ptr %mem, i32 %pc_in) {{\nentry:\n");
    for (k, r) in REGS.iter().enumerate() {
        let off = param_off(k as u32);
        let _ = writeln!(
            s,
            "  %{r}_p = getelementptr inbounds i8, ptr %st, i64 {off}\n  %{r} = load i32, ptr %{r}_p, align 4, !tbaa !2"
        );
    }
    let regs: Regs = REGS.map(|r| format!("%{r}"));
    let run = |tag: &str, name: String| {
        let mut s = row.call(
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
        // A jump that no caller took goes on at the trampoline.
        s + &row.word(tag)
            + &format!(
                "  %{tag}w32 = lshr i64 %{tag}w64, 32
  %{tag}jump = icmp eq i64 %{tag}w32, {EXIT_JUMP}
  %{tag}bare = and i64 %{tag}w64, 4294967295
  %{tag}up = or i64 %{tag}bare, {}
  %{tag}ret = select i1 %{tag}jump, i64 %{tag}up, i64 %{tag}w64
  ret i64 %{tag}ret\n",
                u64::from(EXIT_UNWIND) << 32
            )
    };
    if any {
        return s + &run("a", symbol(pc)) + "}\n\n";
    }
    let _ = write!(
        s,
        "  %start = icmp eq i32 %pc_in, {}\n  br i1 %start, label %first, label %middle, !prof !5\nfirst:\n",
        pc as i32
    );
    s += &run("a", symbol(pc));
    s += "middle:\n";
    s += &if mid {
        run("m", mid_symbol(pc))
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
        *out += &wrapper(row, r.pc, false, true);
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
    if row.arch != "x86_64" {
        *out += &wrapper(row, r.pc, mid, false);
    }
}

/// One shared C-to-body entry adapter `@tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr %body)`,
/// replacing per-function `t_X` wrappers on x86-64. `weak_odr` + `comdat any` keeps one copy per
/// linked binary while surviving opt DCE when called only from Rust.
pub(super) fn shared_enter(row: &Row) -> String {
    let mut s = String::from(
        "$tcir_enter = comdat any\n\
         define weak_odr i64 @tcir_enter(ptr %st, ptr %mem, i32 %pc_in, ptr %body) comdat {\n\
         entry:\n",
    );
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

/// The declarations a module of bodies needs: not of what it has itself.
pub(super) fn declarations(row: &Row, text: &mut String, decls: &mut Vec<String>) {
    let name = |line: &str| Some(line.split_once('@')?.1.split_once('(')?.0.to_string());
    let have: std::collections::HashSet<String> = (text.lines())
        .filter(|l| l.starts_with("define "))
        .filter_map(name)
        .collect();
    // The wrapper also reports unknown entries when there is no middle body.
    for d in [
        "declare i64 @tcir_leave(ptr, i32, i32)",
        "declare i64 @tcir_call(ptr, i32)",
        "declare i64 @tcir_jump(ptr, i32)",
        "declare i64 @tcir_left(ptr, i32)",
    ] {
        if name(d).is_some_and(|n| text.contains(&format!("@{n}("))) {
            decls.push(d.into());
        }
    }
    let cold = decls.iter().any(|d| name(d).as_deref() == Some(COLD));
    decls.retain(|d| name(d).is_none_or(|n| n != COLD && !have.contains(&n)));
    if cold {
        *text += &shared(row);
    }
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
