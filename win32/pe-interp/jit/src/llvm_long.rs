//! The LLVM back end of tc's 64-bit (long mode) pipeline (ticket 2853): ir_long functions
//! written out as one module's LLVM text, which the generated crate's build.rs compiles as it
//! does the 32-bit pipeline's (tc tcir_build.rs).
//!
//! THE CONVENTION, all of it in this file's `Emit::new`, `load_state`, `store_state`, `leave`
//! and `term` (the runtime's side is runtime/src/tcir_long.rs, tc's the wrapper it writes in
//! codegen/tcir_long.rs):
//! - a function is `i64 @t_<entry>(ptr %st, ptr %mem, i32 %entry)`, the 32-bit pipeline's
//!   signature (runtime::tcir::TFn): `st` is the address of the Context's `cpu`, `mem` the
//!   base of guest memory, `entry` the block to start at;
//! - its result is `pack(kind, pc)` with the exit kinds of ir.rs, which runtime::tcir::enter
//!   decodes;
//! - the general registers are 16 u64 at `st + @tcir_long_regs_off` in encoding order, with
//!   gs_base after them; the XMM registers 16 u128 at `st + @tcir_xmm_off`; the flags the u32
//!   at `st + ir::S_FLAGS`, with EFLAGS's bit numbers;
//! - it calls `i32 @tcc_<owner>(ptr %st, i32 %pc)` (a translated function),
//!   `i32 @tcir_dispatch(ptr %st, i32 %pc)` (any address) and the `tcir_long_*` entries; a
//!   128-bit argument goes by address, a 128-bit result through a first out pointer.
//!
//! Registers and flags are locals (allocas, which LLVM promotes), read from the state at
//! entry and after every call that may change them, written back before such a call and
//! before leaving. XMM registers and gs_base are read and written in the state.

use crate::ir;
use crate::ir_long::*;
use std::collections::BTreeSet;
use std::fmt::Write;

/// A function's result for leaving with `kind` at `pc`. (The one place the packing is
/// written in this pipeline: runtime::exit_kind::pack, once main has it.)
fn pack(kind: u32, pc: u32) -> u64 {
    (kind as u64) << 32 | pc as u64
}

fn label(l: Label) -> String {
    format!("b{:x}_{}", l.pc, l.part)
}

struct Emit<'a> {
    f: &'a Func,
    s: String,
    decls: &'a mut BTreeSet<String>,
    /// A number for each temporary and label the emitter makes itself.
    n: u32,
}

const GS_BASE: u32 = 16 * 8;

impl<'a> Emit<'a> {
    fn new(f: &'a Func, decls: &'a mut BTreeSet<String>) -> Self {
        Emit {
            f,
            s: String::new(),
            decls,
            n: 0,
        }
    }

    fn line(&mut self, l: impl AsRef<str>) {
        self.s.push_str("  ");
        self.s.push_str(l.as_ref());
        self.s.push('\n');
    }

    fn mark(&mut self, l: &str) {
        let _ = writeln!(self.s, "{l}:");
    }

    fn fresh(&mut self) -> u32 {
        self.n += 1;
        self.n
    }

    /// The registers and flags from the state into the locals.
    fn load_state(&mut self) {
        let k = self.fresh();
        for r in 0..16 {
            self.line(format!(
                "%l{k}_p{r} = getelementptr i8, ptr %regs, i64 {}",
                r * 8
            ));
            self.line(format!("%l{k}_r{r} = load i64, ptr %l{k}_p{r}, align 8"));
            self.line(format!("store i64 %l{k}_r{r}, ptr %r{r}"));
        }
        self.line(format!("%l{k}_w = load i32, ptr %flags, align 4"));
        for f in Flag::ALL {
            let b = f.bit();
            self.line(format!("%l{k}_s{b} = lshr i32 %l{k}_w, {b}"));
            self.line(format!("%l{k}_f{b} = trunc i32 %l{k}_s{b} to i1"));
            self.line(format!("store i1 %l{k}_f{b}, ptr %f{b}"));
        }
    }

