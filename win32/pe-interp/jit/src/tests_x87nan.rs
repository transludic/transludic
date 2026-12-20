//! x87 NaN propagation (fadd/fsub/fsubr/fmul/fdiv/fdivr: register, m64 and m32 forms) against
//! the host's x87, the hardware oracle: the interpreter (runtime sse.rs x87_nan64) and the JIT
//! (X87::Arith on both engines) must give the bits the CPU gives (review of jit12-speed, round 1:
//! they used SSE's first-operand rule).
//!
//! Probe (lane 30, 2026-12-19, this x86_64 host; st(0) = a and st(1) = b loaded with fld m80,
//! which keeps an SNaN signalling, the op, fstp m64; every op and form gave the same bits, in
//! either operand order):
//!
//! ```text
//!   a    b     result            a      b      result
//!   qA   qB    7ffc000000000000  sA     sB     7ffc0000deadbeef  (two SNaNs: larger, quieted)
//!   qA   sB    7ff8000000000001  sA     qB     7ffc000000000000  (QNaN beats SNaN)
//!   qA   -qA   7ff8000000000001  -qB    qB     7ffc000000000000  (equal: the positive one)
//!   -sB  -sB   fffc0000deadbeef  sA     1      7ff8000000000001  (one NaN: quieted)
//!   inf  -inf  fff8000000000000  (fadd; inf-inf, 0*inf, 0/0, inf/inf: the default NaN)
//!   qA = 7ff8000000000001, qB = 7ffc000000000000, sA = 7ff0000000000001,
//!   sB = 7ff4_0000deadbeef; m32 (fadd dword): qA + SNaN 7fa00000 -> qA (the m32 SNaN loses to
//!   the QNaN although its significand is larger: the operand is not quieted first).
//! ```
//!
//! That is Intel SDM vol. 1 table 4-7's x87 column, with the equal-significand case as measured.

use iced_x86::code_asm::*;
use runtime::Flags;

use crate::diff_run;
use crate::tests_exec::{Asm, DATA, DONE, STACK, case};
use crate::tests_x87::compiled;

/// Doubles: QNaNs and SNaNs of both signs with different and equal significands, then values
/// whose op is invalid or ordinary.
const VALS: [u64; 12] = [
    0x7ff8_0000_0000_0001,
    0x7ffc_0000_0000_0000,
    0xfffc_0000_0000_0000,
    0xfff8_0000_0000_0001,
    0x7ff0_0000_0000_0001,
    0x7ff4_0000_dead_beef,
    0xfff4_0000_dead_beef,
    0x7ffc_0000_0000_0001,
    0x3ff0_0000_0000_0000,
    0x7ff0_0000_0000_0000,
    0xfff0_0000_0000_0000,
    0x0000_0000_0000_0000,
];
/// Singles for the m32 forms: SNaNs, QNaNs of both signs, 1.0, infinity, zero.
const VALS32: [u32; 7] = [
    0x7fa0_0000,
    0x7f80_0001,
    0x7fc0_0001,
    0xffc0_0001,
    0x3f80_0000,
    0x7f80_0000,
    0x0000_0000,
];

/// A double as the 80-bit value fld m80 loads (an SNaN stays signalling).
fn ext(d: u64) -> [u8; 10] {
    let s = (d >> 63) as u16;
    let e = ((d >> 52) & 0x7ff) as u16;
    let f = d & ((1 << 52) - 1);
    let (e2, m) = match e {
        0x7ff => (0x7fff, 1u64 << 63 | f << 11),
        0 => (0, f << 11),
        _ => (e + (16383 - 1023), 1u64 << 63 | f << 11),
    };
    let mut o = [0u8; 10];
    o[..8].copy_from_slice(&m.to_le_bytes());
    o[8..].copy_from_slice(&(s << 15 | e2).to_le_bytes());
    o
}

