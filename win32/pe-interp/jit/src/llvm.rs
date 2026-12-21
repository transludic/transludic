//! The LLVM IR back end (ahead of time; not used by the JIT at run time): a region -> one
//! textual-.ll function `i32 @r_<pc>(ptr %st, ptr %mem)`, the next guest pc. Block parameters
//! become phis, built from the edges. Guest memory and the state struct get distinct TBAA types.
//! Helpers are `extern "C"`: `jit_fallback(ptr st, i32 k) -> i32` (non-zero: the step changed
//! control flow), `jit_poll(ptr st) -> i32` (non-zero: take a back edge's poll exit) and
//! `jit_call(ptr st, ptr mem, i32 target, i32 ret)` (a call with a continuation: runs the callee
//! on the state struct). Exits write the block's own instruction count (the JIT's running
//! total is wasm's). No bounds or overflow checks.

use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::*;

pub const HEADER: &str = "declare i32 @jit_fallback(ptr, i32)\ndeclare i32 @jit_ext(ptr, i32)\ndeclare i32 @jit_poll(ptr)\ndeclare void @jit_call(ptr, ptr, i32, i32)\ndeclare i32 @llvm.ctpop.i32(i32)\ndeclare i32 @llvm.fptosi.sat.i32.f32(float)\ndeclare double @llvm.roundeven.f64(double)\ndeclare double @llvm.floor.f64(double)\ndeclare double @llvm.ceil.f64(double)\ndeclare double @llvm.trunc.f64(double)\ndeclare double @llvm.fabs.f64(double)\ndeclare i32 @llvm.fptosi.sat.i32.f64(double)\ndeclare i64 @llvm.fptosi.sat.i64.f64(double)\ndeclare double @llvm.sqrt.f64(double)\n";
pub const FOOTER: &str = "!0 = !{!\"jit tbaa\"}\n!1 = !{!\"state\", !0, i64 0}\n!2 = !{!1, !1, i64 0}\n!3 = !{!\"guest\", !0, i64 0}\n!4 = !{!3, !3, i64 0}\n";

/// A whole module: HEADER, the regions, FOOTER.
pub fn module(regions: &[&Region]) -> String {
    let mut s = String::from(HEADER);
    for r in regions {
        emit(&mut s, r);
    }
    s += FOOTER;
    s
}

struct Lx<'a> {
    r: &'a Region,
    bi: usize,
    body: String,
    /// The label code is being emitted under.
    cur: String,
    /// target block -> (predecessor label, argument operands)
    incoming: HashMap<usize, Vec<(String, Vec<String>)>>,
    n: u32,
}