    /// The locals into the state.
    fn store_state(&mut self) {
        let k = self.fresh();
        for r in 0..16 {
            self.line(format!("%s{k}_r{r} = load i64, ptr %r{r}"));
            self.line(format!(
                "%s{k}_p{r} = getelementptr i8, ptr %regs, i64 {}",
                r * 8
            ));
            self.line(format!("store i64 %s{k}_r{r}, ptr %s{k}_p{r}, align 8"));
        }
        let mut word = "0".to_string();
        for f in Flag::ALL {
            let b = f.bit();
            self.line(format!("%s{k}_f{b} = load i1, ptr %f{b}"));
            self.line(format!("%s{k}_z{b} = zext i1 %s{k}_f{b} to i32"));
            self.line(format!("%s{k}_h{b} = shl i32 %s{k}_z{b}, {b}"));
            self.line(format!("%s{k}_w{b} = or i32 %s{k}_h{b}, {word}"));
            word = format!("%s{k}_w{b}");
        }
        self.line(format!("store i32 {word}, ptr %flags, align 4"));
    }

    /// Leave with `kind` at a constant address.
    fn leave(&mut self, kind: u32, pc: u32) {
        self.store_state();
        self.line(format!("ret i64 {}", pack(kind, pc)));
    }

    /// Leave with `kind` at the address in the i32 `pc`. `stored`: the state is written back
    /// already.
    fn leave_at(&mut self, kind: u32, pc: &str, stored: bool) {
        if !stored {
            self.store_state();
        }
        let k = self.fresh();
        self.line(format!("%e{k}_z = zext i32 {pc} to i64"));
        self.line(format!("%e{k}_r = or i64 %e{k}_z, {}", pack(kind, 0)));
        self.line(format!("ret i64 %e{k}_r"));
    }

    /// A pointer into guest memory for the i64 address `a`: its low 32 bits from the base.
    /// Every guest access goes through here.
    fn mem_ptr(&mut self, a: &str) -> String {
        let k = self.fresh();
        self.line(format!("%m{k}_t = trunc i64 {a} to i32"));
        self.line(format!("%m{k}_z = zext i32 %m{k}_t to i64"));
        self.line(format!("%m{k}_p = getelementptr i8, ptr %mem, i64 %m{k}_z"));
        format!("%m{k}_p")
    }

    fn body(&mut self) {
        let f = self.f;
        let _ = writeln!(
            self.s,
            "define i64 @t_{:x}(ptr %st, ptr %mem, i32 %entry) {{",
            f.entry
        );
        self.mark("start");
        self.line("%regs_off = load i64, ptr @tcir_long_regs_off");
        self.line("%regs = getelementptr i8, ptr %st, i64 %regs_off");
        self.line("%xmm_off = load i64, ptr @tcir_xmm_off");
        self.line("%xmm = getelementptr i8, ptr %st, i64 %xmm_off");
        self.line(format!(
            "%flags = getelementptr i8, ptr %st, i64 {}",
            ir::S_FLAGS
        ));
        for r in 0..16 {
            self.line(format!("%r{r} = alloca i64"));
        }
        for fl in Flag::ALL {
            self.line(format!("%f{} = alloca i1", fl.bit()));
        }
        // Where 128-bit arguments and results of runtime calls go.
        for x in ["%x0", "%x1", "%xr"] {
            self.line(format!("{x} = alloca i128, align 16"));
        }
        // The spin checks' count of times round (Op::Spin), one for the function's loops.
        self.line("%spins = alloca i32");
        self.line("store i32 0, ptr %spins");
        self.load_state();
        let mut sw = "switch i32 %entry, label %noentry [".to_string();
        for b in f.blocks.iter().filter(|b| b.label.part == 0) {
            let _ = write!(sw, " i32 {}, label %{}", b.label.pc, label(b.label));
        }
        sw.push_str(" ]");
        self.line(sw);
        self.mark("noentry");
        self.leave_at(ir::EXIT_ENTRY, "%entry", true);
        for (bi, b) in f.blocks.iter().enumerate() {
            self.mark(&label(b.label));
            let mut tys: Vec<Option<Ty>> = Vec::with_capacity(b.ops.len());
            for (k, op) in b.ops.iter().enumerate() {
                self.op(bi, k, op, &tys);
                tys.push(op.ty(&tys));
            }
            self.term(bi, &b.term);
        }
        self.s.push_str("}\n");
    }

