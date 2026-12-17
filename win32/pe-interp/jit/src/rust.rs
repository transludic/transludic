//! The Rust-text back end (ahead-of-time comparison, tc's route): one block -> one
//! `extern "C" fn blk_<pc>(st: *mut u8, mem: *mut u8) -> u32`, compiled by rustc. Same IR and
//! same interface as the LLVM back end, so the two differ only in the compiler in front of LLVM.

use std::fmt::Write;

use crate::ir::{Bin, Exit, Op, S_AT, S_COUNT, S_KIND};

pub const HEADER: &str = "#![allow(unused, clippy::all)]\nunsafe extern \"C\" { fn jit_fallback(st: *mut u8, k: u32) -> u32; }\n";

pub fn emit(out: &mut String, pc: u32, ops: &[Op]) {
    let _ = writeln!(
        out,
        "#[unsafe(no_mangle)]\npub unsafe extern \"C\" fn blk_{pc:x}(st: *mut u8, mem: *mut u8) -> u32 {{ unsafe {{"
    );
    let exit = |out: &mut String, e: &Exit| {
        for (off, x) in [(S_KIND, e.kind), (S_AT, e.at), (S_COUNT, e.count)] {
            let _ = writeln!(out, "  (st.add({off}) as *mut u32).write({x});");
        }
        let _ = writeln!(out, "  return v{};", e.pc);
    };
    for (v, op) in ops.iter().enumerate() {
        match *op {
            Op::Const(c) => {
                let _ = writeln!(out, "  let v{v}: u32 = {c};");
            }
            Op::LoadState(off) => {
                let _ = writeln!(
                    out,
                    "  let v{v}: u32 = (st.add({off}) as *const u32).read();"
                );
            }
            Op::StoreState(off, x) => {
                let _ = writeln!(out, "  (st.add({off}) as *mut u32).write(v{x});");
            }
            Op::Bin(b, x, y) => {
                let e = match b {
                    Bin::Add => format!("v{x}.wrapping_add(v{y})"),
                    Bin::Sub => format!("v{x}.wrapping_sub(v{y})"),
                    Bin::And => format!("v{x} & v{y}"),
                    Bin::Or => format!("v{x} | v{y}"),
                    Bin::Xor => format!("v{x} ^ v{y}"),
                    Bin::Shl => format!("v{x}.wrapping_shl(v{y})"),
                    Bin::ShrU => format!("v{x}.wrapping_shr(v{y})"),
                    Bin::ShrS => format!("(v{x} as i32).wrapping_shr(v{y}) as u32"),
                    Bin::Eq => format!("(v{x} == v{y}) as u32"),
                    Bin::Ne => format!("(v{x} != v{y}) as u32"),
                    Bin::LtU => format!("(v{x} < v{y}) as u32"),
                    Bin::LeU => format!("(v{x} <= v{y}) as u32"),
                    Bin::GtU => format!("(v{x} > v{y}) as u32"),
                    Bin::GeU => format!("(v{x} >= v{y}) as u32"),
                    Bin::LtS => format!("((v{x} as i32) < (v{y} as i32)) as u32"),
                    Bin::LeS => format!("((v{x} as i32) <= (v{y} as i32)) as u32"),
                    Bin::GtS => format!("((v{x} as i32) > (v{y} as i32)) as u32"),
                    Bin::GeS => format!("((v{x} as i32) >= (v{y} as i32)) as u32"),
                };
                let _ = writeln!(out, "  let v{v}: u32 = {e};");
            }
            Op::Eqz(x) => {
                let _ = writeln!(out, "  let v{v}: u32 = (v{x} == 0) as u32;");
            }
            Op::Popcnt(x) => {
                let _ = writeln!(out, "  let v{v}: u32 = v{x}.count_ones();");
            }
            Op::Select(c, a, b) => {
                let _ = writeln!(
                    out,
                    "  let v{v}: u32 = if v{c} != 0 {{ v{a} }} else {{ v{b} }};"
                );
            }
            Op::Load { size, signed, addr } => {
                let t = match (size, signed) {
                    (1, false) => "u8",
                    (1, true) => "i8",
                    (2, false) => "u16",
                    (2, true) => "i16",
                    _ => "u32",
                };
                let cast = if signed { " as i32 as u32" } else { " as u32" };
                let _ = writeln!(
                    out,
                    "  let v{v}: u32 = (mem.add(v{addr} as usize) as *const {t}).read_unaligned(){cast};"
                );
            }
            Op::Store { size, addr, val } => {
                let t = ["", "u8", "u16", "", "u32"][size as usize];
                let _ = writeln!(
                    out,
                    "  (mem.add(v{addr} as usize) as *mut {t}).write_unaligned(v{val} as {t});"
                );
            }
            Op::Fallback(k) => {
                let _ = writeln!(out, "  if jit_fallback(st, {k}) != 0 {{ return 0; }}");
            }
            Op::ExitIf(c, ref e) => {
                let _ = writeln!(out, "  if v{c} != 0 {{");
                exit(out, e);
                let _ = writeln!(out, "  }}");
            }
            Op::Exit(ref e) => exit(out, e),
        }
    }
    let _ = writeln!(out, "}} }}\n");
}