impl Lx<'_> {
    fn val(&self, v: V) -> String {
        let ops = &self.r.blocks[self.bi].ops;
        match ops.get(v as usize) {
            Some(Op::Const(c)) => format!("{}", *c as i32),
            Some(Op::Param(k)) => format!("%b{}_p{k}", self.bi),
            _ => format!("%b{}_v{v}", self.bi),
        }
    }
    fn fresh(&mut self, what: &str) -> String {
        self.n += 1;
        format!("b{}_{what}{}", self.bi, self.n)
    }
    fn label(&mut self, l: String) {
        let _ = writeln!(self.body, "{l}:");
        self.cur = l;
    }
    fn store_state(&mut self, off: u32, val: &str) {
        self.n += 1;
        let p = format!("%b{}_s{}", self.bi, self.n);
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 {val}, ptr {p}, align 4, !tbaa !2"
        );
    }
    /// A pointer to st(k) in the state struct (`{p}`): st[top + k], st[7] past the end.
    fn st_ptr(&mut self, k: u32, p: &str) {
        let top = self.load_state(S_FTOP);
        let _ = writeln!(
            self.body,
            "  {p}a = add i32 {top}, {k}\n  {p}o = icmp uge i32 {p}a, 8\n  {p}i = select i1 {p}o, i32 7, i32 {p}a\n  {p}x = zext i32 {p}i to i64\n  {p}y = shl i64 {p}x, 3\n  {p}z = add i64 {p}y, {S_ST}\n  {p} = getelementptr inbounds i8, ptr %st, i64 {p}z"
        );
    }

    /// Push the double whose bits are `w` (ir::X87): nothing at top 0.
    fn x87_push(&mut self, w: &str, me: &str) {
        let top = self.load_state(S_FTOP);
        let _ = writeln!(
            self.body,
            "  {me}n0 = icmp eq i32 {top}, 0\n  {me}d = sub i32 {top}, 1\n  {me}t = select i1 {me}n0, i32 0, i32 {me}d\n  {me}x = zext i32 {me}t to i64\n  {me}y = shl i64 {me}x, 3\n  {me}z = add i64 {me}y, {S_ST}\n  {me}p = getelementptr inbounds i8, ptr %st, i64 {me}z\n  {me}old = load i64, ptr {me}p, align 8\n  {me}w = select i1 {me}n0, i64 {me}old, i64 {w}\n  store i64 {me}w, ptr {me}p, align 8"
        );
        let t = format!("{me}t");
        self.store_state(S_FTOP, &t);
    }

    /// st(0) rounded by the control word's RC field (S_FCW bits 10-11: nearest even, floor,
    /// ceil, trunc; runtime fpu.rs round) as `{me}r`, and whether it is in [lo, hi) (false for
    /// NaN) as `{me}in`.
    fn st0_round(&mut self, me: &str, lo: f64, hi: f64) {
        self.st_ptr(0, &format!("{me}p"));
        let cw = self.load_state(S_FCW);
        let (lo, hi) = (lo.to_bits(), hi.to_bits());
        let _ = writeln!(
            self.body,
            "  {me}d = load double, ptr {me}p, align 8\n  {me}rc0 = lshr i32 {cw}, 10\n  {me}rc = and i32 {me}rc0, 3\n  {me}rn = call double @llvm.roundeven.f64(double {me}d)\n  {me}rf = call double @llvm.floor.f64(double {me}d)\n  {me}rk = call double @llvm.ceil.f64(double {me}d)\n  {me}rt = call double @llvm.trunc.f64(double {me}d)\n  {me}c2 = icmp eq i32 {me}rc, 2\n  {me}s2 = select i1 {me}c2, double {me}rk, double {me}rt\n  {me}c1 = icmp eq i32 {me}rc, 1\n  {me}s1 = select i1 {me}c1, double {me}rf, double {me}s2\n  {me}c0 = icmp eq i32 {me}rc, 0\n  {me}r = select i1 {me}c0, double {me}rn, double {me}s1\n  {me}ge = fcmp oge double {me}r, 0x{lo:016X}\n  {me}lt = fcmp olt double {me}r, 0x{hi:016X}\n  {me}in = and i1 {me}ge, {me}lt"
        );
    }

    /// The double (bits) the single `v` widens to, as `{me}w`: fpext, or for a NaN quiet(v)
    /// widened (sign, 0x7ff8.., the payload << 29).
    fn widen32(&mut self, v: &str, me: &str) {
        self.widen32_nan(v, me, 0x7ff8_0000_0000_0000);
    }

    /// widen32 keeping a NaN signalling or quiet (runtime sse.rs widen_raw32): X87::Arith's and
    /// X87::Com's m32 source.
    fn widen_raw32(&mut self, v: &str, me: &str) {
        self.widen32_nan(v, me, 0x7ff0_0000_0000_0000);
    }

    /// A single widened as `{me}w`, a NaN as sign | `nan` | the payload << 29.
    fn widen32_nan(&mut self, v: &str, me: &str, nan: u64) {
        let _ = writeln!(
            self.body,
            "  {me}f = bitcast i32 {v} to float\n  {me}e = fpext float {me}f to double\n  {me}b = bitcast double {me}e to i64\n  {me}m = and i32 {v}, 2147483647\n  {me}nan = icmp ugt i32 {me}m, 2139095040\n  {me}u = zext i32 {v} to i64\n  {me}s = and i64 {me}u, 2147483648\n  {me}s2 = shl i64 {me}s, 32\n  {me}pl = and i64 {me}u, 8388607\n  {me}p2 = shl i64 {me}pl, 29\n  {me}q0 = or i64 {me}s2, {nan}\n  {me}q = or i64 {me}q0, {me}p2\n  {me}w = select i1 {me}nan, i64 {me}q, i64 {me}b"
        );
    }

    /// The double (bits) X87::Arith's or X87::Com's source operand holds, as `{me}y`: st(k), a
    /// single widened (`widen32`), or a double's halves joined.
    fn x87_src(&mut self, src: FSrc, me: &str) {
        match src {
            FSrc::St(k) => {
                let q = format!("{me}q");
                self.st_ptr(k, &q);
                let _ = writeln!(self.body, "  {me}y = load i64, ptr {q}, align 8");
            }
            FSrc::F32(v) => {
                let v = self.val(v);
                self.widen_raw32(&v, &format!("{me}c"));
                let _ = writeln!(self.body, "  {me}y = or i64 {me}cw, 0");
            }
            FSrc::F64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}yh = zext i32 {hi} to i64\n  {me}yh2 = shl i64 {me}yh, 32\n  {me}yl = zext i32 {lo} to i64\n  {me}y = or i64 {me}yh2, {me}yl"
                );
            }
        }
    }

    /// An Sd op's source double (bits) as `{me}y`.
    fn sd_src(&mut self, src: SdSrc, me: &str) {
        match src {
            SdSrc::Xmm(k) => {
                let off = xmm_off(k, 0);
                let _ = writeln!(
                    self.body,
                    "  {me}yp = getelementptr inbounds i8, ptr %st, i64 {off}\n  {me}y = load i64, ptr {me}yp, align 8"
                );
            }
            SdSrc::Mem(lo, hi) => self.x87_src(FSrc::F64(lo, hi), me),
            SdSrc::I32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}yf = sitofp i32 {v} to double\n  {me}y = bitcast double {me}yf to i64"
                );
            }
        }
    }

    /// The scalar double ops (ir::Sd) on the state struct's XMM registers.
    fn sd(&mut self, x: &Sd, me: &str) {
        let (abs, inf, qb, dn) = (
            i64::MAX,
            0x7ff0_0000_0000_0000i64,
            1i64 << 51,
            0xfff8_0000_0000_0000u64 as i64,
        );
        let load_d = |s: &mut Self, d: u32| {
            let off = xmm_off(d, 0);
            let _ = writeln!(
                s.body,
                "  {me}p = getelementptr inbounds i8, ptr %st, i64 {off}\n  {me}x = load i64, ptr {me}p, align 8\n  {me}xf = bitcast i64 {me}x to double"
            );
        };
        match *x {
            Sd::Arith(op, d, src) => {
                load_d(self, d);
                self.sd_src(src, me);
                let _ = writeln!(self.body, "  {me}yd = bitcast i64 {me}y to double");
                match op {
                    SdOp::Add | SdOp::Sub | SdOp::Mul | SdOp::Div => {
                        let ins = match op {
                            SdOp::Add => "fadd",
                            SdOp::Sub => "fsub",
                            SdOp::Mul => "fmul",
                            _ => "fdiv",
                        };
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = {ins} double {me}xf, {me}yd\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}am = and i64 {me}x, {abs}\n  {me}an = icmp ugt i64 {me}am, {inf}\n  {me}bm = and i64 {me}y, {abs}\n  {me}bn = icmp ugt i64 {me}bm, {inf}\n  {me}aq = or i64 {me}x, {qb}\n  {me}bq = or i64 {me}y, {qb}\n  {me}s1 = select i1 {me}bn, i64 {me}bq, i64 {dn}\n  {me}s2 = select i1 {me}an, i64 {me}aq, i64 {me}s1\n  {me}r = select i1 {me}rn, i64 {me}s2, i64 {me}r0"
                        );
                    }
                    SdOp::Min | SdOp::Max => {
                        let c = if op == SdOp::Min { "olt" } else { "ogt" };
                        let _ = writeln!(
                            self.body,
                            "  {me}c = fcmp {c} double {me}xf, {me}yd\n  {me}r = select i1 {me}c, i64 {me}x, i64 {me}y"
                        );
                    }
                    SdOp::Sqrt => {
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = call double @llvm.sqrt.f64(double {me}yd)\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}bm = and i64 {me}y, {abs}\n  {me}bn = icmp ugt i64 {me}bm, {inf}\n  {me}bq = or i64 {me}y, {qb}\n  {me}s1 = select i1 {me}bn, i64 {me}bq, i64 {dn}\n  {me}r = select i1 {me}rn, i64 {me}s1, i64 {me}r0"
                        );
                    }
                    SdOp::Mov => {
                        let _ = writeln!(self.body, "  {me}r = or i64 {me}y, 0");
                    }
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {me}p, align 8");
            }
            Sd::Cmp(d, src) => {
                load_d(self, d);
                self.sd_src(src, me);
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}un = fcmp uno double {me}xf, {me}yd\n  {me}lt = fcmp olt double {me}xf, {me}yd\n  {me}eq = fcmp oeq double {me}xf, {me}yd\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                );
            }
            Sd::ToI32(src, round) => {
                self.sd_src(src, me);
                let f = if round { "roundeven" } else { "trunc" };
                let (lo, hi) = ((-2147483648.0f64).to_bits(), 2147483648.0f64.to_bits());
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}r = call double @llvm.{f}.f64(double {me}yd)\n  {me}ge = fcmp oge double {me}r, 0x{lo:016X}\n  {me}lt = fcmp olt double {me}r, 0x{hi:016X}\n  {me}in = and i1 {me}ge, {me}lt\n  {me}k = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)\n  {me} = select i1 {me}in, i32 {me}k, i32 {}",
                    i32::MIN
                );
            }
        }
    }

    fn x87(&mut self, x: &X87, me: &str) {
        match *x {
            X87::PushF32(v) => {
                let v = self.val(v);
                self.widen32(&v, me);
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushF64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64\n  {me}h2 = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}w = or i64 {me}h2, {me}l"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushSt(k) => {
                self.st_ptr(k, &format!("{me}p"));
                let _ = writeln!(self.body, "  {me}w = load i64, ptr {me}p, align 8");
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::SetSt(k) => {
                self.st_ptr(0, &format!("{me}s"));
                self.st_ptr(k, &format!("{me}d"));
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}s, align 8\n  store i64 {me}w, ptr {me}d, align 8"
                );
            }
            X87::Pop => {
                let top = self.load_state(S_FTOP);
                let _ = writeln!(
                    self.body,
                    "  {me}e = icmp eq i32 {top}, 8\n  {me}i = add i32 {top}, 1\n  {me}t = select i1 {me}e, i32 8, i32 {me}i"
                );
                let t = format!("{me}t");
                self.store_state(S_FTOP, &t);
            }
            // fst m32 rounds by RC (runtime fpu_pc.rs x87_to_f32, deusex-web issue 2463): the
            // nearest single, then, when RC isn't nearest (a branch, so the common control words
            // cost only its test: issue 2550), one single toward zero when it lies beyond st(0)
            // and RC is chop (or floor of a positive, ceil of a negative), or one away from zero
            // when it lies short and RC is floor of a negative or ceil of a positive.
            X87::St0F32 => {
                self.st_ptr(0, &format!("{me}p"));
                let cw = self.load_state(S_FCW);
                let (fix, join) = (self.fresh("f32rc"), self.fresh("f32j"));
                let from = self.cur.clone();
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}p, align 8\n  {me}d = bitcast i64 {me}w to double\n  {me}f = fptrunc double {me}d to float\n  {me}b0 = bitcast float {me}f to i32\n  {me}rc0 = lshr i32 {cw}, 10\n  {me}rc = and i32 {me}rc0, 3\n  {me}nz = icmp ne i32 {me}rc, 0\n  br i1 {me}nz, label %{fix}, label %{join}"
                );
                self.label(fix.clone());
                let _ = writeln!(
                    self.body,
                    "  {me}fe = fpext float {me}f to double\n  {me}fa = call double @llvm.fabs.f64(double {me}fe)\n  {me}da = call double @llvm.fabs.f64(double {me}d)\n  {me}ab = fcmp ogt double {me}fa, {me}da\n  {me}be = fcmp olt double {me}fa, {me}da\n  {me}pos = fcmp ogt double {me}d, 0.0\n  {me}ng = fcmp olt double {me}d, 0.0\n  {me}r1 = icmp eq i32 {me}rc, 1\n  {me}r2 = icmp eq i32 {me}rc, 2\n  {me}r3 = icmp eq i32 {me}rc, 3\n  {me}t1 = and i1 {me}r1, {me}pos\n  {me}t2 = and i1 {me}r2, {me}ng\n  {me}t3 = or i1 {me}t1, {me}t2\n  {me}tz = or i1 {me}t3, {me}r3\n  {me}a1 = and i1 {me}r1, {me}ng\n  {me}a2 = and i1 {me}r2, {me}pos\n  {me}aw = or i1 {me}a1, {me}a2\n  {me}dc = and i1 {me}tz, {me}ab\n  {me}ic = and i1 {me}aw, {me}be\n  {me}di = zext i1 {me}dc to i32\n  {me}ii = zext i1 {me}ic to i32\n  {me}b1 = add i32 {me}b0, {me}ii\n  {me}b2 = sub i32 {me}b1, {me}di\n  br label %{join}"
                );
                self.label(join);
                let _ = writeln!(
                    self.body,
                    "  {me}b = phi i32 [ {me}b0, %{from} ], [ {me}b2, %{fix} ]\n  {me}m = and i64 {me}w, 9223372036854775807\n  {me}nan = icmp ugt i64 {me}m, 9218868437227405312\n  {me}h = lshr i64 {me}w, 32\n  {me}h2 = trunc i64 {me}h to i32\n  {me}s = and i32 {me}h2, -2147483648\n  {me}pl = lshr i64 {me}w, 29\n  {me}p2 = trunc i64 {me}pl to i32\n  {me}p3 = and i32 {me}p2, 8388607\n  {me}q0 = or i32 {me}s, 2143289344\n  {me}q = or i32 {me}q0, {me}p3\n  {me} = select i1 {me}nan, i32 {me}q, i32 {me}b"
                );
            }
            X87::St0Lo | X87::St0Hi => {
                self.st_ptr(0, &format!("{me}p"));
                let sh = if *x == X87::St0Hi { 32 } else { 0 };
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}p, align 8\n  {me}h = lshr i64 {me}w, {sh}\n  {me} = trunc i64 {me}h to i32"
                );
            }
            X87::PushI32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}d = sitofp i32 {v} to double\n  {me}w = bitcast double {me}d to i64"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushI64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64\n  {me}h2 = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}i = or i64 {me}h2, {me}l\n  {me}d = sitofp i64 {me}i to double\n  {me}w = bitcast double {me}d to i64"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::Xch(k) => {
                self.st_ptr(0, &format!("{me}a"));
                self.st_ptr(k, &format!("{me}b"));
                let _ = writeln!(
                    self.body,
                    "  {me}x = load i64, ptr {me}a, align 8\n  {me}y = load i64, ptr {me}b, align 8\n  store i64 {me}x, ptr {me}b, align 8\n  store i64 {me}y, ptr {me}a, align 8"
                );
            }
            X87::St0I16 | X87::St0I32 => {
                let (lo, hi, min) = if *x == X87::St0I16 {
                    (-32768.0, 32768.0, i16::MIN as i32)
                } else {
                    (-2147483648.0, 2147483648.0, i32::MIN)
                };
                self.st0_round(me, lo, hi);
                let _ = writeln!(
                    self.body,
                    "  {me}k = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)\n  {me} = select i1 {me}in, i32 {me}k, i32 {min}"
                );
            }
            X87::Arith(op, d, src) => {
                // x = st(d), y = the source, (a, b) the interpreter's operands (reversed for
                // fsubr/fdivr), r = a op b with a NaN fixed to x86's bits (ir::X87::Arith).
                let p = format!("{me}p");
                self.st_ptr(d, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                self.x87_src(src, me);
                let (a, b) = if matches!(op, FOp::SubR | FOp::DivR) {
                    (format!("{me}y"), format!("{me}x"))
                } else {
                    (format!("{me}x"), format!("{me}y"))
                };
                let ins = match op {
                    FOp::Add => "fadd",
                    FOp::Sub | FOp::SubR => "fsub",
                    FOp::Mul => "fmul",
                    FOp::Div | FOp::DivR => "fdiv",
                };
                let (abs, inf, qb, dn) = (
                    i64::MAX,
                    0x7ff0_0000_0000_0000i64,
                    1i64 << 51,
                    0xfff8_0000_0000_0000u64 as i64,
                );
                // The x87's NaN (runtime sse.rs x87_nan64): two NaNs: a QNaN over an SNaN,
                // else the larger significand quieted (equal: quiet(a & b)); one: it quieted;
                // none: the default NaN.
                let fm = (1i64 << 52) - 1;
                let _ = writeln!(
                    self.body,
                    "  {me}af = bitcast i64 {a} to double\n  {me}bf = bitcast i64 {b} to double\n  {me}rf = {ins} double {me}af, {me}bf\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}am = and i64 {a}, {abs}\n  {me}an = icmp ugt i64 {me}am, {inf}\n  {me}bm = and i64 {b}, {abs}\n  {me}bn = icmp ugt i64 {me}bm, {inf}\n  {me}aq = or i64 {a}, {qb}\n  {me}bq = or i64 {b}, {qb}\n  {me}s1 = select i1 {me}bn, i64 {me}bq, i64 {dn}\n  {me}s2 = select i1 {me}an, i64 {me}aq, i64 {me}s1\n  {me}ab = and i64 {a}, {b}\n  {me}tq = or i64 {me}ab, {qb}\n  {me}fa = and i64 {a}, {fm}\n  {me}fb = and i64 {b}, {fm}\n  {me}gb = icmp ugt i64 {me}fb, {me}fa\n  {me}t3 = select i1 {me}gb, i64 {me}bq, i64 {me}tq\n  {me}ga = icmp ugt i64 {me}fa, {me}fb\n  {me}t2 = select i1 {me}ga, i64 {me}aq, i64 {me}t3\n  {me}qa0 = and i64 {a}, {qb}\n  {me}sa = icmp eq i64 {me}qa0, 0\n  {me}qb0 = and i64 {b}, {qb}\n  {me}sb = icmp eq i64 {me}qb0, 0\n  {me}t1 = select i1 {me}sa, i64 {me}bq, i64 {me}aq\n  {me}df = xor i1 {me}sa, {me}sb\n  {me}t0 = select i1 {me}df, i64 {me}t1, i64 {me}t2\n  {me}nn = and i1 {me}an, {me}bn\n  {me}s3 = select i1 {me}nn, i64 {me}t0, i64 {me}s2\n  {me}r = select i1 {me}rn, i64 {me}s3, i64 {me}r0\n  store i64 {me}r, ptr {p}, align 8"
                );
            }
            X87::Un(op) => {
                // st(0) = op st(0), a sqrt NaN fixed to x86's bits (ir::X87::Un).
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                match op {
                    FUn::Chs => {
                        let _ = writeln!(self.body, "  {me}r = xor i64 {me}x, {}", i64::MIN);
                    }
                    FUn::Abs => {
                        let _ = writeln!(self.body, "  {me}r = and i64 {me}x, {}", i64::MAX);
                    }
                    FUn::Sqrt => {
                        let (abs, inf, qb, dn) = (
                            i64::MAX,
                            0x7ff0_0000_0000_0000i64,
                            1i64 << 51,
                            0xfff8_0000_0000_0000u64 as i64,
                        );
                        let _ = writeln!(
                            self.body,
                            "  {me}xf = bitcast i64 {me}x to double\n  {me}rf = call double @llvm.sqrt.f64(double {me}xf)\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}xm = and i64 {me}x, {abs}\n  {me}xn = icmp ugt i64 {me}xm, {inf}\n  {me}xq = or i64 {me}x, {qb}\n  {me}s1 = select i1 {me}xn, i64 {me}xq, i64 {dn}\n  {me}r = select i1 {me}rn, i64 {me}s1, i64 {me}r0"
                        );
                    }
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {p}, align 8");
            }
            X87::Com(src) => {
                // x = st(0), y = the source; st(0) < y ? C0 : == ? C3 : > ? 0 : C3|C2|C0
                // (unordered; runtime fpu.rs FPU::compared).
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                self.x87_src(src, me);
                let _ = writeln!(
                    self.body,
                    "  {me}af = bitcast i64 {me}x to double\n  {me}bf = bitcast i64 {me}y to double\n  {me}lt = fcmp olt double {me}af, {me}bf\n  {me}eq = fcmp oeq double {me}af, {me}bf\n  {me}gt = fcmp ogt double {me}af, {me}bf\n  {me}c2 = select i1 {me}gt, i32 0, i32 17664\n  {me}c1 = select i1 {me}eq, i32 16384, i32 {me}c2\n  {me} = select i1 {me}lt, i32 256, i32 {me}c1"
                );
            }
            X87::St0I64Lo | X87::St0I64Hi => {
                self.st0_round(me, -9.223372036854775808e18, 9.223372036854775808e18);
                let sh = if *x == X87::St0I64Hi { 32 } else { 0 };
                let _ = writeln!(
                    self.body,
                    "  {me}k = call i64 @llvm.fptosi.sat.i64.f64(double {me}r)\n  {me}v = select i1 {me}in, i64 {me}k, i64 {}\n  {me}h = lshr i64 {me}v, {sh}\n  {me} = trunc i64 {me}h to i32",
                    i64::MIN
                );
            }
        }
    }

    fn load_state(&mut self, off: u32) -> String {
        self.n += 1;
        let (p, v) = (
            format!("%b{}_s{}", self.bi, self.n),
            format!("%b{}_l{}", self.bi, self.n),
        );
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr %st, i64 {off}\n  {v} = load i32, ptr {p}, align 4, !tbaa !2"
        );
        v
    }
    fn exit(&mut self, x: &Exit) {
        for (k, &v) in x.state.iter().enumerate() {
            let s = self.val(v);
            self.store_state(param_off(k as u32), &s);
        }
        for (off, val) in [
            (S_KIND, x.kind),
            (S_AT, x.at),
            (S_COUNT, x.count),
            (S_FRAME, x.frame),
            (S_NEXT, x.next),
        ] {
            self.store_state(off, &format!("{}", val as i32));
        }
        let pc = self.val(x.pc);
        let _ = writeln!(self.body, "  ret i32 {pc}");
    }
    fn edge(&mut self, to: B, args: Vec<String>) {
        let _ = writeln!(self.body, "  br label %b{to}");
        self.incoming
            .entry(to as usize)
            .or_default()
            .push((self.cur.clone(), args));
    }
    fn target(&mut self, t: &Target) {
        match t {
            Target::Out(x) => self.exit(x),
            Target::Block(e) => {
                if let Some(p) = &e.poll {
                    self.n += 1;
                    let c = format!("%b{}_poll{}", self.bi, self.n);
                    let (px, go) = (self.fresh("px"), self.fresh("go"));
                    let _ = writeln!(
                        self.body,
                        "  {c}r = call i32 @jit_poll(ptr %st)\n  {c} = icmp ne i32 {c}r, 0\n  br i1 {c}, label %{px}, label %{go}"
                    );
                    self.label(px);
                    self.exit(p);
                    self.label(go);
                }
                let args = e.args.iter().map(|&a| self.val(a)).collect();
                self.edge(e.to, args);
            }
        }
    }

    fn block(&mut self) {
        let b = &self.r.blocks[self.bi];
        for (v, op) in b.ops.iter().enumerate() {
            let v = v as u32;
            let me = format!("%b{}_v{v}", self.bi);
            match op {
                Op::Param(_) | Op::Const(_) => {}
                Op::LoadState(off) => {
                    let l = self.load_state(*off);
                    let _ = writeln!(self.body, "  {me} = add i32 {l}, 0");
                }
                Op::StoreState(off, x) => {
                    let s = self.val(*x);
                    self.store_state(*off, &s);
                }
                Op::Bin(bo, x, y) => {
                    let (x, y) = (self.val(*x), self.val(*y));
                    let cmp = match bo {
                        Bin::Eq => Some("eq"),
                        Bin::Ne => Some("ne"),
                        Bin::LtU => Some("ult"),
                        Bin::LtS => Some("slt"),
                        Bin::LeU => Some("ule"),
                        Bin::LeS => Some("sle"),
                        Bin::GtU => Some("ugt"),
                        Bin::GtS => Some("sgt"),
                        Bin::GeU => Some("uge"),
                        Bin::GeS => Some("sge"),
                        _ => None,
                    };
                    if let Some(f) = match bo {
                        Bin::FAdd => Some("fadd"),
                        Bin::FSub => Some("fsub"),
                        Bin::FMul => Some("fmul"),
                        _ => None,
                    } {
                        // ir::Bin::FAdd: x86's NaN when the result is one (LLVM leaves it open).
                        let nan = |v: &str, n: &str| {
                            format!(
                                "  {me}{n}a = and i32 {v}, 2147483647\n  {me}{n} = icmp ugt i32 {me}{n}a, 2139095040\n"
                            )
                        };
                        let _ = write!(
                            self.body,
                            "  {me}fx = bitcast i32 {x} to float\n  {me}fy = bitcast i32 {y} to float\n  {me}fr = {f} float {me}fx, {me}fy\n  {me}r = bitcast float {me}fr to i32\n{}{}{}  {me}qx = or i32 {x}, 4194304\n  {me}qy = or i32 {y}, 4194304\n  {me}dy = select i1 {me}ny, i32 {me}qy, i32 -4194304\n  {me}dx = select i1 {me}nx, i32 {me}qx, i32 {me}dy\n  {me} = select i1 {me}nr, i32 {me}dx, i32 {me}r\n",
                            nan(&x, "nx"),
                            nan(&y, "ny"),
                            nan(&format!("{me}r"), "nr"),
                        );
                    } else if *bo == Bin::MulHU {
                        let _ = writeln!(
                            self.body,
                            "  {me}x = zext i32 {x} to i64\n  {me}y = zext i32 {y} to i64\n  {me}p = mul i64 {me}x, {me}y\n  {me}h = lshr i64 {me}p, 32\n  {me} = trunc i64 {me}h to i32"
                        );
                    } else if *bo == Bin::MulHS {
                        let _ = writeln!(
                            self.body,
                            "  {me}x = sext i32 {x} to i64\n  {me}y = sext i32 {y} to i64\n  {me}p = mul i64 {me}x, {me}y\n  {me}h = ashr i64 {me}p, 32\n  {me} = trunc i64 {me}h to i32"
                        );
                    } else if let Some(c) = cmp {
                        let _ = writeln!(
                            self.body,
                            "  {me}c = icmp {c} i32 {x}, {y}\n  {me} = zext i1 {me}c to i32"
                        );
                    } else {
                        let o = match bo {
                            Bin::Add => "add",
                            Bin::Sub => "sub",
                            Bin::And => "and",
                            Bin::Or => "or",
                            Bin::Xor => "xor",
                            Bin::Shl => "shl",
                            Bin::ShrU => "lshr",
                            Bin::Mul => "mul",
                            _ => "ashr",
                        };
                        let _ = writeln!(self.body, "  {me} = {o} i32 {x}, {y}");
                    }
                }
                Op::Eqz(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp eq i32 {x}, 0\n  {me} = zext i1 {me}c to i32"
                    );
                }
                Op::F32ToI32(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(
                        self.body,
                        "  {me}f = bitcast i32 {x} to float\n  {me} = call i32 @llvm.fptosi.sat.i32.f32(float {me}f)"
                    );
                }
                Op::Popcnt(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(self.body, "  {me} = call i32 @llvm.ctpop.i32(i32 {x})");
                }
                Op::X87(x) => self.x87(x, &me),
                Op::Sd(x) => self.sd(x, &me),
                Op::Select(c, a, bb) => {
                    let (c, a, bb) = (self.val(*c), self.val(*a), self.val(*bb));
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp ne i32 {c}, 0\n  {me} = select i1 {me}c, i32 {a}, i32 {bb}"
                    );
                }
                Op::Load { size, signed, addr } => {
                    let t = ["", "i8", "i16", "", "i32"][*size as usize];
                    let a = self.val(*addr);
                    let _ = writeln!(
                        self.body,
                        "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a\n  {me}l = load {t}, ptr {me}p, align 1, !tbaa !4"
                    );
                    if *size == 4 {
                        let _ = writeln!(self.body, "  {me} = add i32 {me}l, 0");
                    } else {
                        let e = if *signed { "sext" } else { "zext" };
                        let _ = writeln!(self.body, "  {me} = {e} {t} {me}l to i32");
                    }
                }
                Op::Store { size, addr, val } => {
                    let t = ["", "i8", "i16", "", "i32"][*size as usize];
                    let (a, x) = (self.val(*addr), self.val(*val));
                    let _ = writeln!(
                        self.body,
                        "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a"
                    );
                    if *size == 4 {
                        let _ =
                            writeln!(self.body, "  store i32 {x}, ptr {me}p, align 1, !tbaa !4");
                    } else {
                        let _ = writeln!(
                            self.body,
                            "  {me}t = trunc i32 {x} to {t}\n  store {t} {me}t, ptr {me}p, align 1, !tbaa !4"
                        );
                    }
                }
                Op::LoadSlot(s) => {
                    let _ = writeln!(self.body, "  {me} = load i32, ptr %slot{s}, align 4");
                }
                Op::StoreSlot(s, x) => {
                    let x = self.val(*x);
                    let _ = writeln!(self.body, "  store i32 {x}, ptr %slot{s}, align 4");
                }
                Op::Fallback {
                    k,
                    count,
                    frame,
                    state,
                } => {
                    for (j, &x) in state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let (stop, go) = (self.fresh("stop"), self.fresh("go"));
                    let _ = writeln!(
                        self.body,
                        "  {me}f = call i32 @jit_fallback(ptr %st, i32 {k})\n  {me}c = icmp ne i32 {me}f, 0\n  br i1 {me}c, label %{stop}, label %{go}"
                    );
                    self.label(stop);
                    self.store_state(S_COUNT, &format!("{count}"));
                    self.store_state(S_FRAME, &format!("{frame}"));
                    self.store_state(S_KIND, &format!("{EXIT_FLOW}"));
                    let _ = writeln!(self.body, "  ret i32 0");
                    self.label(go);
                }
                Op::Ext { target, state } => {
                    for (j, &x) in state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let t = self.val(*target);
                    let _ = writeln!(self.body, "  {me} = call i32 @jit_ext(ptr %st, i32 {t})");
                }
                Op::BrIf(c, t) => {
                    let c = self.val(*c);
                    let (yes, no) = (self.fresh("t"), self.fresh("f"));
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp ne i32 {c}, 0\n  br i1 {me}c, label %{yes}, label %{no}"
                    );
                    self.label(yes);
                    self.target(t);
                    self.label(no);
                }
                Op::Br(t) => self.target(t),
                Op::Call(c) => {
                    let Some(cont) = c.cont else {
                        self.exit(&c.exit);
                        continue;
                    };
                    for (j, &x) in c.exit.state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let t = self.val(c.exit.pc);
                    let _ = writeln!(
                        self.body,
                        "  call void @jit_call(ptr %st, ptr %mem, i32 {t}, i32 {})",
                        c.exit.next as i32
                    );
                    let args = (0..NP as u32)
                        .map(|k| self.load_state(param_off(k)))
                        .collect();
                    self.edge(cont, args);
                }
            }
        }
    }
}