    fn op(&mut self, bi: usize, k: usize, op: &Op, tys: &[Option<Ty>]) {
        let v = |x: V| format!("%v{bi}_{x}");
        let ty = |x: V| tys[x as usize].expect("llvm_long: typed value").ll();
        let me = format!("%v{bi}_{k}");
        match op {
            // A value so that every use is a name: `add T 0, c`.
            Op::Const(t, c) => match t {
                Ty::I1 => self.line(format!("{me} = or i1 false, {}", *c != 0)),
                _ => self.line(format!("{me} = or {} 0, {c}", t.ll())),
            },
            Op::Reg(n) => self.line(format!("{me} = load i64, ptr %r{n}")),
            Op::SetReg(n, x) => self.line(format!("store i64 {}, ptr %r{n}", v(*x))),
            Op::Flag(f) => self.line(format!("{me} = load i1, ptr %f{}", f.bit())),
            Op::SetFlag(f, x) => self.line(format!("store i1 {}, ptr %f{}", v(*x), f.bit())),
            Op::Xmm(n) => {
                self.line(format!(
                    "{me}_p = getelementptr i8, ptr %xmm, i64 {}",
                    *n as u32 * 16
                ));
                self.line(format!("{me} = load i128, ptr {me}_p, align 1"));
            }
            Op::SetXmm(n, x) => {
                self.line(format!(
                    "{me}_p = getelementptr i8, ptr %xmm, i64 {}",
                    *n as u32 * 16
                ));
                self.line(format!("store i128 {}, ptr {me}_p, align 1", v(*x)));
            }
            Op::GsBase => {
                self.line(format!(
                    "{me}_p = getelementptr i8, ptr %regs, i64 {GS_BASE}"
                ));
                self.line(format!("{me} = load i64, ptr {me}_p, align 8"));
            }
            Op::Load(t, a) => {
                let p = self.mem_ptr(&v(*a));
                self.line(format!("{me} = load {}, ptr {p}, align 1", t.ll()));
            }
            Op::Store(a, x) => {
                let p = self.mem_ptr(&v(*a));
                self.line(format!("store {} {}, ptr {p}, align 1", ty(*x), v(*x)));
            }
            Op::Bin(o, a, b) => {
                let name = match o {
                    Bin::Add => "add",
                    Bin::Sub => "sub",
                    Bin::Mul => "mul",
                    Bin::And => "and",
                    Bin::Or => "or",
                    Bin::Xor => "xor",
                    Bin::Shl => "shl",
                    Bin::Lshr => "lshr",
                    Bin::Ashr => "ashr",
                    Bin::Udiv => "udiv",
                    Bin::Urem => "urem",
                    Bin::Sdiv => "sdiv",
                    Bin::Srem => "srem",
                    Bin::FAdd => "fadd",
                    Bin::FSub => "fsub",
                    Bin::FMul => "fmul",
                    Bin::FDiv => "fdiv",
                };
                self.line(format!("{me} = {name} {} {}, {}", ty(*a), v(*a), v(*b)));
            }
            Op::Cmp(cc, a, b) => {
                let (i, name) = match cc {
                    Cc::Eq => ("icmp", "eq"),
                    Cc::Ne => ("icmp", "ne"),
                    Cc::Ult => ("icmp", "ult"),
                    Cc::Ule => ("icmp", "ule"),
                    Cc::Ugt => ("icmp", "ugt"),
                    Cc::Uge => ("icmp", "uge"),
                    Cc::Slt => ("icmp", "slt"),
                    Cc::Sle => ("icmp", "sle"),
                    Cc::Sgt => ("icmp", "sgt"),
                    Cc::Sge => ("icmp", "sge"),
                    Cc::FOeq => ("fcmp", "oeq"),
                    Cc::FOlt => ("fcmp", "olt"),
                    Cc::FOle => ("fcmp", "ole"),
                    Cc::FOgt => ("fcmp", "ogt"),
                    Cc::FUno => ("fcmp", "uno"),
                    Cc::FUne => ("fcmp", "une"),
                    Cc::FUge => ("fcmp", "uge"),
                    Cc::FUgt => ("fcmp", "ugt"),
                    Cc::FOrd => ("fcmp", "ord"),
                    Cc::FUlt => ("fcmp", "ult"),
                    Cc::FUeq => ("fcmp", "ueq"),
                };
                self.line(format!("{me} = {i} {name} {} {}, {}", ty(*a), v(*a), v(*b)));
            }
            Op::Select(c, a, b) => {
                let t = ty(*a);
                self.line(format!(
                    "{me} = select i1 {}, {t} {}, {t} {}",
                    v(*c),
                    v(*a),
                    v(*b)
                ));
            }
            Op::Cast(c, to, x) => {
                let name = match c {
                    Cast::Trunc => "trunc",
                    Cast::Zext => "zext",
                    Cast::Sext => "sext",
                    Cast::Bits => "bitcast",
                    Cast::SiToFp => "sitofp",
                    Cast::FpExt => "fpext",
                    Cast::FpTrunc => "fptrunc",
                };
                self.line(format!("{me} = {name} {} {} to {}", ty(*x), v(*x), to.ll()));
            }
            Op::Parity(x) => {
                self.decls
                    .insert("declare i8 @llvm.ctpop.i8(i8)".to_string());
                self.line(format!("{me}_c = call i8 @llvm.ctpop.i8(i8 {})", v(*x)));
                self.line(format!("{me}_o = trunc i8 {me}_c to i1"));
                self.line(format!("{me} = xor i1 {me}_o, true"));
            }
            Op::Sqrt(x) => {
                let t = ty(*x);
                let n = if t == "float" { "f32" } else { "f64" };
                self.decls
                    .insert(format!("declare {t} @llvm.sqrt.{n}({t})"));
                self.line(format!("{me} = call {t} @llvm.sqrt.{n}({t} {})", v(*x)));
            }
            Op::FixNan(a, b, r) => {
                let t = ty(*a);
                let (it, quiet, default) = if t == "float" {
                    ("i32", 0x0040_0000u64, 0xffc0_0000u64)
                } else {
                    ("i64", 0x0008_0000_0000_0000, 0xfff8_0000_0000_0000)
                };
                let (a, b, r) = (v(*a), v(*b), v(*r));
                self.line(format!("{me}_rn = fcmp uno {t} {r}, {r}"));
                self.line(format!("{me}_an = fcmp uno {t} {a}, {a}"));
                self.line(format!("{me}_bn = fcmp uno {t} {b}, {b}"));
                self.line(format!("{me}_ab = bitcast {t} {a} to {it}"));
                self.line(format!("{me}_bb = bitcast {t} {b} to {it}"));
                self.line(format!("{me}_rb = bitcast {t} {r} to {it}"));
                self.line(format!("{me}_aq = or {it} {me}_ab, {quiet}"));
                self.line(format!("{me}_bq = or {it} {me}_bb, {quiet}"));
                self.line(format!(
                    "{me}_o = select i1 {me}_bn, {it} {me}_bq, {it} {default}"
                ));
                self.line(format!(
                    "{me}_n = select i1 {me}_an, {it} {me}_aq, {it} {me}_o"
                ));
                self.line(format!(
                    "{me}_s = select i1 {me}_rn, {it} {me}_n, {it} {me}_rb"
                ));
                self.line(format!("{me} = bitcast {it} {me}_s to {t}"));
            }
            Op::Guard(c, at) => {
                self.decls
                    .insert("declare void @tcir_long_divide_error(ptr, i32)".to_string());
                let g = format!("g{bi}_{k}");
                self.line(format!("br i1 {}, label %{g}_de, label %{g}_ok", v(*c)));
                self.mark(&format!("{g}_de"));
                self.store_state();
                self.line(format!(
                    "call void @tcir_long_divide_error(ptr %st, i32 {at})"
                ));
                self.line("unreachable");
                self.mark(&format!("{g}_ok"));
            }
            Op::Spin(every) => {
                self.decls.insert("declare void @tcir_spin()".to_string());
                if *every {
                    self.line("call void @tcir_spin()");
                } else {
                    // Every 4096th time, as Rust mode's `spins & 0xfff == 0`.
                    let g = format!("g{bi}_{k}");
                    self.line(format!("%{g}_n = load i32, ptr %spins"));
                    self.line(format!("%{g}_i = add i32 %{g}_n, 1"));
                    self.line(format!("store i32 %{g}_i, ptr %spins"));
                    self.line(format!("%{g}_m = and i32 %{g}_i, 4095"));
                    self.line(format!("%{g}_z = icmp eq i32 %{g}_m, 0"));
                    self.line(format!("br i1 %{g}_z, label %{g}_spin, label %{g}_on"));
                    self.mark(&format!("{g}_spin"));
                    self.line("call void @tcir_spin()");
                    self.line(format!("br label %{g}_on"));
                    self.mark(&format!("{g}_on"));
                }
            }
            Op::Call {
                sym,
                st,
                sync,
                args,
                ret,
            } => {
                let mut params: Vec<(&str, String)> = Vec::new();
                if *ret == Some(Ty::I128) {
                    params.push(("ptr", "%xr".to_string()));
                }
                if *st {
                    params.push(("ptr", "%st".to_string()));
                }
                let mut wide = 0;
                for a in args {
                    if ty(*a) == "i128" {
                        let slot = ["%x0", "%x1"][wide];
                        wide += 1;
                        self.line(format!("store i128 {}, ptr {slot}, align 16", v(*a)));
                        params.push(("ptr", slot.to_string()));
                    } else {
                        params.push((ty(*a), v(*a)));
                    }
                }
                let rt = match ret {
                    None | Some(Ty::I128) => "void",
                    Some(t) => t.ll(),
                };
                let types: Vec<&str> = params.iter().map(|p| p.0).collect();
                self.decls
                    .insert(format!("declare {rt} @{sym}({})", types.join(", ")));
                let list: Vec<String> = params.iter().map(|(t, x)| format!("{t} {x}")).collect();
                if *sync {
                    self.store_state();
                }
                let call = format!("call {rt} @{sym}({})", list.join(", "));
                match ret {
                    None => self.line(call),
                    Some(Ty::I128) => {
                        self.line(call);
                        self.line(format!("{me} = load i128, ptr %xr, align 16"));
                    }
                    Some(_) => self.line(format!("{me} = {call}")),
                }
                if *sync {
                    self.load_state();
                }
            }
        }
    }