/// The forms as cases, and each one's (host form: 0 register st(0), st(1); 1 m64; 2 m32, op).
fn cases() -> (Vec<(String, Asm)>, Vec<(u8, u8)>) {
    let (mut v, mut k) = (Vec::new(), Vec::new());
    macro_rules! ops {
        ($($n:literal $op:ident $op2:ident;)*) => {$(
            v.push(case(concat!(stringify!($op), " st(0), st(1)"), |a| {
                a.$op2(st0, st1)?;
                a.fstp(qword_ptr(esi + 16))?;
                a.ret()
            }));
            v.push(case(concat!(stringify!($op), " m64"), |a| {
                a.$op(qword_ptr(esi))?;
                a.fstp(qword_ptr(esi + 16))?;
                a.ret()
            }));
            v.push(case(concat!(stringify!($op), " m32"), |a| {
                a.$op(dword_ptr(esi + 8))?;
                a.fstp(qword_ptr(esi + 16))?;
                a.ret()
            }));
            k.extend([(0, $n), (1, $n), (2, $n)]);
        )*};
    }
    ops! {
        0 fadd fadd_2;
        1 fsub fsub_2;
        2 fsubr fsubr_2;
        3 fmul fmul_2;
        4 fdiv fdiv_2;
        5 fdivr fdivr_2;
    }
    (v, k)
}

/// The host x87's result bits of form `form`, op `op` with st(0) = a and the source b (a double,
/// or the single b32).
#[cfg(target_arch = "x86_64")]
fn hw(form: u8, op: u8, a: u64, b: u64, b32: u32) -> u64 {
    use std::arch::asm;
    let (ea, eb) = (ext(a), ext(b));
    let mut r = 0u64;
    let mut cw = 0u16;
    let (pa, pb, p32, pr, pc) = (
        ea.as_ptr(),
        eb.as_ptr(),
        &b32 as *const u32,
        &mut r as *mut u64,
        &mut cw as *mut u16,
    );
    let pm = &b as *const u64;
    macro_rules! go {
        ($ins:literal) => {
            // SAFETY: the pointers are live locals; fninit then fldcw restore the control word,
            // and the stack is left empty as the sequence found it (fninit empties it).
            unsafe {
                match form {
                    0 => asm!("fnstcw [{c}]", "fninit", "fld tbyte ptr [{b}]", "fld tbyte ptr [{a}]",
                        concat!($ins, " st(0), st(1)"), "fstp qword ptr [{r}]", "fstp st(0)",
                        "fnclex", "fldcw [{c}]",
                        a = in(reg) pa, b = in(reg) pb, r = in(reg) pr, c = in(reg) pc),
                    1 => asm!("fnstcw [{c}]", "fninit", "fld tbyte ptr [{a}]",
                        concat!($ins, " qword ptr [{b}]"), "fstp qword ptr [{r}]",
                        "fnclex", "fldcw [{c}]",
                        a = in(reg) pa, b = in(reg) pm, r = in(reg) pr, c = in(reg) pc),
                    _ => asm!("fnstcw [{c}]", "fninit", "fld tbyte ptr [{a}]",
                        concat!($ins, " dword ptr [{b}]"), "fstp qword ptr [{r}]",
                        "fnclex", "fldcw [{c}]",
                        a = in(reg) pa, b = in(reg) p32, r = in(reg) pr, c = in(reg) pc),
                }
                std::ptr::read_volatile(pr)
            }
        };
    }
    match op {
        0 => go!("fadd"),
        1 => go!("fsub"),
        2 => go!("fsubr"),
        3 => go!("fmul"),
        4 => go!("fdiv"),
        _ => go!("fdivr"),
    }
}

