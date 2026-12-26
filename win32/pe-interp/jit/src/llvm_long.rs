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
//!   `i32 @tcir_dispatch(ptr %st, i32 %pc)` (any address) and runtime entries on scalars;
//! - the MMX registers' values are the u64 at `st + @tcir_mmx_off + n * @tcir_mmx_stride`, the
//!   x87 control word the u16 at `st + @tcir_fpu_cw_off`.
//!
//! Registers and flags are locals (allocas, which LLVM promotes), read from the state at
//! entry and after every call that may change them, written back before such a call and
//! before leaving. XMM and MMX registers and gs_base are read and written in the state. The
//! x87 stack is the function's own (empty at entry and wherever it leaves).
//!
//! A module has two texts, as the 32-bit pipeline's: for an x86-64 build (`native`), where
//! SSE's float operations are the instructions themselves, and for any other, where LLVM's
//! operation is followed by a check that gives a NaN x86's sign and payload.

use crate::ir;

// Shared single source of truth for legacy non-VEX SSE inline-asm mnemonics
// (`tc/src/codegen/tcir_build.rs` `has_legacy_sse_asm`).
#[path = "../../../../tc/src/codegen/tcir_build.rs"]
#[allow(dead_code, clippy::all)]
mod tcir_build;
use crate::ir_long::*;
use runtime::exit_kind::pack;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn label(l: Label) -> String {
    format!("b{:x}_{}", l.pc, l.part)
}

struct Emit<'a> {
    f: &'a Func,
    s: String,
    m: &'a mut Shared,
    native: bool,
    cov_sym: Option<&'a str>,
    /// A number for each temporary and label the emitter makes itself.
    n: u32,
}

/// What a module's functions share: the declarations, and the helper functions by name.
#[derive(Default)]
struct Shared {
    decls: BTreeSet<String>,
    defs: BTreeMap<String, String>,
}

const GS_BASE: u32 = 16 * 8;

/// The runtime's offsets a module reads.
pub const GLOBALS: [&str; 5] = [
    "tcir_long_regs_off",
    "tcir_xmm_off",
    "tcir_mmx_off",
    "tcir_mmx_stride",
    "tcir_fpu_cw_off",
];

/// The runtime's call of a builtin by its address.
const BUILTIN_AT: &str = "tcir_long_builtin_at";

impl<'a> Emit<'a> {
    fn new(f: &'a Func, m: &'a mut Shared, native: bool, cov_sym: Option<&'a str>) -> Self {
        Emit {
            f,
            s: String::new(),
            m,
            native,
            cov_sym,
            n: 0,
        }
    }