    /// The label that goes to `to`: a block's own, or a new one that leaves.
    fn edge(&mut self, to: &To, pending: &mut Vec<(String, u32, u32)>) -> String {
        match to {
            To::Block(l) => label(*l),
            To::Out(kind, pc) => {
                let l = format!("o{}", self.fresh());
                pending.push((l.clone(), *kind, *pc));
                l
            }
        }
    }

    fn term(&mut self, bi: usize, term: &Term) {
        let v = |x: V| format!("%v{bi}_{x}");
        let mut pending = Vec::new();
        match term {
            Term::Jump(To::Out(kind, pc)) => self.leave(*kind, *pc),
            Term::Jump(To::Block(l)) => self.line(format!("br label %{}", label(*l))),
            Term::Br(c, t, e) => {
                let (t, e) = (self.edge(t, &mut pending), self.edge(e, &mut pending));
                self.line(format!("br i1 {}, label %{t}, label %{e}", v(*c)));
            }
            Term::JumpInd(t) => {
                let k = self.fresh();
                self.line(format!("%j{k}_t = trunc i64 {} to i32", v(*t)));
                let mut sw = format!("switch i32 %j{k}_t, label %j{k}_out [");
                for b in self.f.blocks.iter().filter(|b| b.label.part == 0) {
                    let _ = write!(sw, " i32 {}, label %{}", b.label.pc, label(b.label));
                }
                for s in &self.f.siblings {
                    let _ = write!(sw, " i32 {s}, label %j{k}_sib");
                }
                sw.push_str(" ]");
                self.line(sw);
                if !self.f.siblings.is_empty() {
                    self.mark(&format!("j{k}_sib"));
                    self.leave_at(ir::EXIT_RET, &format!("%j{k}_t"), false);
                }
                self.mark(&format!("j{k}_out"));
                self.leave_at(ir::EXIT_JUMP, &format!("%j{k}_t"), false);
            }
            Term::Exit(kind, t) => {
                let k = self.fresh();
                self.line(format!("%x{k}_t = trunc i64 {} to i32", v(*t)));
                self.leave_at(*kind, &format!("%x{k}_t"), false);
            }
            Term::Call { callee, next, then } => {
                let k = self.fresh();
                self.store_state();
                // The address the call came back to, and the one that means "go on".
                let (call, expect) = match callee {
                    Callee::Func { owner, pc } => {
                        self.decls
                            .insert(format!("declare i32 @tcc_{owner:x}(ptr, i32)"));
                        (format!("@tcc_{owner:x}(ptr %st, i32 {pc})"), *next)
                    }
                    Callee::Dispatch(t) => {
                        self.decls
                            .insert("declare i32 @tcir_dispatch(ptr, i32)".to_string());
                        self.line(format!("%c{k}_t = trunc i64 {} to i32", v(*t)));
                        (format!("@tcir_dispatch(ptr %st, i32 %c{k}_t)"), *next)
                    }
                    Callee::BuiltinAt(addr) => {
                        self.decls
                            .insert("declare i32 @tcir_long_builtin_at(ptr, i32, i32)".to_string());
                        (
                            format!("@tcir_long_builtin_at(ptr %st, i32 {next}, i32 {addr})"),
                            0,
                        )
                    }
                    Callee::Builtin(sym) => {
                        self.decls.insert(format!("declare i32 @{sym}(ptr, i32)"));
                        (format!("@{sym}(ptr %st, i32 {next})"), 0)
                    }
                };
                self.line(format!("%c{k}_r = call i32 {call}"));
                self.load_state();
                let then = self.edge(then, &mut pending);
                self.line(format!("%c{k}_ok = icmp eq i32 %c{k}_r, {expect}"));
                self.line(format!("br i1 %c{k}_ok, label %{then}, label %c{k}_away"));
                self.mark(&format!("c{k}_away"));
                // The state is the callee's, in the Context already.
                self.leave_at(ir::EXIT_UNWIND, &format!("%c{k}_r"), true);
            }
        }
        for (l, kind, pc) in pending {
            self.mark(&l);
            self.leave(kind, pc);
        }
    }
}

/// The module with `funcs`: its text, and the C entries of translated functions it calls
/// (`tcc_<owner>`), which tc defines for it.
pub fn module(funcs: &[Func]) -> (String, BTreeSet<u32>) {
    let mut decls = BTreeSet::new();
    let mut body = String::new();
    let mut owners = BTreeSet::new();
    for f in funcs {
        let mut e = Emit::new(f, &mut decls);
        e.body();
        body.push_str(&e.s);
        for b in &f.blocks {
            if let Term::Call {
                callee: Callee::Func { owner, .. },
                ..
            } = &b.term
            {
                owners.insert(*owner);
            }
        }
    }
    let mut s = String::from(
        "; tc IR mode, 64-bit code (theseus-jit llvm_long.rs)\n\
         @tcir_xmm_off = external global i64\n\
         @tcir_long_regs_off = external global i64\n",
    );
    for d in &decls {
        s.push_str(d);
        s.push('\n');
    }
    s.push_str(&body);
    (s, owners)
}