pub fn emit(out: &mut String, r: &Region) {
    let mut bodies = Vec::new();
    let mut incoming: HashMap<usize, Vec<(String, Vec<String>)>> = HashMap::new();
    // Entry: the parameters from the state struct.
    let mut entry = String::new();
    let mut eargs = Vec::new();
    for k in 0..NP as u32 {
        let off = param_off(k);
        let _ = writeln!(
            entry,
            "  %e_p{k} = getelementptr inbounds i8, ptr %st, i64 {off}\n  %e{k} = load i32, ptr %e_p{k}, align 4, !tbaa !2"
        );
        eargs.push(format!("%e{k}"));
    }
    for s in 0..r.slots {
        let _ = writeln!(entry, "  %slot{s} = alloca i32, align 4");
    }
    let _ = writeln!(entry, "  br label %b0");
    incoming.entry(0).or_default().push(("entry".into(), eargs));
    for bi in 0..r.blocks.len() {
        let mut lx = Lx {
            r,
            bi,
            body: String::new(),
            cur: format!("b{bi}"),
            incoming: HashMap::new(),
            n: 0,
        };
        lx.block();
        for (k, v) in lx.incoming {
            incoming.entry(k).or_default().extend(v);
        }
        bodies.push(lx.body);
    }
    let _ = writeln!(
        out,
        "define i32 @r_{:x}(ptr noalias %st, ptr %mem) nounwind {{\nentry:\n{entry}",
        r.pc
    );
    for (bi, body) in bodies.iter().enumerate() {
        let _ = writeln!(out, "b{bi}:");
        let inc = incoming.get(&bi).map_or(&[][..], |v| &v[..]);
        for k in 0..NP {
            if inc.is_empty() {
                // Unreachable block: its parameters are undefined.
                let _ = writeln!(out, "  %b{bi}_p{k} = add i32 0, 0");
                continue;
            }
            let list: Vec<String> = inc
                .iter()
                .map(|(l, a)| format!("[ {}, %{l} ]", a[k]))
                .collect();
            let _ = writeln!(out, "  %b{bi}_p{k} = phi i32 {}", list.join(", "));
        }
        out.push_str(body);
    }
    let _ = writeln!(out, "}}\n");
}