    /// `call <ret> @<name>(<args>)`, declared from the arguments' types.
    fn call(&mut self, ret: &str, name: &str, args: &[(String, String)]) -> String {
        let types: Vec<&str> = args.iter().map(|(t, _)| &t[..]).collect();
        self.m
            .decls
            .insert(format!("declare {ret} @{name}({})", types.join(", ")));
        let list: Vec<String> = args.iter().map(|(t, x)| format!("{t} {x}")).collect();
        format!("call {ret} @{name}({})", list.join(", "))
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
        let uses_mmx = f
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::Mm(_) | Op::SetMm(..)));
        if uses_mmx {
            self.line("%mmx_off = load i64, ptr @tcir_mmx_off");
            self.line("%mmx_stride = load i64, ptr @tcir_mmx_stride");
            self.line("%mmx = getelementptr i8, ptr %st, i64 %mmx_off");
        }
        self.line("%fcw_off = load i64, ptr @tcir_fpu_cw_off");
        self.line("%fcw = getelementptr i8, ptr %st, i64 %fcw_off");
        for n in 0..8 {
            self.line(format!("%x87_{n} = alloca double"));
        }
        self.line("%fcc = alloca i16");
        self.line("store i16 0, ptr %fcc");
        // The spin checks' count of times round (Op::Spin), one for the function's loops.
        self.line("%spins = alloca i32");
        self.line("store i32 0, ptr %spins");
        if f.hooked {
            self.line(format!("%hook_at = icmp eq i32 %entry, {}", f.entry as i32));
            self.line("br i1 %hook_at, label %hook_chk, label %hook_cont");
            self.mark("hook_chk");
            let call = self.call(
                "i64",
                "tcir_entry_hook",
                &[
                    ("ptr".into(), "%st".into()),
                    ("i32".into(), format!("{}", f.entry as i32)),
                ],
            );
            self.line(format!("%hook_w = {call}"));
            self.line("%hook_hit = icmp slt i64 %hook_w, 0");
            self.line("br i1 %hook_hit, label %hook_ret, label %hook_cont");
            self.mark("hook_ret");
            self.line("%hook_u = and i64 %hook_w, 9223372036854775807");
            self.line("%hook_k = lshr i64 %hook_u, 32");
            self.line(format!("%hook_j = icmp eq i64 %hook_k, {}", ir::EXIT_JUMP));
            self.line("%hook_b = and i64 %hook_u, 4294967295");
            self.line(format!(
                "%hook_up = or i64 %hook_b, {}",
                u64::from(ir::EXIT_UNWIND) << 32
            ));
            self.line("%hook_r = select i1 %hook_j, i64 %hook_up, i64 %hook_u");
            self.line("ret i64 %hook_r");
            self.mark("hook_cont");
        }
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
        let of = |x: V| tys[x as usize].expect("llvm_long: typed value");
        let ty = |x: V| of(x).ll();
        let me = format!("%v{bi}_{k}");
        match op {
            // A value so that every use is a name: `add T 0, c`.
            Op::Const(t, c) => match t {
                Ty::I1 => self.line(format!("{me} = or i1 false, {}", *c != 0)),
                Ty::V(l, _) => self.line(format!(
                    "{me} = or {} zeroinitializer, splat ({} {c})",
                    t.ll(),
                    l.ll()
                )),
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
            Op::Mm(n) => {
                let p = self.mm_ptr(&me, *n);
                self.line(format!("{me} = load i64, ptr {p}, align 8"));
            }
            Op::SetMm(n, x) => {
                let p = self.mm_ptr(&me, *n);
                self.line(format!("store i64 {}, ptr {p}, align 8", v(*x)));
            }
            Op::St(n) => self.line(format!("{me} = load double, ptr %x87_{n}")),
            Op::SetSt(n, x) => self.line(format!("store double {}, ptr %x87_{n}", v(*x))),
            Op::Fcc => self.line(format!("{me} = load i16, ptr %fcc")),
            Op::SetFcc(x) => self.line(format!("store i16 {}, ptr %fcc", v(*x))),
            Op::Fcw => self.line(format!("{me} = load i16, ptr %fcw, align 2")),
            Op::SetFcw(x) => self.line(format!("store i16 {}, ptr %fcw, align 2", v(*x))),
            Op::RoundCw(x) => self.round_cw(&me, &format!("g{bi}_{k}"), &v(*x)),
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
                    Bin::AddSatS | Bin::AddSatU | Bin::SubSatS | Bin::SubSatU => {
                        let name = match o {
                            Bin::AddSatS => "sadd",
                            Bin::AddSatU => "uadd",
                            Bin::SubSatS => "ssub",
                            _ => "usub",
                        };
                        let t = of(*a);
                        let c = self.call(
                            &t.ll(),
                            &format!("llvm.{name}.sat.{}", t.suffix()),
                            &[(t.ll(), v(*a)), (t.ll(), v(*b))],
                        );
                        return self.line(format!("{me} = {c}"));
                    }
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
                    "{me} = select {} {}, {t} {}, {t} {}",
                    ty(*c),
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
                self.m
                    .decls
                    .insert("declare i8 @llvm.ctpop.i8(i8)".to_string());
                self.line(format!("{me}_c = call i8 @llvm.ctpop.i8(i8 {})", v(*x)));
                self.line(format!("{me}_o = trunc i8 {me}_c to i1"));
                self.line(format!("{me} = xor i1 {me}_o, true"));
            }
            Op::Fun(o, x) => {
                let name = match o {
                    Fun::Bswap => "bswap",
                    Fun::Cttz => "cttz",
                    Fun::Ctlz => "ctlz",
                    Fun::Sqrt => "sqrt",
                    Fun::Fabs => "fabs",
                    Fun::Sin => "sin",
                    Fun::Cos => "cos",
                };
                let t = of(*x);
                let mut args = vec![(t.ll(), v(*x))];
                if matches!(o, Fun::Cttz | Fun::Ctlz) {
                    // A zero operand gives the width, not poison.
                    args.push(("i1".into(), "false".into()));
                }
                let c = self.call(&t.ll(), &format!("llvm.{name}.{}", t.suffix()), &args);
                self.line(format!("{me} = {c}"));
            }
            Op::Shuffle(a, b, m) => {
                let t = ty(*a);
                let m: Vec<String> = m.iter().map(|k| format!("i32 {k}")).collect();
                self.line(format!(
                    "{me} = shufflevector {t} {}, {t} {}, <{} x i32> <{}>",
                    v(*a),
                    v(*b),
                    m.len(),
                    m.join(", ")
                ));
            }
            Op::Extract(a, l) => self.line(format!(
                "{me} = extractelement {} {}, i32 {l}",
                ty(*a),
                v(*a)
            )),
            Op::Insert(a, x, l) => self.line(format!(
                "{me} = insertelement {} {}, {} {}, i32 {l}",
                ty(*a),
                v(*a),
                ty(*x),
                v(*x)
            )),
            Op::Mask(a) => {
                let (t, n) = (ty(*a), of(*a).lanes());
                self.line(format!("{me}_c = icmp slt {t} {}, zeroinitializer", v(*a)));
                self.line(format!("{me}_b = bitcast <{n} x i1> {me}_c to i{n}"));
                self.line(format!("{me} = zext i{n} {me}_b to i32"));
            }
            Op::Sse(o, a, b) => self.sse(&me, *o, of(*a), &v(*a), &v(*b)),
            Op::SseCvt(x) => {
                let to = op.ty(tys).expect("llvm_long: typed value");
                self.sse_cvt(&me, of(*x), to, &v(*x));
            }
            Op::ToInt(round, to, x) => self.to_int(&me, *round, of(*x), *to, &v(*x)),
            Op::Guard(c, at) => {
                let g = format!("g{bi}_{k}");
                self.line(format!("br i1 {}, label %{g}_de, label %{g}_ok", v(*c)));
                self.mark(&format!("{g}_de"));
                self.store_state();
                let args = [("ptr", "%st".to_string()), ("i32", at.to_string())];
                let args = args.map(|(t, x)| (t.to_string(), x));
                let call = self.call("void", "tcir_long_divide_error", &args);
                self.line(call);
                self.line("unreachable");
                self.mark(&format!("{g}_ok"));
            }
            Op::Spin(every) => {
                self.m.decls.insert("declare void @tcir_spin()".to_string());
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
            // `runtime::loop_barrier()`, as llvm.rs writes it.
            Op::Barrier => {
                self.m
                    .decls
                    .insert("@tcir_safepoint_requests = external global i32".to_string());
                self.m
                    .decls
                    .insert("declare void @tcir_safepoint() cold".to_string());
                let g = format!("g{bi}_{k}");
                self.line("fence syncscope(\"singlethread\") seq_cst");
                self.line(format!(
                    "%{g}_q = load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4"
                ));
                self.line(format!("%{g}_z = icmp eq i32 %{g}_q, 0"));
                self.line(format!("br i1 %{g}_z, label %{g}_on, label %{g}_stop"));
                self.mark(&format!("{g}_stop"));
                self.line("call void @tcir_safepoint()");
                self.line(format!("br label %{g}_on"));
                self.mark(&format!("{g}_on"));
            }
            Op::Cov { idx, tick } => {
                let sym = self.cov_sym.unwrap_or("tcir_cov");
                self.m
                    .decls
                    .insert(format!("@{sym} = external global [0 x i8]"));
                let g = format!("g{bi}_{k}");
                self.line(format!("%{g}_p = getelementptr i8, ptr @{sym}, i64 {idx}"));
                if *tick == 0 {
                    self.line(format!("store i8 1, ptr %{g}_p, align 1"));
                } else {
                    self.m
                        .decls
                        .insert("declare void @tcir_cov_tick(i64)".to_string());
                    self.line(format!("%{g}_v = load i8, ptr %{g}_p, align 1"));
                    self.line(format!("%{g}_i = add i8 %{g}_v, 1"));
                    self.line(format!("%{g}_s = icmp eq i8 %{g}_v, -1"));
                    self.line(format!("%{g}_n = select i1 %{g}_s, i8 -1, i8 %{g}_i"));
                    self.line(format!("store i8 %{g}_n, ptr %{g}_p, align 1"));
                    self.line(format!("call void @tcir_cov_tick(i64 {tick})"));
                }
            }
            Op::Call {
                sym,
                st,
                sync,
                args,
                ret,
            } => {
                let mut params: Vec<(String, String)> = Vec::new();
                if *st {
                    params.push(("ptr".into(), "%st".into()));
                }
                params.extend(args.iter().map(|a| (ty(*a), v(*a))));
                let rt = ret.map_or("void".to_string(), |t| t.ll());
                let call = self.call(&rt, sym, &params);
                if *sync {
                    self.store_state();
                }
                self.line(match ret {
                    None => call,
                    Some(_) => format!("{me} = {call}"),
                });
                if *sync {
                    self.load_state();
                }
            }
        }
    }

    /// The address of MMX register `n`.
    fn mm_ptr(&mut self, me: &str, n: u8) -> String {
        self.line(format!("{me}_o = mul i64 %mmx_stride, {n}"));
        self.line(format!("{me}_p = getelementptr i8, ptr %mmx, i64 {me}_o"));
        format!("{me}_p")
    }

    /// An f64 rounded to an integer as the control word's bits 10 and 11 say. A branch, as
    /// in the 32-bit pipeline (llvm.rs x87_round): some targets make a library call of each.
    fn round_cw(&mut self, me: &str, g: &str, x: &str) {
        self.line(format!("{me}_w = load i16, ptr %fcw, align 2"));
        self.line(format!("{me}_c = and i16 {me}_w, 3072"));
        self.line(format!(
            "switch i16 {me}_c, label %{g}_roundeven [ i16 1024, label %{g}_floor i16 2048, \
             label %{g}_ceil i16 3072, label %{g}_trunc ]"
        ));
        let mut from = Vec::new();
        for f in ["roundeven", "floor", "ceil", "trunc"] {
            self.mark(&format!("{g}_{f}"));
            let c = self.call(
                "double",
                &format!("llvm.{f}.f64"),
                &[("double".into(), x.into())],
            );
            self.line(format!("{me}_{f} = {c}"));
            self.line(format!("br label %{g}_done"));
            from.push(format!("[ {me}_{f}, %{g}_{f} ]"));
        }
        self.mark(&format!("{g}_done"));
        self.line(format!("{me} = phi double {}", from.join(", ")));
    }

    /// `Op::Sse` on values of type `t`.
    fn sse(&mut self, me: &str, o: SseOp, t: Ty, a: &str, b: &str) {
        let ll = t.ll();
        let name = tcir_build::LEGACY_SSE_OPS[match o {
            SseOp::Add => 0,
            SseOp::Sub => 1,
            SseOp::Mul => 2,
            SseOp::Div => 3,
            SseOp::Sqrt => 4,
        }];
        if self.native {
            // The instruction: its NaNs are the processor's. The first operand is tied to the
            // destination, so that a commutative one keeps its operands' order.
            let form = tcir_build::LEGACY_SSE_FORMS[match (t.lane(), t.lanes()) {
                (Ty::F32, 1) => 0,
                (Ty::F64, 1) => 1,
                (Ty::F32, _) => 2,
                _ => 3,
            }];
            return self.line(if o == SseOp::Sqrt {
                format!(r#"{me} = call {ll} asm "sqrt{form} $1, $0", "=x,x"({ll} {b})"#)
            } else {
                format!(
                    r#"{me} = call {ll} asm "{name}{form} $2, $0", "=x,0,x"({ll} {a}, {ll} {b})"#
                )
            });
        }
        if o == SseOp::Sqrt {
            let c = self.call(
                &ll,
                &format!("llvm.sqrt.{}", t.suffix()),
                &[(ll.clone(), b.into())],
            );
            self.line(format!("{me}_r = {c}"));
        } else {
            self.line(format!("{me}_r = f{name} {ll} {a}, {b}"));
        }
        let fix = self.sse_result(t);
        self.line(format!(
            "{me} = call {ll} @{fix}({ll} {me}_r, {ll} {a}, {ll} {b})"
        ));
    }

    /// The function that gives a float operation's result (r, of a and b) x86's NaNs, as
    /// llvm.rs F32_RESULT and F32X4_RESULT: one check, and the fix out of line. LLVM may give
    /// any NaN, and wasm's and ARM's own is the positive one.
    fn sse_result(&mut self, t: Ty) -> String {
        let suffix = t.suffix();
        let name = format!("sse_result_{suffix}");
        if self.m.defs.contains_key(&name) {
            return name;
        }
        let (ll, i1) = (t.ll(), t.with(Ty::I1).ll());
        let (it, quiet, default) = match t.lane() {
            Ty::F32 => (Ty::I32, 0x0040_0000u64, 0xffc0_0000u64),
            _ => (Ty::I64, 0x0008_0000_0000_0000, 0xfff8_0000_0000_0000),
        };
        let il = t.with(it).ll();
        let c = |x: u64| {
            if t.lanes() == 1 {
                format!("{x}")
            } else {
                format!("splat ({} {x})", it.ll())
            }
        };
        let any = if t.lanes() == 1 {
            "%any = or i1 %nan, false".to_string()
        } else {
            let args = [(i1.clone(), "%nan".to_string())];
            let f = format!("llvm.vector.reduce.or.v{}i1", t.lanes());
            format!("%any = {}", self.call("i1", &f, &args))
        };
        let text = format!(
            "define internal {ll} @{name}({ll} %r, {ll} %a, {ll} %b) alwaysinline {{
  %nan = fcmp uno {ll} %r, %r
  {any}
  br i1 %any, label %fix, label %ok, !prof !0
ok:
  ret {ll} %r
fix:
  %x = call {ll} @sse_nan_{suffix}({ll} %r, {ll} %a, {ll} %b)
  ret {ll} %x
}}
define internal {ll} @sse_nan_{suffix}({ll} %r, {ll} %a, {ll} %b) noinline cold {{
  %rn = fcmp uno {ll} %r, %r
  %an = fcmp uno {ll} %a, %a
  %bn = fcmp uno {ll} %b, %b
  %ri = bitcast {ll} %r to {il}
  %ai = bitcast {ll} %a to {il}
  %bi = bitcast {ll} %b to {il}
  %aq = or {il} %ai, {quiet}
  %bq = or {il} %bi, {quiet}
  %o = select {i1} %bn, {il} %bq, {il} {default}
  %n = select {i1} %an, {il} %aq, {il} %o
  %s = select {i1} %rn, {il} %n, {il} %ri
  %x = bitcast {il} %s to {ll}
  ret {ll} %x
}}
",
            quiet = c(quiet),
            default = c(default),
        );
        self.m.defs.insert(name.clone(), text);
        name
    }

    /// `Op::SseCvt` from `t` to `to`.
    fn sse_cvt(&mut self, me: &str, t: Ty, to: Ty, x: &str) {
        let (fl, tl) = (t.ll(), to.ll());
        let widen = t.lane() == Ty::F32;
        let name = if widen { "fpext" } else { "fptrunc" };
        if self.native {
            // cvtss2sd, cvtsd2ss and their packed forms.
            return self.line(format!("{me} = {name} {fl} {x} to {tl}"));
        }
        let (fi, ti) = if widen {
            (t.with(Ty::I32), t.with(Ty::I64))
        } else {
            (t.with(Ty::I64), t.with(Ty::I32))
        };
        let c = |i: Ty, x: u64| {
            if i.lanes() == 1 {
                format!("{x}")
            } else {
                format!("splat ({} {x})", i.lane().ll())
            }
        };
        let (fl_i, tl_i, i1) = (fi.ll(), ti.ll(), t.with(Ty::I1).ll());
        self.line(format!("{me}_r = {name} {fl} {x} to {tl}"));
        self.line(format!("{me}_n = fcmp uno {fl} {x}, {x}"));
        self.line(format!("{me}_i = bitcast {fl} {x} to {fl_i}"));
        self.line(format!("{me}_ri = bitcast {tl} {me}_r to {tl_i}"));
        // The sign and the payload's bits in their places, with the quiet NaN's.
        let quiet = if widen {
            let sign = c(ti, 0x8000_0000);
            self.line(format!("{me}_w = zext {fl_i} {me}_i to {tl_i}"));
            self.line(format!("{me}_s0 = and {tl_i} {me}_w, {sign}"));
            self.line(format!("{me}_s = shl {tl_i} {me}_s0, {}", c(ti, 32)));
            self.line(format!("{me}_p0 = and {tl_i} {me}_w, {}", c(ti, 0x7f_ffff)));
            self.line(format!("{me}_p = shl {tl_i} {me}_p0, {}", c(ti, 29)));
            c(ti, 0x7ff8_0000_0000_0000)
        } else {
            self.line(format!("{me}_s0 = lshr {fl_i} {me}_i, {}", c(fi, 32)));
            self.line(format!("{me}_s1 = trunc {fl_i} {me}_s0 to {tl_i}"));
            let sign = c(ti, 0x8000_0000);
            self.line(format!("{me}_s = and {tl_i} {me}_s1, {sign}"));
            self.line(format!("{me}_p0 = lshr {fl_i} {me}_i, {}", c(fi, 29)));
            self.line(format!("{me}_p1 = trunc {fl_i} {me}_p0 to {tl_i}"));
            let payload = c(ti, 0x7f_ffff);
            self.line(format!("{me}_p = and {tl_i} {me}_p1, {payload}"));
            c(ti, 0x7fc0_0000)
        };
        self.line(format!("{me}_q0 = or {tl_i} {me}_s, {me}_p"));
        self.line(format!("{me}_q = or {tl_i} {me}_q0, {quiet}"));
        self.line(format!(
            "{me}_b = select {i1} {me}_n, {tl_i} {me}_q, {tl_i} {me}_ri"
        ));
        self.line(format!("{me} = bitcast {tl_i} {me}_b to {tl}"));
    }

    /// `Op::ToInt` from `t` to `to`.
    fn to_int(&mut self, me: &str, round: bool, t: Ty, to: Ty, x: &str) {
        let (tl, il) = (t.ll(), to.ll());
        if self.native {
            // The instruction. MXCSR is never changed from round to nearest.
            let c = if round { "cvt" } else { "cvtt" };
            let (single, n) = (t.lane() == Ty::F32, t.lanes());
            let sse = if single { "sse" } else { "sse2" };
            let wide = if single {
                "<4 x float>"
            } else {
                "<2 x double>"
            };
            if n == 1 {
                let from = if single { "ss2si" } else { "sd2si" };
                let bits = if to == Ty::I64 { "64" } else { "" };
                self.line(format!(
                    "{me}_v = insertelement {wide} poison, {tl} {x}, i32 0"
                ));
                let arg = [(wide.to_string(), format!("{me}_v"))];
                let call = self.call(&il, &format!("llvm.x86.{sse}.{c}{from}{bits}"), &arg);
                return self.line(format!("{me} = {call}"));
            }
            let from = if single { "ps2dq" } else { "pd2dq" };
            let arg = [(wide.to_string(), x.to_string())];
            let call = self.call("<4 x i32>", &format!("llvm.x86.sse2.{c}{from}"), &arg);
            if n == 4 {
                return self.line(format!("{me} = {call}"));
            }
            self.line(format!("{me}_w = {call}"));
            return self.line(format!(
                "{me} = shufflevector <4 x i32> {me}_w, <4 x i32> poison, <2 x i32> <i32 0, i32 1>"
            ));
        }
        let mut r = x.to_string();
        if round {
            let arg = [(tl.clone(), r)];
            let call = self.call(&tl, &format!("llvm.roundeven.{}", t.suffix()), &arg);
            self.line(format!("{me}_r = {call}"));
            r = format!("{me}_r");
        }
        let f = format!("llvm.fptosi.sat.{}.{}", to.suffix(), t.suffix());
        let call = self.call(&il, &f, &[(tl.clone(), r.clone())]);
        self.line(format!("{me}_k = {call}"));
        // Below the range the saturated value is the lowest already; above it, and for a NaN,
        // the comparison is false.
        let bits = to.lane().bits();
        let min = 1u128 << (bits - 1);
        // (LLVM writes a float constant of either width as the double's bits.)
        let limit = format!("0x{:016X}", (min as f64).to_bits());
        let (limit, min) = if t.lanes() == 1 {
            (limit, format!("{min}"))
        } else {
            (
                format!("splat ({} {limit})", t.lane().ll()),
                format!("splat ({} {min})", to.lane().ll()),
            )
        };
        let i1 = t.with(Ty::I1).ll();
        self.line(format!("{me}_c = fcmp olt {tl} {r}, {limit}"));
        self.line(format!(
            "{me} = select {i1} {me}_c, {il} {me}_k, {il} {min}"
        ));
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
                        self.m
                            .decls
                            .insert(format!("declare i32 @tcc_{owner:x}(ptr, i32)"));
                        (format!("@tcc_{owner:x}(ptr %st, i32 {pc})"), *next)
                    }
                    Callee::Dispatch(t) => {
                        self.m
                            .decls
                            .insert("declare i32 @tcir_dispatch(ptr, i32)".to_string());
                        self.line(format!("%c{k}_t = trunc i64 {} to i32", v(*t)));
                        (format!("@tcir_dispatch(ptr %st, i32 %c{k}_t)"), *next)
                    }
                    Callee::BuiltinAt(addr) => {
                        self.m
                            .decls
                            .insert(format!("declare i32 @{BUILTIN_AT}(ptr, i32, i32)"));
                        (format!("@{BUILTIN_AT}(ptr %st, i32 {next}, i32 {addr})"), 0)
                    }
                    Callee::Builtin(sym) => {
                        self.m.decls.insert(format!("declare i32 @{sym}(ptr, i32)"));
                        (format!("@{sym}(ptr %st, i32 {next})"), 0)
                    }
                };
                self.line(format!("%c{k}_r = call i32 {call}"));
                // `next` may also come back because the program jumped there (a builtin's
                // redirect, an exception handler resuming, a jump from another chunk) with an
                // outer activation's stack, and `Context::unwinding` tells which. Nobody asks
                // here: this frame goes on for that activation, and every call above it sees
                // an address that isn't its own. That is right only as long as nothing of the
                // guest's stays in host registers across a call: everything is read again from
                // the state now.
                self.load_state();
                let then = self.edge(then, &mut pending);
                self.line(format!("%c{k}_ok = icmp eq i32 %c{k}_r, {expect}"));
                self.line(format!("br i1 %c{k}_ok, label %{then}, label %c{k}_away"));
                self.mark(&format!("c{k}_away"));
                // The state is the callee's, in the Context already.
                self.leave_at(ir::EXIT_UNWIND, &format!("%c{k}_r"), true);
            }
            Term::Trap { code, at } => {
                let k = self.fresh();
                self.store_state();
                let args = [
                    ("ptr".to_string(), "%st".to_string()),
                    ("i32".to_string(), code.to_string()),
                    ("i32".to_string(), at.to_string()),
                ];
                let call = self.call("i32", "tcir_long_trap", &args);
                self.line(format!("%t{k}_r = {call}"));
                self.leave_at(ir::EXIT_UNWIND, &format!("%t{k}_r"), true);
            }
        }
        for (l, kind, pc) in pending {
            self.mark(&l);
            self.leave(kind, pc);
        }
    }
}

