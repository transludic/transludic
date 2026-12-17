//! The LLVM IR back end (ahead-of-time comparison): one block -> one textual-.ll function
//! `i32 @blk_<pc>(ptr %st, ptr %mem)`, the next guest pc. Guest memory and the state struct get
//! distinct TBAA types (and `noalias` when the block has no fallback, which reaches guest memory
//! through its own pointer). No bounds or overflow checks. Helpers are `extern "C"`
//! (`jit_fallback(ptr st, i32 k) -> i32`). With `chain`, a direct exit to another block of the
//! same module is a `musttail call` instead of a return to the host.

use std::fmt::Write;

use crate::ir::{Bin, Exit, Op, S_AT, S_COUNT, S_KIND};

pub const HEADER: &str = "declare i32 @jit_fallback(ptr, i32)\ndeclare i32 @llvm.ctpop.i32(i32)\n";
pub const FOOTER: &str = "!0 = !{!\"jit tbaa\"}\n!1 = !{!\"state\", !0, i64 0}\n!2 = !{!1, !1, i64 0}\n!3 = !{!\"guest\", !0, i64 0}\n!4 = !{!3, !3, i64 0}\n";

pub fn emit(out: &mut String, pc: u32, ops: &[Op], chain: &dyn Fn(u32) -> bool) {
    let fb = ops.iter().any(|o| matches!(o, Op::Fallback(_)));
    let na = if fb { "" } else { "noalias " };
    let _ = writeln!(
        out,
        "define i32 @blk_{pc:x}(ptr noalias %st, ptr {na}%mem) nounwind {{\nentry:"
    );
    let konst = |v: u32| match ops[v as usize] {
        Op::Const(c) => Some(c),
        _ => None,
    };
    let val = |v: u32| konst(v).map_or(format!("%v{v}"), |c| format!("{}", c as i32));
    let exit = |out: &mut String, e: &Exit, lbl: u32| {
        for (off, x) in [(S_KIND, e.kind), (S_AT, e.at), (S_COUNT, e.count)] {
            let _ = writeln!(
                out,
                "  %e{off}_{lbl} = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 {}, ptr %e{off}_{lbl}, align 4, !tbaa !2",
                x as i32
            );
        }
        match konst(e.pc) {
            Some(t) if e.kind == crate::ir::EXIT_JUMP && chain(t) => {
                let _ = writeln!(
                    out,
                    "  %t{lbl} = musttail call i32 @blk_{t:x}(ptr %st, ptr %mem)\n  ret i32 %t{lbl}"
                );
            }
            _ => {
                let _ = writeln!(out, "  ret i32 {}", val(e.pc));
            }
        }
    };
    for (v, op) in ops.iter().enumerate() {
        let v = v as u32;
        match *op {
            Op::Const(_) => {}
            Op::LoadState(off) => {
                let _ = writeln!(
                    out,
                    "  %p{v} = getelementptr inbounds i8, ptr %st, i64 {off}\n  %v{v} = load i32, ptr %p{v}, align 4, !tbaa !2"
                );
            }
            Op::StoreState(off, x) => {
                let _ = writeln!(
                    out,
                    "  %p{v} = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 {}, ptr %p{v}, align 4, !tbaa !2",
                    val(x)
                );
            }
            Op::Bin(b, x, y) => {
                let (x, y) = (val(x), val(y));
                let cmp = match b {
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
                if let Some(c) = cmp {
                    let _ = writeln!(
                        out,
                        "  %c{v} = icmp {c} i32 {x}, {y}\n  %v{v} = zext i1 %c{v} to i32"
                    );
                } else {
                    let o = match b {
                        Bin::Add => "add",
                        Bin::Sub => "sub",
                        Bin::And => "and",
                        Bin::Or => "or",
                        Bin::Xor => "xor",
                        Bin::Shl => "shl",
                        Bin::ShrU => "lshr",
                        _ => "ashr",
                    };
                    let _ = writeln!(out, "  %v{v} = {o} i32 {x}, {y}");
                }
            }
            Op::Eqz(x) => {
                let _ = writeln!(
                    out,
                    "  %c{v} = icmp eq i32 {}, 0\n  %v{v} = zext i1 %c{v} to i32",
                    val(x)
                );
            }
            Op::Popcnt(x) => {
                let _ = writeln!(out, "  %v{v} = call i32 @llvm.ctpop.i32(i32 {})", val(x));
            }
            Op::Select(c, a, b) => {
                let _ = writeln!(
                    out,
                    "  %c{v} = icmp ne i32 {}, 0\n  %v{v} = select i1 %c{v}, i32 {}, i32 {}",
                    val(c),
                    val(a),
                    val(b)
                );
            }
            Op::Load { size, signed, addr } => {
                let t = ["", "i8", "i16", "", "i32"][size as usize];
                let _ = writeln!(
                    out,
                    "  %a{v} = zext i32 {} to i64\n  %p{v} = getelementptr i8, ptr %mem, i64 %a{v}\n  %l{v} = load {t}, ptr %p{v}, align 1, !tbaa !4",
                    val(addr)
                );
                if size == 4 {
                    let _ = writeln!(out, "  %v{v} = add i32 %l{v}, 0");
                } else {
                    let _ = writeln!(
                        out,
                        "  %v{v} = {} {t} %l{v} to i32",
                        if signed { "sext" } else { "zext" }
                    );
                }
            }
            Op::Store { size, addr, val: x } => {
                let t = ["", "i8", "i16", "", "i32"][size as usize];
                let _ = writeln!(
                    out,
                    "  %a{v} = zext i32 {} to i64\n  %p{v} = getelementptr i8, ptr %mem, i64 %a{v}",
                    val(addr)
                );
                if size == 4 {
                    let _ = writeln!(out, "  store i32 {}, ptr %p{v}, align 1, !tbaa !4", val(x));
                } else {
                    let _ = writeln!(
                        out,
                        "  %s{v} = trunc i32 {} to {t}\n  store {t} %s{v}, ptr %p{v}, align 1, !tbaa !4",
                        val(x)
                    );
                }
            }
            Op::Fallback(k) => {
                let _ = writeln!(
                    out,
                    "  %f{v} = call i32 @jit_fallback(ptr %st, i32 {k})\n  %c{v} = icmp ne i32 %f{v}, 0\n  br i1 %c{v}, label %stop{v}, label %go{v}\nstop{v}:\n  ret i32 0\ngo{v}:"
                );
            }
            Op::ExitIf(c, ref e) => {
                let _ = writeln!(
                    out,
                    "  %c{v} = icmp ne i32 {}, 0\n  br i1 %c{v}, label %x{v}, label %go{v}\nx{v}:",
                    val(c)
                );
                exit(out, e, v);
                let _ = writeln!(out, "go{v}:");
            }
            Op::Exit(ref e) => {
                exit(out, e, v);
            }
        }
    }
    let _ = writeln!(out, "}}\n");
}