/// Every form, op and operand pair whose result is a NaN on the host: the JIT's and the
/// interpreter's bits (`diff_run`) against the host x87's, on the plain and NaN-canonicalising
/// engines.
#[cfg(target_arch = "x86_64")]
#[test]
fn x87_nan_hardware() {
    let _serial = crate::tests_exec::serial();
    let (list, forms) = cases();
    let mut bad = Vec::new();
    let mut nans = 0;
    for canon in [false, true] {
        let (mut ctx, mut j, idx) = compiled(&list, canon);
        for (((name, _), &(form, op)), &i) in list.iter().zip(&forms).zip(&idx) {
            for &a in &VALS {
                for (bi, &b) in VALS.iter().enumerate() {
                    let b32 = VALS32[bi % VALS32.len()];
                    let want = hw(form, op, a, b, b32);
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.esp) = (DATA, STACK);
                    ctx.cpu.flags = Flags::from_bits_retain(0x2);
                    ctx.cpu.fpu = Default::default();
                    ctx.cpu.fpu.st_top = 6;
                    ctx.cpu.fpu.st[6] = f64::from_bits(a);
                    ctx.cpu.fpu.st[7] = f64::from_bits(b);
                    ctx.memory.write::<u32>(STACK, DONE);
                    ctx.memory.write::<u64>(DATA, b);
                    ctx.memory.write::<u32>(DATA + 8, b32);
                    let (_, d) = diff_run(&mut j, &mut ctx, i);
                    let got = ctx.memory.read::<u64>(DATA + 16);
                    let nan = want & !(1 << 63) > 0x7ff0_0000_0000_0000;
                    nans += usize::from(nan);
                    // Ordinary results are the f64 model's (no 80-bit precision): NaNs only.
                    if (!d.is_empty() || nan && got != want) && bad.len() < 16 {
                        bad.push(format!(
                            "{name}, canon {canon}, a {a:#x}, b {b:#x} / {b32:#x}: got {got:#x}, host {want:#x} {d:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(nans > 1000, "only {nans} NaN results");
}

/// The LLVM back end's half of the rule (llvm.rs X87::Arith), run and not only compiled: the
/// same forms lowered (front::form, front::lower) into one llvm::module, built with rustup's
/// opt and llc and linked by cc to a small C driver (state struct, 1 MiB of guest memory, the
/// helpers aborting), which runs every (form, a, b) and returns st(0)'s stored bits. They must be
/// the host x87's (`hw`). The tools are required: a missing one fails this test instead of
/// skipping it.
#[cfg(target_arch = "x86_64")]
#[test]
fn x87_nan_llvm_hardware() {
    use crate::ir::{S_FCW, S_FTOP, S_ST, STATE_SIZE};
    use crate::tests_exec::{CODE, SPAN};
    use crate::{front, llvm};
    use std::process::Command;
    let (list, forms) = cases();
    let mut mem = vec![0u8; 0x10_0000];
    let pcs: Vec<u32> = (0..list.len() as u32).map(|k| CODE + k * SPAN).collect();
    for ((name, f), &pc) in list.iter().zip(&pcs) {
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap_or_else(|e| panic!("{name}: {e}"));
        let bytes = a.assemble(pc as u64).unwrap();
        mem[pc as usize..pc as usize + bytes.len()].copy_from_slice(&bytes);
    }
    let end = CODE + list.len() as u32 * SPAN;
    let read = |a: u32| {
        let mut b = [0u8; 15];
        for (k, x) in b.iter_mut().enumerate() {
            *x = mem.get(a as usize + k).copied().unwrap_or(0);
        }
        b
    };
    let plain = |a: u32| (CODE..end).contains(&a);
    let regions: Vec<_> = list
        .iter()
        .zip(&pcs)
        .map(|((name, _), &pc)| {
            let f = front::form(pc, &read, &plain).unwrap_or_else(|| panic!("{name}: no region"));
            let (r, st) = front::lower(&f);
            assert_eq!(st.fallbacks, 0, "{name}: a fallback (the driver has none)");
            r
        })
        .collect();
    let ll = llvm::module(&regions.iter().collect::<Vec<_>>());
    let tool = |n: &str| {
        crate::tests_ir::tool(n).unwrap_or_else(|| {
            panic!("{n}: not in the toolchain (rustup component add llvm-tools)")
        })
    };
    let dir = std::env::temp_dir().join(format!("theseus-jit-x87nan-ll-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = |n: &str| dir.join(n);
    std::fs::write(p("r.ll"), &ll).unwrap();
    let decls: String = pcs
        .iter()
        .map(|pc| format!("int32_t r_{pc:x}(void *, void *);\n"))
        .collect();
    let table: Vec<String> = pcs.iter().map(|pc| format!("r_{pc:x}")).collect();
    let driver = format!(
        r#"#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
{decls}
static int32_t (*fns[])(void *, void *) = {{ {table} }};
int32_t jit_fallback(void *s, int32_t k) {{ fprintf(stderr, "jit_fallback %d\n", k); exit(3); }}
int32_t jit_ext(void *s, int32_t t) {{ fprintf(stderr, "jit_ext %d\n", t); exit(3); }}
int32_t jit_poll(void *s) {{ return 0; }}
void jit_call(void *s, void *m, int32_t t, int32_t r) {{ fprintf(stderr, "jit_call\n"); exit(3); }}
/* Records in: u32 region, the state struct, the 24 data bytes at DATA; out: the u64 at DATA + 16
   and the region's next pc. */
int main(int argc, char **argv) {{
    FILE *in = fopen(argv[1], "rb"), *out = fopen(argv[2], "wb");
    uint8_t *mem = calloc(1, {memsz});
    _Alignas(16) uint8_t st[{state}];
    uint32_t k, done = {done};
    if (!in || !out || !mem) return 2;
    while (fread(&k, 4, 1, in) == 1) {{
        if (fread(st, {state}, 1, in) != 1 || fread(mem + {data}, 24, 1, in) != 1 || k >= {n}) return 2;
        memcpy(mem + {stack}, &done, 4);
        int32_t next = fns[k](st, mem);
        fwrite(mem + {data} + 16, 8, 1, out);
        fwrite(&next, 4, 1, out);
    }}
    return fclose(out) != 0;
}}
"#,
        table = table.join(", "),
        memsz = mem.len(),
        state = STATE_SIZE,
        done = DONE,
        data = DATA,
        stack = STACK,
        n = pcs.len(),
    );
    std::fs::write(p("driver.c"), driver).unwrap();
    let run = |c: &mut Command, what: &str| {
        let o = c.output().unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(
            o.status.success(),
            "{what}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    };
    run(
        Command::new(tool("opt"))
            .args(["-O2", "-o"])
            .arg(p("r.bc"))
            .arg(p("r.ll")),
        "opt",
    );
    run(
        Command::new(tool("llc"))
            .args(["-O2", "-filetype=obj", "-relocation-model=pic", "-o"])
            .arg(p("r.o"))
            .arg(p("r.bc")),
        "llc",
    );
    run(
        Command::new("cc")
            .args(["-O1", "-o"])
            .arg(p("drv"))
            .arg(p("driver.c"))
            .arg(p("r.o")),
        "cc",
    );
    let mut input = Vec::new();
    let mut want = Vec::new();
    for (k, &(form, op)) in forms.iter().enumerate() {
        for &a in &VALS {
            for (bi, &b) in VALS.iter().enumerate() {
                let b32 = VALS32[bi % VALS32.len()];
                want.push((k, a, b, b32, hw(form, op, a, b, b32)));
                let mut st = vec![0u8; STATE_SIZE as usize];
                let w32 = |st: &mut [u8], o: usize, v: u32| {
                    st[o..o + 4].copy_from_slice(&v.to_le_bytes())
                };
                w32(&mut st, std::mem::offset_of!(runtime::Regs, esi), DATA);
                w32(&mut st, std::mem::offset_of!(runtime::Regs, esp), STACK);
                w32(&mut st, S_FTOP as usize, 6);
                w32(&mut st, S_FCW as usize, 0x37f);
                let s6 = S_ST as usize + 6 * 8;
                st[s6..s6 + 8].copy_from_slice(&a.to_le_bytes());
                st[s6 + 8..s6 + 16].copy_from_slice(&b.to_le_bytes());
                input.extend((k as u32).to_le_bytes());
                input.extend(st);
                input.extend(b.to_le_bytes());
                input.extend(b32.to_le_bytes());
                input.extend([0u8; 12]);
            }
        }
    }
    std::fs::write(p("in.bin"), input).unwrap();
    run(
        Command::new(p("drv")).arg(p("in.bin")).arg(p("out.bin")),
        "driver",
    );
    let out = std::fs::read(p("out.bin")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(out.len(), want.len() * 12, "driver output");
    let (mut bad, mut nans) = (Vec::new(), 0);
    for (&(k, a, b, b32, want), rec) in want.iter().zip(out.chunks(12)) {
        let got = u64::from_le_bytes(rec[..8].try_into().unwrap());
        let next = u32::from_le_bytes(rec[8..].try_into().unwrap());
        let nan = want & !(1 << 63) > 0x7ff0_0000_0000_0000;
        nans += usize::from(nan);
        // Ordinary results are the f64 model's (no 80-bit precision): NaNs only.
        if (next != DONE || nan && got != want) && bad.len() < 16 {
            let name = &list[k].0;
            bad.push(format!(
                "{name}, a {a:#x}, b {b:#x} / {b32:#x}: got {got:#x} (next {next:#x}), host {want:#x}"
            ));
        }
    }
    assert!(bad.is_empty(), "LLVM:\n{}", bad.join("\n"));
    assert!(nans > 500, "only {nans} NaN results");
}