/// The module with `funcs`: its text, for an x86-64 build (`native`) or any other, and the
/// C entries of translated functions it calls (`tcc_<owner>`), which tc defines for it.
pub fn module(funcs: &[Func], native: bool) -> (String, BTreeSet<u32>) {
    module_with_cov(funcs, native, None)
}

/// Like `module`, using `cov_sym` (default `"tcir_cov"`) for `Op::Cov` byte array accesses.
pub fn module_with_cov(
    funcs: &[Func],
    native: bool,
    cov_sym: Option<&str>,
) -> (String, BTreeSet<u32>) {
    let mut shared = Shared::default();
    let mut body = String::new();
    let mut owners = BTreeSet::new();
    for f in funcs {
        let mut e = Emit::new(f, &mut shared, native, cov_sym);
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
    let mut s = String::from("; tc IR mode, 64-bit code (theseus-jit llvm_long.rs)\n");
    for g in GLOBALS {
        let _ = writeln!(s, "@{g} = external global i64");
    }
    for d in &shared.decls {
        s.push_str(d);
        s.push('\n');
    }
    for d in shared.defs.values() {
        s.push_str(d);
    }
    s.push_str(&body);
    if !shared.defs.is_empty() {
        s.push_str("!0 = !{!\"branch_weights\", i32 1, i32 2000}\n");
    }
    (crate::llvm::check::module(s), owners)
}
