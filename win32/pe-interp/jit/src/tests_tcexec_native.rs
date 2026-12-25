//! irsimd: tc IR's SSE and MMX register forms against this host's own SSE and MMX unit: each
//! case runs one instruction three ways (register source, memory source, the destination as its
//! own source) as a compiled function, against the interpreter (tests_tcexec_fns' harness) and
//! against the same instruction bytes executed here. A form without a 64-bit-only prefix means
//! the same in 32- and 64-bit code, so the guest's bytes are the oracle's.
//!
//! Inputs: singles, doubles, dwords, shift counts and random bits per lane (`input`), so NaNs
//! of both kinds, zeros of both signs, infinities, denormals, the integer extremes, ties and
//! out-of-range conversions meet in every lane.
#![cfg(target_arch = "x86_64")]

use std::collections::HashMap;
use std::ffi::{c_int, c_void};

use iced_x86::Code::*;
use iced_x86::code_asm::*;
use iced_x86::{Code, IcedError, Instruction, MemoryOperand, Register};

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{Hooks, Out, check_hooked, check_target, first_apart, fun};

unsafe extern "C" {
    fn mmap(
        at: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        off: i64,
    ) -> *mut c_void;
}

/// What the instruction reads and writes: xmm0, xmm1 (or 16 bytes of memory), mm0, mm1 (or the
/// 8 bytes at `s`), eax, the flags after it.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
struct Regs {
    d: u128,
    s: u128,
    md: u64,
    ms: u64,
    a: u64,
    flags: u64,
}

/// The host running `body`, 32-bit code that uses at most xmm0, xmm1, mm0, mm1, eax and
/// [edi + 16] (rdi here: `Regs::s`).
struct Native(unsafe extern "C" fn(*mut Regs));

impl Native {
    fn new(page: &mut Page, body: &[u8]) -> Native {
        let mut c: Vec<u8> = vec![
            0x0f, 0x10, 0x07, // movups xmm0, [rdi]
            0x0f, 0x10, 0x4f, 0x10, // movups xmm1, [rdi+16]
            0x0f, 0x6f, 0x47, 0x20, // movq mm0, [rdi+32]
            0x0f, 0x6f, 0x4f, 0x28, // movq mm1, [rdi+40]
            0x8b, 0x47, 0x30, // mov eax, [rdi+48]
            // A general register source is ecx (Form::reg_of(Gpr, 1)): pinsrw's (issue 2444:
            // the host read whatever ecx held).
            0x8b, 0x4f, 0x30, // mov ecx, [rdi+48]
        ];
        c.extend_from_slice(body);
        c.extend_from_slice(&[
            0x89, 0x47, 0x30, // mov [rdi+48], eax
            0x9c, 0x58, // pushfq; pop rax
            0x48, 0x89, 0x47, 0x38, // mov [rdi+56], rax
            0x0f, 0x11, 0x07, // movups [rdi], xmm0
            0x0f, 0x7f, 0x47, 0x20, // movq [rdi+32], mm0
            0x0f, 0x77, // emms
            0xc3,
        ]);
        let at = page.put(&c);
        // SAFETY: the bytes above are a SysV function of one pointer: it touches only rax, rcx, xmm0,
        // xmm1, the x87/MMX state (emms at the end) and *rdi.
        Native(unsafe { std::mem::transmute::<*const u8, unsafe extern "C" fn(*mut Regs)>(at) })
    }

    fn run(&self, mut r: Regs) -> Regs {
        // SAFETY: `new`.
        unsafe { (self.0)(&mut r) };
        r
    }
}

/// Executable memory for the test's life.
struct Page {
    at: *mut u8,
    len: usize,
    used: usize,
}

impl Page {
    fn new() -> Page {
        let len = 1 << 20;
        // PROT_READ|WRITE|EXEC, MAP_PRIVATE|MAP_ANONYMOUS.
        let at = unsafe { mmap(std::ptr::null_mut(), len, 7, 0x22, -1, 0) };
        assert!(
            at as isize != -1,
            "mmap: {}",
            std::io::Error::last_os_error()
        );
        Page {
            at: at.cast(),
            len,
            used: 0,
        }
    }

    fn put(&mut self, c: &[u8]) -> *const u8 {
        assert!(self.used + c.len() <= self.len);
        let p = unsafe { self.at.add(self.used) };
        unsafe { std::ptr::copy_nonoverlapping(c.as_ptr(), p, c.len()) };
        self.used += c.len().next_multiple_of(16);
        p
    }
}

/// An operand's class, from iced's name for the form (Shufpd_xmm_xmmm128_imm8: op 0 xmm, op 1
/// xmm or memory).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Class {
    Xmm,
    Mm,
    Gpr,
}

struct Form {
    code: Code,
    imm: Option<u8>,
    d: Class,
    s: Class,
    /// Has a memory-source form.
    mem: bool,
    /// Has a register-source form.
    reg: bool,
}

fn form(code: Code, imm: Option<u8>) -> Form {
    let name = format!("{code:?}");
    let p: Vec<&str> = name.split('_').collect();
    let class = |s: &str| match s {
        _ if s.starts_with("xmm") => Class::Xmm,
        _ if s.starts_with("mm") => Class::Mm,
        _ => Class::Gpr,
    };
    // op 1 of the lone-memory forms (Movhps_xmm_m64) isn't listed here: none is tested by this.
    let s = p[1..].get(1).copied().unwrap_or(p[1]);
    let imm_only = s.starts_with("imm");
    Form {
        code,
        imm,
        d: class(p[1]),
        s: if imm_only { class(p[1]) } else { class(s) },
        mem: !imm_only && matches!(s, "xmmm32" | "xmmm64" | "xmmm128" | "mmm32" | "mmm64"),
        reg: true,
    }
}

impl Form {
    fn reg_of(c: Class, n: u32) -> Register {
        match c {
            Class::Xmm => Register::XMM0 + n,
            Class::Mm => Register::MM0 + n,
            Class::Gpr => Register::EAX + n,
        }
    }

    /// The instruction with destination register `d` and source register `s`, or [base + off].
    fn ins(&self, d: u32, s: Result<u32, (Register, i64)>) -> Instruction {
        let dr = Form::reg_of(self.d, d);
        let shift = format!("{:?}", self.code).ends_with("mm_imm8");
        let unary_imm = shift && format!("{:?}", self.code).split('_').count() == 3;
        let r = match (s, self.imm) {
            (_, Some(i)) if unary_imm => Instruction::with2(self.code, dr, i as u32),
            (Ok(s), None) => Instruction::with2(self.code, dr, Form::reg_of(self.s, s)),
            (Ok(s), Some(i)) => {
                Instruction::with3(self.code, dr, Form::reg_of(self.s, s), i as u32)
            }
            (Err((b, o)), None) => {
                Instruction::with2(self.code, dr, MemoryOperand::with_base_displ(b, o))
            }
            (Err((b, o)), Some(i)) => Instruction::with3(
                self.code,
                dr,
                MemoryOperand::with_base_displ(b, o),
                i as u32,
            ),
        };
        r.unwrap_or_else(|e| panic!("{:?}: {e}", self.code))
    }

    fn label(&self) -> String {
        match self.imm {
            Some(i) => format!("{:?} {i:#x}", self.code),
            None => format!("{:?}", self.code),
        }
    }

    fn sets_flags(&self) -> bool {
        matches!(
            self.code,
            Ucomiss_xmm_xmmm32 | Comiss_xmm_xmmm32 | Ucomisd_xmm_xmmm64 | Comisd_xmm_xmmm64
        )
    }
}

fn assemble(i: Instruction) -> Vec<u8> {
    let mut a = CodeAssembler::new(32).unwrap();
    a.add_instruction(i).unwrap();
    a.assemble(0).unwrap()
}

const F32S: [u32; 24] = [
    0x0000_0000,
    0x8000_0000,
    0x3f80_0000,
    0xbf80_0000,
    0x7f80_0000,
    0xff80_0000,
    0x7fc0_0001,
    0xffc0_1234,
    0x7f80_0005,
    0xff90_0000,
    0x0000_0001,
    0x807f_ffff,
    0x7f7f_ffff,
    0x4f00_0000,
    0xcf00_0000,
    0x4eff_ffff,
    0x3f00_0000,
    0x3fc0_0000,
    0x4020_0000,
    0xbf00_0000,
    0x4b7f_ffff,
    0x4049_0fdb,
    0xc2f6_e979,
    0x0080_0000,
];

const F64S: [u64; 24] = [
    0x0000_0000_0000_0000,
    0x8000_0000_0000_0000,
    0x3ff0_0000_0000_0000,
    0xbff0_0000_0000_0000,
    0x7ff0_0000_0000_0000,
    0xfff0_0000_0000_0000,
    0x7ff8_0000_0000_0001,
    0xfff8_dead_beef_0001,
    0x7ff0_0000_2000_0005,
    0xfff4_0000_0000_0000,
    0x0000_0000_0000_0001,
    0x800f_ffff_ffff_ffff,
    0x7fef_ffff_ffff_ffff,
    0x41e0_0000_0000_0000, // 2^31
    0x41df_ffff_ffc0_0000, // 2^31 - 1
    0x41df_ffff_ffe0_0000, // 2^31 - 0.5
    0xc1e0_0000_0010_0000, // -2^31 - 0.5
    0xc1e0_0000_0020_0000, // -2^31 - 1
    0x3fe0_0000_0000_0000,
    0x4004_0000_0000_0000, // 2.5
    0x36a0_0000_0000_0000, // 2^-149
    0x3690_0000_0000_0000, // 2^-150: half the smallest single
    0x47ef_ffff_f000_0000, // rounds to 2^128
    0x3ff0_0000_1000_0000, // 1 + 2^-24: a tie
];

const COUNTS: [u64; 19] = [
    0,
    1,
    7,
    8,
    15,
    16,
    17,
    31,
    32,
    33,
    63,
    64,
    65,
    255,
    // Nothing below bit 16, bit 32 or bit 63: a count cut to 16 or 32 bits, or compared as a
    // signed number, would be in range.
    0x1_0003,
    0x1_0000_0000,
    0x1_0000_0003,
    0x8000_0000_0000_0000,
    0xffff_ffff_ffff_ffff,
];

fn mix(x: &mut u64) -> u64 {
    // splitmix64
    *x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *x;
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

/// Sixteen bytes of one kind of data, by `kind`: two doubles, four singles, words and bytes at
/// their extremes, a shift count, random bits.
fn quad(r: &mut u64, kind: u64) -> u128 {
    let two = |a: u64, b: u64| a as u128 | (b as u128) << 64;
    match kind {
        0 | 1 => two(F64S[(mix(r) % 24) as usize], F64S[(mix(r) % 24) as usize]),
        2 | 3 => {
            let mut s = || F32S[(mix(r) % 24) as usize] as u64;
            two(s() | s() << 32, s() | s() << 32)
        }
        4 => {
            const W: [u64; 8] = [0, 1, 0x7fff, 0x8000, 0xffff, 0x8001, 0x7f, 0xff80];
            let mut q = || (0..4).fold(0, |v, _| v << 16 | W[(mix(r) % 8) as usize]);
            two(q(), q())
        }
        5 => {
            const B: [u64; 8] = [0, 1, 0x7f, 0x80, 0xff, 0x81, 0x40, 0xc0];
            let mut q = || (0..8).fold(0, |v, _| v << 8 | B[(mix(r) % 8) as usize]);
            two(q(), q())
        }
        6 => two(COUNTS[mix(r) as usize % COUNTS.len()], mix(r)),
        _ => two(mix(r), mix(r)),
    }
}

/// Run k's inputs: xmm0-3, the memory operand, mm0-3, eax-ebx.
struct Input {
    x: [u128; 4],
    m: u128,
    mm: [u64; 4],
    g: [u32; 4],
}

impl Input {
    /// Into the registers and the memory operand at esi + MEM.
    fn set(&self, ctx: &mut runtime::Context) {
        let i = self;
        ctx.cpu64.xmm[..4].copy_from_slice(&i.x);
        let m = &mut ctx.cpu.mmx;
        (m.mm0, m.mm1, m.mm2, m.mm3) = (i.mm[0], i.mm[1], i.mm[2], i.mm[3]);
        let r = &mut ctx.cpu.regs;
        (r.eax, r.ecx, r.edx, r.ebx) = (i.g[0], i.g[1], i.g[2], i.g[3]);
        let at = r.esi + MEM as u32;
        for b in 0..4 {
            ctx.memory
                .write::<u32>(at + 4 * b, (i.m >> (32 * b)) as u32);
        }
    }
}

fn input(k: usize) -> Input {
    let mut r = 0x5eed ^ (k as u64) << 20;
    // One kind for the operands of a run mostly (a NaN beside a NaN), else a kind each.
    let kind = k as u64 % 8;
    let q = |r: &mut u64| {
        let kd = if mix(r) % 4 == 0 { mix(r) % 8 } else { kind };
        quad(r, kd)
    };
    let x = std::array::from_fn(|_| q(&mut r));
    let m = q(&mut r);
    let mm = std::array::from_fn(|_| q(&mut r) as u64);
    let g = std::array::from_fn(|_| mix(&mut r) as u32);
    Input { x, m, mm, g }
}

/// Run k's inputs for a shift by a count in a register or in memory: each count of `COUNTS`
/// in turn as the source (xmm1, mm1, memory), and on odd runs in xmm3 and mm3, which shift
/// themselves; words, bytes or random bits to shift everywhere else.
fn shift_input(k: usize) -> Input {
    let mut r = 0x51f7 ^ (k as u64) << 20;
    let n = COUNTS.len();
    let count = COUNTS[k % n];
    let own = COUNTS[k / 2 % n];
    let data = |r: &mut u64| quad(r, [4, 5, 7][k / n % 3]);
    let wide = |r: &mut u64, c: u64| c as u128 | (mix(r) as u128) << 64;
    let x3 = if k % 2 == 1 {
        wide(&mut r, own)
    } else {
        data(&mut r)
    };
    let x = [data(&mut r), wide(&mut r, count), data(&mut r), x3];
    let m = wide(&mut r, count);
    let third = if k % 2 == 1 { own } else { data(&mut r) as u64 };
    let mm = [data(&mut r) as u64, count, data(&mut r) as u64, third];
    let g = std::array::from_fn(|_| mix(&mut r) as u32);
    Input { x, m, mm, g }
}

/// Where the memory operand is (tests_tcexec_fns' DATA window), 16-aligned.
const MEM: i64 = 0x40;
/// Set bytes (setb, setp, setz, sets, seto, then lahf's ah, after each of the three) at edi + 0x40.
const SET: u32 = 0x40;

/// The guest function: the form on (0, 1), (2, memory), (3, 3); after a compare, its flags.
fn body(f: &Form) -> Asm {
    let mut v = vec![f.ins(0, Ok(1))];
    v.push(if f.mem {
        f.ins(2, Err((Register::ESI, MEM)))
    } else {
        f.ins(2, Ok(1))
    });
    // The destination's own number: the same register when the classes match.
    v.push(f.ins(3, Ok(3)));
    let flags = f.sets_flags();
    case("", move |a| -> Result<(), IcedError> {
        for (n, i) in v.iter().enumerate() {
            if flags {
                // OF, SF and AF set before it: the compare clears them.
                a.mov(eax, 0x7fff_ffff)?;
                a.add(eax, 1)?;
            }
            a.add_instruction(*i)?;
            if flags {
                let at = edi + SET + 8 * n as u32;
                a.setb(byte_ptr(at))?;
                a.setp(byte_ptr(at + 1))?;
                a.setz(byte_ptr(at + 2))?;
                a.sets(byte_ptr(at + 3))?;
                a.seto(byte_ptr(at + 4))?;
                a.lahf()?;
                a.mov(byte_ptr(at + 5), ah)?;
            }
        }
        a.ret()
    })
    .1
}

struct Want {
    form: Form,
    reg: Native,
    mem: Option<Native>,
}

impl Want {
    /// The three results the host gives for a run's inputs, against the compiled run's end.
    fn check(&self, i: &Input, c: &Out) -> Vec<String> {
        let f = &self.form;
        // A general register source: ecx, or ebx in the (3, 3) run (the compiled run's g[1],
        // g[3]).
        let regs = |d: usize, s: u128, ms: u64, g: usize| Regs {
            d: i.x[d],
            s,
            md: i.mm[d],
            ms,
            a: if f.d == Class::Gpr { 0 } else { i.g[g] as u64 },
            flags: 0,
        };
        let runs = [
            (0, self.reg.run(regs(0, i.x[1], i.mm[1], 1)), "reg"),
            match &self.mem {
                Some(n) => (2, n.run(regs(2, i.m, i.m as u64, 1)), "mem"),
                None => (2, self.reg.run(regs(2, i.x[1], i.mm[1], 1)), "reg 2"),
            },
            (3, self.reg.run(regs(3, i.x[3], i.mm[3], 3)), "same"),
        ];
        let mut bad = Vec::new();
        for (n, (r, w, what)) in runs.into_iter().enumerate() {
            let s = if what == "mem" {
                i.m
            } else {
                i.x[[1, 1, 3][n]]
            };
            let inp = format!(
                "{:x}, {s:x} (mm {:x}, {:x})",
                i.x[r],
                i.mm[r],
                i.mm[[1, 1, 3][n]]
            );
            match f.d {
                Class::Xmm if !c.same(&c.xmm[r].to_le_bytes(), &w.d.to_le_bytes()) => {
                    bad.push(format!("{what}({inp}) {:x}, host {:x}", c.xmm[r], w.d))
                }
                Class::Mm if c.mmx[r] != w.md => {
                    bad.push(format!("{what}({inp}) {:x}, host {:x}", c.mmx[r], w.md))
                }
                Class::Gpr if c.regs[r] != w.a as u32 => {
                    bad.push(format!("{what}({inp}) {:x}, host {:x}", c.regs[r], w.a))
                }
                _ => {}
            }
            if f.sets_flags() {
                // out.mem starts at DATA; edi is DATA + 0x100.
                let at = 0x100 + SET as usize + 8 * n;
                let mut got: [u8; 6] = std::array::from_fn(|n| c.mem[at + n]);
                got[5] &= !0x10;
                let mut want = [0, 2, 6, 7, 11, 0].map(|b| (w.flags >> b & 1) as u8);
                // lahf's byte but for AF, which the runtime doesn't model (Flags).
                want[5] = w.flags as u8 & !0x10;
                if got != want {
                    bad.push(format!(
                        "{what}({inp}) CF PF ZF SF OF, ah {got:?}, host {want:?}"
                    ));
                }
            }
        }
        bad
    }
}

/// Each form (with each of its immediates) over `runs` inputs.
fn native(name: &str, forms: &[(Code, &[u8])], runs: usize) {
    native_with(name, forms, runs, input)
}

/// `native` with run k's inputs from `inp`.
fn native_with(name: &str, forms: &[(Code, &[u8])], runs: usize, inp: fn(usize) -> Input) {
    let mut page = Page::new();
    let mut want: HashMap<String, Want> = HashMap::new();
    let mut cases = Vec::new();
    for (code, imms) in forms {
        let one = [None];
        let some: Vec<Option<u8>> = imms.iter().map(|&i| Some(i)).collect();
        for &imm in if imms.is_empty() { &one[..] } else { &some } {
            let f = form(*code, imm);
            assert!(f.reg);
            cases.push(fun(&f.label(), body(&f), Vec::new()));
            let reg = Native::new(&mut page, &assemble(f.ins(0, Ok(1))));
            let mem = f
                .mem
                .then(|| Native::new(&mut page, &assemble(f.ins(0, Err((Register::EDI, 16))))));
            want.insert(f.label(), Want { form: f, reg, mem });
        }
    }
    let prep = |k: usize, ctx: &mut runtime::Context| inp(k).set(ctx);
    let oracle = |n: &str, k: usize, c: &Out, _: &Out| match want.get(n) {
        Some(w) => w.check(&inp(k), c),
        None => vec![format!("no form {n}")],
    };
    // The harness's code window holds a limited number of functions.
    let mut n = 0;
    while !cases.is_empty() {
        let rest = cases.split_off(cases.len().min(24));
        let some = std::mem::replace(&mut cases, rest);
        // The portable lowering, which wasm ships (issue 2872), and the one that uses x86-64's own
        // instructions.
        for native_sse in [false, true] {
            crate::tests_tcexec_fns::check_target(
                &format!("{name}_{n}{}", if native_sse { "_host" } else { "" }),
                &some,
                runs,
                &Hooks {
                    prep: &prep,
                    oracle: &oracle,
                },
                native_sse,
                |_| {},
            );
        }
        n += 1;
    }
}

const PRED: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7];

/// Group 1, and the single-precision forms lowered before it.
#[test]
fn tc_native_ps() {
    native(
        "tc_native_ps",
        &[
            (Divss_xmm_xmmm32, &[]),
            (Divps_xmm_xmmm128, &[]),
            (Sqrtss_xmm_xmmm32, &[]),
            (Sqrtps_xmm_xmmm128, &[]),
            (Addps_xmm_xmmm128, &[]),
            (Addss_xmm_xmmm32, &[]),
            (Subps_xmm_xmmm128, &[]),
            (Subss_xmm_xmmm32, &[]),
            (Mulps_xmm_xmmm128, &[]),
            (Mulss_xmm_xmmm32, &[]),
            (Minps_xmm_xmmm128, &[]),
            (Cmpss_xmm_xmmm32_imm8, PRED),
            (Haddps_xmm_xmmm128, &[]),
            (Hsubps_xmm_xmmm128, &[]),
        ],
        400,
    );
}

/// Run k's inputs for min and max: each ordered pair of eight values (zeros of both signs,
/// numbers, an infinity, NaNs of both kinds) as destination and source, in every lane; as
/// singles in runs 0-63, as doubles in the 64 after.
fn pair_input(k: usize) -> Input {
    const S: [u32; 8] = [
        0,
        0x8000_0000,
        0x3f80_0000,
        0xbf80_0000,
        0x7f80_0000,
        0x7fc0_0001,
        0x7f80_0005,
        0xffc0_1234,
    ];
    const D: [u64; 8] = [
        0,
        0x8000_0000_0000_0000,
        0x3ff0_0000_0000_0000,
        0xbff0_0000_0000_0000,
        0x7ff0_0000_0000_0000,
        0x7ff8_0000_0000_0001,
        0x7ff0_0000_2000_0005,
        0xfff8_dead_beef_0001,
    ];
    let v = |n: usize| -> u128 {
        if k % 128 < 64 {
            let s = S[n] as u128;
            s | s << 32 | s << 64 | s << 96
        } else {
            let d = D[n] as u128;
            d | d << 64
        }
    };
    let (d, s) = (v(k % 8), v(k / 8 % 8));
    Input {
        x: [d, s, d, s],
        m: s,
        ..input(k)
    }
}

/// min and max give the source when either operand is a NaN (of either kind, in either place)
/// or both are zeros (of either sign, in either order): every such pair, then the usual inputs.
#[test]
fn tc_native_min_max() {
    let forms: &[(Code, &[u8])] = &[
        (Minss_xmm_xmmm32, &[]),
        (Maxss_xmm_xmmm32, &[]),
        (Minps_xmm_xmmm128, &[]),
        (Maxps_xmm_xmmm128, &[]),
        (Minsd_xmm_xmmm64, &[]),
        (Maxsd_xmm_xmmm64, &[]),
        (Minpd_xmm_xmmm128, &[]),
        (Maxpd_xmm_xmmm128, &[]),
    ];
    native_with("tc_native_min_max_pairs", forms, 128, pair_input);
    native("tc_native_min_max", forms, 400);
}

/// The conversions to integers: truncated or rounded to nearest even, and 0x80000000 for a NaN
/// and for a value whose rounding is out of range (`F64S`, `F32S`: 2^31, 2^31 - 0.5 either way,
/// -2^31 - 0.5, -2^31 - 1, infinities, NaNs of both kinds).
#[test]
fn tc_native_to_integers() {
    native(
        "tc_native_to_integers",
        &[
            (Cvttss2si_r32_xmmm32, &[]),
            (Cvtss2si_r32_xmmm32, &[]),
            (Cvttsd2si_r32_xmmm64, &[]),
            (Cvtsd2si_r32_xmmm64, &[]),
            (Cvttps2dq_xmm_xmmm128, &[]),
            (Cvtps2dq_xmm_xmmm128, &[]),
            (Cvttpd2dq_xmm_xmmm128, &[]),
            (Cvtpd2dq_xmm_xmmm128, &[]),
        ],
        800,
    );
}

/// The shift counts: 0, 63, 64 and more, a low dword in range below a non-zero high one
/// (`COUNTS`), from a register, memory and the shifted register itself.
#[test]
fn tc_native_shifts() {
    native(
        "tc_native_shifts",
        &[
            (Psrlq_mm_mmm64, &[]),
            (Psrlq_xmm_xmmm128, &[]),
            (Psllq_mm_mmm64, &[]),
            (Psllq_xmm_xmmm128, &[]),
            (Psrlq_mm_imm8, &[0, 1, 31, 32, 33, 63, 64, 255]),
            (Psrlq_xmm_imm8, &[0, 1, 31, 32, 33, 63, 64, 255]),
            (Psrld_xmm_xmmm128, &[]),
            (Psraw_mm_mmm64, &[]),
        ],
        400,
    );
}

/// Group 3: doubles, conversions, the shuffles and the horizontal and alternating adds.
#[test]
fn tc_native_pd() {
    native(
        "tc_native_pd",
        &[
            (Addsubps_xmm_xmmm128, &[]),
            (Movsldup_xmm_xmmm128, &[]),
            (Movshdup_xmm_xmmm128, &[]),
            (Cvtdq2ps_xmm_xmmm128, &[]),
            (Ucomiss_xmm_xmmm32, &[]),
            (Comiss_xmm_xmmm32, &[]),
            (Cvtss2sd_xmm_xmmm32, &[]),
            (Cvtps2pd_xmm_xmmm64, &[]),
            (Cvtsd2ss_xmm_xmmm64, &[]),
            (Cvtpd2ps_xmm_xmmm128, &[]),
            (Cvtpd2dq_xmm_xmmm128, &[]),
            (Cvttpd2dq_xmm_xmmm128, &[]),
            (Addsubpd_xmm_xmmm128, &[]),
            (Haddpd_xmm_xmmm128, &[]),
            (Hsubpd_xmm_xmmm128, &[]),
            (Shufpd_xmm_xmmm128_imm8, &[0, 1, 2, 3, 0xfe]),
            (Movddup_xmm_xmmm64, &[]),
            (Cmpsd_xmm_xmmm64_imm8, PRED),
            (Cmppd_xmm_xmmm128_imm8, PRED),
            (Cvtdq2pd_xmm_xmmm64, &[]),
        ],
        800,
    );
}

/// Group 4: the packed integer forms, MMX and XMM.
#[test]
fn tc_native_packed() {
    let mut v: Vec<(Code, &[u8])> = Vec::new();
    for c in [
        Paddb_mm_mmm64,
        Paddb_xmm_xmmm128,
        Psubb_mm_mmm64,
        Psubb_xmm_xmmm128,
        Paddsb_mm_mmm64,
        Paddsb_xmm_xmmm128,
        Psubsb_mm_mmm64,
        Psubsb_xmm_xmmm128,
        Paddusb_mm_mmm64,
        Paddusb_xmm_xmmm128,
        Psubusb_mm_mmm64,
        Psubusb_xmm_xmmm128,
        Paddusw_mm_mmm64,
        Paddusw_xmm_xmmm128,
        Pavgb_mm_mmm64,
        Pavgb_xmm_xmmm128,
        Pavgw_mm_mmm64,
        Pavgw_xmm_xmmm128,
        Pminub_mm_mmm64,
        Pminub_xmm_xmmm128,
        Pmaxub_mm_mmm64,
        Pmaxub_xmm_xmmm128,
        Pcmpeqb_mm_mmm64,
        Pcmpeqb_xmm_xmmm128,
        Pcmpeqw_mm_mmm64,
        Pcmpeqw_xmm_xmmm128,
        Pcmpgtb_mm_mmm64,
        Pcmpgtb_xmm_xmmm128,
        Pcmpgtw_mm_mmm64,
        Pcmpgtw_xmm_xmmm128,
        Packsswb_mm_mmm64,
        Packsswb_xmm_xmmm128,
        Packuswb_mm_mmm64,
        Packuswb_xmm_xmmm128,
        Pmaddwd_mm_mmm64,
        Pmaddwd_xmm_xmmm128,
        Psadbw_mm_mmm64,
        Psadbw_xmm_xmmm128,
        Pcmpgtd_mm_mmm64,
        Pcmpgtd_xmm_xmmm128,
        Pmuludq_mm_mmm64,
        Pmuludq_xmm_xmmm128,
        Pcmpeqd_mm_mmm64,
        Pcmpeqd_xmm_xmmm128,
        Paddq_mm_mmm64,
        Paddq_xmm_xmmm128,
        Psubq_mm_mmm64,
        Psubq_xmm_xmmm128,
        Pmaxsw_mm_mmm64,
        Pmaxsw_xmm_xmmm128,
        Pminsw_mm_mmm64,
        Pminsw_xmm_xmmm128,
        Punpcklqdq_xmm_xmmm128,
        Punpckhqdq_xmm_xmmm128,
        Movdq2q_mm_xmm,
        Movq2dq_xmm_mm,
        Cvtpi2ps_xmm_mmm64,
        Pmovmskb_r32_mm,
        Pmovmskb_r32_xmm,
        Movmskps_r32_xmm,
        Movmskpd_r32_xmm,
    ] {
        v.push((c, &[]));
    }
    const SHUF: &[u8] = &[0x00, 0x1b, 0xe4, 0xb1, 0x4e, 0x93, 0x6c, 0xff];
    const BYTES: &[u8] = &[0, 1, 3, 4, 5, 7, 8, 11, 12, 13, 15, 16, 255];
    v.push((Pshufw_mm_mmm64_imm8, SHUF));
    v.push((Pshuflw_xmm_xmmm128_imm8, SHUF));
    v.push((Pshufhw_xmm_xmmm128_imm8, SHUF));
    v.push((Pslldq_xmm_imm8, BYTES));
    v.push((Psrldq_xmm_imm8, BYTES));
    v.push((Pextrw_r32_mm_imm8, &[0, 1, 2, 3, 6]));
    v.push((Pextrw_r32_xmm_imm8, &[0, 3, 5, 7, 14]));
    v.push((Pinsrw_mm_r32m16_imm8, &[0, 1, 2, 3, 6]));
    v.push((Pinsrw_xmm_r32m16_imm8, &[0, 3, 5, 7, 14]));
    native("tc_native_packed", &v, 400);
}

/// The word, dword and qword forms that tc keeps whole (ir::Packed::AddW .. SubQ with those of
/// `tc_native_packed`), the dword unpacks between them, and every shift by an immediate: 0, in
/// range, the last count in range, the first past it and beyond.
#[test]
fn tc_native_packed_words() {
    let mut v: Vec<(Code, &[u8])> = Vec::new();
    for c in [
        Paddw_mm_mmm64,
        Paddw_xmm_xmmm128,
        Psubw_mm_mmm64,
        Psubw_xmm_xmmm128,
        Paddsw_mm_mmm64,
        Paddsw_xmm_xmmm128,
        Psubsw_mm_mmm64,
        Psubsw_xmm_xmmm128,
        Psubusw_mm_mmm64,
        Psubusw_xmm_xmmm128,
        Packssdw_mm_mmm64,
        Packssdw_xmm_xmmm128,
        Punpckldq_mm_mmm32,
        Punpckldq_xmm_xmmm128,
        Punpckhdq_mm_mmm64,
        Punpckhdq_xmm_xmmm128,
        Punpcklbw_mm_mmm32,
        Punpcklwd_mm_mmm32,
        Punpckhbw_mm_mmm64,
        Punpckhwd_mm_mmm64,
        Pmullw_mm_mmm64,
        Pmullw_xmm_xmmm128,
        Pmulhw_mm_mmm64,
        Pmulhuw_mm_mmm64,
        Paddd_mm_mmm64,
        Psubd_mm_mmm64,
    ] {
        v.push((c, &[]));
    }
    const BY: &[u8] = &[0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 255];
    for c in [
        Psllw_mm_imm8,
        Psllw_xmm_imm8,
        Psrlw_mm_imm8,
        Psrlw_xmm_imm8,
        Psraw_mm_imm8,
        Psraw_xmm_imm8,
        Pslld_mm_imm8,
        Pslld_xmm_imm8,
        Psrld_mm_imm8,
        Psrld_xmm_imm8,
        Psrad_mm_imm8,
        Psrad_xmm_imm8,
        Psllq_mm_imm8,
        Psllq_xmm_imm8,
        Psrlq_mm_imm8,
        Psrlq_xmm_imm8,
    ] {
        v.push((c, BY));
    }
    native("tc_native_packed_words", &v, 160);
}

/// Every shift by a count in a register or in memory, each count of `COUNTS` (0, in range,
/// the last in range, the first past it, 64 and more, a low word or dword in range below
/// non-zero bits, the top bit) against words, bytes and random bits (`shift_input`).
#[test]
fn tc_native_shift_counts() {
    let v: Vec<(Code, &[u8])> = [
        Psllw_mm_mmm64,
        Psllw_xmm_xmmm128,
        Psrlw_mm_mmm64,
        Psrlw_xmm_xmmm128,
        Psraw_mm_mmm64,
        Psraw_xmm_xmmm128,
        Pslld_mm_mmm64,
        Pslld_xmm_xmmm128,
        Psrld_mm_mmm64,
        Psrld_xmm_xmmm128,
        Psrad_mm_mmm64,
        Psrad_xmm_xmmm128,
        Psllq_mm_mmm64,
        Psllq_xmm_xmmm128,
        Psrlq_mm_mmm64,
        Psrlq_xmm_xmmm128,
    ]
    .into_iter()
    .map(|c| (c, &[][..]))
    .collect();
    native_with("tc_native_shift_counts", &v, 456, shift_input);
}

/// A chain of the word, dword and qword forms (a pixel blend and a colour row: unpack,
/// multiply, add, shift, pack) is one vector operation each in tc's module, and no word is
/// cut out of a dword lane with a shift or a mask between them. Its values against the
/// interpreter's, on `input`'s and on `shift_input`'s (mm1 a count).
#[test]
fn tc_packed_words_whole() {
    let chain = || {
        case("", |a| -> Result<(), IcedError> {
            a.movq(mm0, qword_ptr(esi + MEM))?;
            a.punpcklbw(mm0, mm1)?;
            a.pmullw(mm0, mm2)?;
            a.punpcklwd(mm0, dword_ptr(esi + MEM + 4))?;
            a.paddw(mm0, mm3)?;
            a.psrlw(mm0, 8)?;
            a.psubw(mm0, mm2)?;
            a.paddsw(mm0, mm3)?;
            a.psubsw(mm0, mm2)?;
            a.psubusw(mm0, mm1)?;
            a.pmaxsw(mm0, mm2)?;
            a.pminsw(mm0, mm3)?;
            a.psllw(mm0, mm1)?;
            a.psraw(mm0, 3)?;
            a.pmaddwd(mm0, mm2)?;
            a.psrad(mm0, 3)?;
            a.pslld(mm0, 1)?;
            a.psrld(mm0, mm1)?;
            a.packssdw(mm0, mm3)?;
            a.pcmpgtd(mm0, mm2)?;
            a.pcmpeqd(mm0, mm3)?;
            a.paddq(mm0, mm1)?;
            a.psubq(mm0, mm2)?;
            a.psllq(mm0, 5)?;
            a.psrlq(mm0, 3)?;
            a.packuswb(mm0, mm1)?;
            a.movq(qword_ptr(esi + MEM + 8), mm0)?;
            a.ret()
        })
        .1
    };
    let whole = [
        "shufflevector <8 x i8>",
        "shufflevector <4 x i16>",
        "mul <4 x i16>",
        "add <4 x i16>",
        "lshr <4 x i16>",
        "sub <4 x i16>",
        "@llvm.sadd.sat.v4i16(",
        "@llvm.ssub.sat.v4i16(",
        "@llvm.usub.sat.v4i16(",
        "@llvm.smax.v4i16(",
        "@llvm.smin.v4i16(",
        "shl <4 x i16>",
        "ashr <4 x i16>",
        "ashr <2 x i32>",
        "shl <2 x i32>",
        "lshr <2 x i32>",
        "@llvm.smin.v4i32(",
        "icmp sgt <2 x i32>",
        "icmp eq <2 x i32>",
        "add <1 x i64>",
        "sub <1 x i64>",
        "shl <1 x i64>",
        "lshr <1 x i64>",
    ];
    for (name, inp) in [
        ("tc_packed_words_whole", input as fn(usize) -> Input),
        ("tc_packed_words_whole_counts", shift_input),
    ] {
        let prep = |k: usize, ctx: &mut runtime::Context| inp(k).set(ctx);
        crate::tests_tcexec_fns::check_ir(
            name,
            vec![fun("chain", chain(), Vec::new())],
            200,
            &Hooks {
                prep: &prep,
                oracle: &|_, _, _, _| Vec::new(),
            },
            |ll| {
                let code: Vec<&str> = ll.split("\ndefine ").skip(1).collect();
                let code = code.join("\n");
                for w in whole {
                    assert!(code.contains(w), "no {w} in:\n{code}");
                }
                assert_eq!(on_the_lanes(&code), None, "{code}");
            },
        );
    }
}

/// The first line of `code` that takes a word out of a 32-bit lane or puts one into it (a
/// shift by 16, a mask of the low 16 bits): what a word form that isn't kept whole is made of.
/// Other 32-bit shifts (an address, a count) are not it.
fn on_the_lanes(code: &str) -> Option<&str> {
    code.lines().find(|l| {
        [" = lshr i32 ", " = shl i32 ", " = ashr i32 "]
            .iter()
            .any(|o| l.contains(o))
            && l.ends_with(", 16")
            || l.contains(" = and i32 ") && l.ends_with(", 65535")
    })
}

/// The browser JIT's wasm back end has no `ir::Op::Packed` (wasm.rs: tc only, it panics on
/// one). The word, dword and qword forms tc keeps whole stay on the lanes in a JIT region, or
/// fall back, and give the interpreter's results there.
#[test]
fn jit_packed_words_stay_on_the_lanes() {
    crate::tests_exec::check(
        vec![case("mmx words", |a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.punpcklbw(mm0, mm1)?;
            a.pmullw(mm0, mm2)?;
            a.punpcklwd(mm0, dword_ptr(esi + 4))?;
            a.paddw(mm0, mm3)?;
            a.psrlw(mm0, 8)?;
            a.psubw(mm0, mm2)?;
            a.paddsw(mm0, mm3)?;
            a.psubsw(mm0, mm2)?;
            a.psubusw(mm0, mm1)?;
            a.pmaxsw(mm0, mm2)?;
            a.pminsw(mm0, mm3)?;
            a.psllw(mm0, mm1)?;
            a.psraw(mm0, 3)?;
            a.pmaddwd(mm0, mm2)?;
            a.psrad(mm0, 3)?;
            a.pslld(mm0, 1)?;
            a.psrld(mm0, mm1)?;
            a.packssdw(mm0, mm3)?;
            a.pcmpgtd(mm0, mm2)?;
            a.pcmpeqd(mm0, mm3)?;
            a.paddq(mm0, mm1)?;
            a.psubq(mm0, mm2)?;
            a.psllq(mm0, 5)?;
            a.psrlq(mm0, 3)?;
            a.packuswb(mm0, mm1)?;
            a.movq(qword_ptr(edi + 8), mm0)?;
            a.movd(eax, mm0)?;
            a.ret()
        })],
        false,
    );
}

/// The XMM forms of `tc_packed_words_whole`'s chain are one vector operation each as well, with
/// a register as its own source where that stays whole (paddw, psllw, paddq), and their values
/// are the interpreter's on `input`'s and `shift_input`'s (xmm1 a count).
#[test]
fn tc_packed_words_whole_xmm() {
    let chain = || {
        case("", |a| -> Result<(), IcedError> {
            a.movdqu(xmm0, xmmword_ptr(esi + MEM))?;
            a.paddw(xmm0, xmm2)?;
            a.psubw(xmm0, xmm3)?;
            a.paddsw(xmm0, xmm2)?;
            a.psubsw(xmm0, xmm3)?;
            a.psubusw(xmm0, xmm2)?;
            a.pmaxsw(xmm0, xmm3)?;
            a.pminsw(xmm0, xmm2)?;
            a.paddw(xmm0, xmm0)?;
            a.psllw(xmm0, xmm1)?;
            a.psrlw(xmm0, xmm1)?;
            a.psraw(xmm0, xmm1)?;
            a.psraw(xmm0, 3)?;
            a.pslld(xmm0, 1)?;
            a.psrld(xmm0, xmm1)?;
            a.psrad(xmm0, xmm1)?;
            a.pslld(xmm0, xmm1)?;
            a.packssdw(xmm0, xmm3)?;
            a.pcmpgtd(xmm0, xmm2)?;
            a.pcmpeqd(xmm0, xmm3)?;
            a.paddq(xmm0, xmm2)?;
            a.psubq(xmm0, xmm3)?;
            a.paddq(xmm0, xmm0)?;
            a.psllq(xmm0, 5)?;
            a.psrlq(xmm0, 3)?;
            a.psllq(xmm0, xmm1)?;
            a.psrlq(xmm0, xmm1)?;
            // A register shifted by itself: its count is its own low qword.
            a.psllw(xmm2, xmm2)?;
            a.psrad(xmm3, xmm3)?;
            a.movdqu(xmmword_ptr(esi + MEM), xmm0)?;
            a.ret()
        })
        .1
    };
    let whole = [
        "add <8 x i16>",
        "sub <8 x i16>",
        "@llvm.sadd.sat.v8i16(",
        "@llvm.ssub.sat.v8i16(",
        "@llvm.usub.sat.v8i16(",
        "@llvm.smax.v8i16(",
        "@llvm.smin.v8i16(",
        "shl <8 x i16>",
        "lshr <8 x i16>",
        "ashr <8 x i16>",
        "shl <4 x i32>",
        "lshr <4 x i32>",
        "ashr <4 x i32>",
        "@llvm.smin.v8i32(",
        "@llvm.smax.v8i32(",
        "icmp sgt <4 x i32>",
        "icmp eq <4 x i32>",
        "add <2 x i64>",
        "sub <2 x i64>",
        "shl <2 x i64>",
        "lshr <2 x i64>",
    ];
    for (name, inp) in [
        ("tc_packed_words_whole_xmm", input as fn(usize) -> Input),
        ("tc_packed_words_whole_xmm_counts", shift_input),
    ] {
        let prep = |k: usize, ctx: &mut runtime::Context| inp(k).set(ctx);
        crate::tests_tcexec_fns::check_ir(
            name,
            vec![fun("chain", chain(), Vec::new())],
            228,
            &Hooks {
                prep: &prep,
                oracle: &|_, _, _, _| Vec::new(),
            },
            |ll| {
                let code: Vec<&str> = ll.split("\ndefine ").skip(1).collect();
                let code = code.join("\n");
                for w in whole {
                    assert!(code.contains(w), "no {w} in:\n{code}");
                }
                assert_eq!(on_the_lanes(&code), None, "{code}");
            },
        );
    }
}

/// The MMX low unpacks read 32 bits of a memory source (punpcklbw, punpcklwd, punpckldq mm,
/// m32), whole or not: no load of guest memory in the module is wider.
#[test]
fn tc_packed_low_unpack_reads_a_dword() {
    let f = case("", |a| -> Result<(), IcedError> {
        a.punpcklbw(mm0, dword_ptr(esi + MEM))?;
        a.punpcklwd(mm1, dword_ptr(esi + MEM + 4))?;
        a.punpckldq(mm2, dword_ptr(esi + MEM + 8))?;
        a.paddw(mm0, mm1)?;
        a.paddd(mm0, mm2)?;
        a.movd(eax, mm0)?;
        a.ret()
    })
    .1;
    let prep = |k: usize, ctx: &mut runtime::Context| input(k).set(ctx);
    crate::tests_tcexec_fns::check_ir(
        "tc_packed_low_unpack_reads_a_dword",
        vec![fun("unpack", f, Vec::new())],
        64,
        &Hooks {
            prep: &prep,
            oracle: &|_, _, _, _| Vec::new(),
        },
        |ll| {
            let code: Vec<&str> = ll.split("\ndefine ").skip(1).collect();
            let code = code.join("\n");
            // Guest memory is read unaligned; the state's own fields are not. The three
            // sources at least (and whatever the return reads).
            let guest: Vec<&str> = code
                .lines()
                .filter(|l| l.contains(" = load ") && l.contains(", align 1"))
                .collect();
            assert!(guest.len() >= 3, "{guest:#?}\n{code}");
            for l in guest {
                assert!(l.contains(" = load i32, "), "{l}\n{code}");
            }
        },
    );
}

/// A one-block loop of the forms kept whole, over a buffer, one to six trips: with an XMM form
/// in it such a loop gets the entry of the packed float loops (llvm.rs `primary_entry`) and,
/// in the x86-64 module, their paired trips (`unroll_packed`), which the MMX one does not. Both
/// against the interpreter, as the portable module and as the x86-64 one.
#[test]
fn tc_packed_words_loop() {
    let wide = || {
        case("", |a| -> Result<(), IcedError> {
            let mut top = a.create_label();
            a.xor(eax, eax)?;
            a.set_label(&mut top)?;
            a.movdqu(xmm0, xmmword_ptr(esi + ecx * 8 + MEM - 8))?;
            a.paddw(xmm0, xmm1)?;
            a.psubusw(xmm0, xmm2)?;
            a.psrlq(xmm0, 3)?;
            a.paddq(xmm1, xmm0)?;
            a.psllw(xmm0, 2)?;
            a.movdqu(xmmword_ptr(esi + ecx * 8 + MEM - 8), xmm0)?;
            a.add(eax, 3)?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.movdqu(xmmword_ptr(esi + MEM + 0x40), xmm1)?;
            a.ret()
        })
        .1
    };
    let narrow = || {
        case("", |a| -> Result<(), IcedError> {
            let mut top = a.create_label();
            a.xor(eax, eax)?;
            a.set_label(&mut top)?;
            a.movq(mm0, qword_ptr(esi + ecx * 4 + MEM - 4))?;
            a.punpcklbw(mm0, dword_ptr(esi + ecx * 4 + MEM))?;
            a.paddsw(mm0, mm1)?;
            a.psraw(mm0, 1)?;
            a.paddq(mm1, mm0)?;
            a.packssdw(mm0, mm2)?;
            a.movq(qword_ptr(esi + ecx * 4 + MEM - 4), mm0)?;
            a.add(eax, 3)?;
            a.dec(ecx)?;
            a.jnz(top)?;
            a.movq(qword_ptr(esi + MEM + 0x40), mm1)?;
            a.ret()
        })
        .1
    };
    let prep = |k: usize, ctx: &mut runtime::Context| {
        input(k).set(ctx);
        let at = ctx.cpu.regs.esi + MEM as u32;
        let mut r = k as u64;
        for b in 0..10 {
            ctx.memory.write::<u64>(at + 8 * b, mix(&mut r));
        }
        ctx.cpu.regs.ecx = 1 + k as u32 % 6;
    };
    for native in [false, cfg!(target_arch = "x86_64")] {
        crate::tests_tcexec_fns::check_target(
            "tc_packed_words_loop",
            vec![
                fun("xmm", wide(), Vec::new()),
                fun("mmx", narrow(), Vec::new()),
            ],
            96,
            &Hooks {
                prep: &prep,
                oracle: &|_, _, _, _| Vec::new(),
            },
            native,
            |ll| {
                for w in ["add <8 x i16>", "lshr <2 x i64>", "@llvm.sadd.sat.v4i16("] {
                    assert!(ll.contains(w), "no {w} in:\n{ll}");
                }
                // The XMM loop's own entry in both modules, and its back edge marked for
                // paired trips in the x86-64 one only; neither for the MMX loop.
                let entries = ll.matches("%primary = icmp eq i32 %pc_in").count();
                assert_eq!(entries, 1, "{ll}");
                let paired = ll.matches(", !llvm.loop !6\n").count();
                assert_eq!(paired, native as usize, "{ll}");
            },
        );
    }
}

/// Every SSE, SSE2, SSE3, MMX and x87 form a 32-bit program can hold is lowered (ticket 2421's
/// "done means lowered").
#[test]
fn tc_vector_forms_lowered() {
    use iced_x86::{CpuidFeature as F, EncodingKind, OpCodeOperandKind as K, OpKind};
    let mut bad = Vec::new();
    for code in Code::values() {
        let info = code.op_code();
        if !info.is_instruction() || info.encoding() != EncodingKind::Legacy || !info.mode32() {
            continue;
        }
        // fstcw, fstsw, finit, fclex, feni, fdisi: iced's encoder forms with fwait (9b) in
        // front; its decoder reads the 9b as its own Wait, then the fn- form, so no decoded
        // program holds them.
        if info.fwait() {
            continue;
        }
        if !code
            .cpuid_features()
            .iter()
            .any(|f| matches!(f, F::MMX | F::SSE | F::SSE2 | F::SSE3 | F::FPU | F::FXSR))
        {
            continue;
        }
        // Memory where the form allows it, then registers.
        for mem in [true, false] {
            let mut i = Instruction::default();
            i.set_code(code);
            i.set_memory_base(Register::ESI);
            let mut has_mem = false;
            let mut known = true;
            for (n, k) in info.op_kinds().iter().enumerate() {
                let n = n as u32;
                let r = match k {
                    K::mem => None,
                    K::seg_rDI => {
                        i.set_op_kind(n, OpKind::MemorySegEDI);
                        continue;
                    }
                    K::xmm_or_mem | K::mm_or_mem | K::r32_or_mem | K::r16_or_mem if mem => None,
                    K::xmm_reg | K::xmm_rm | K::xmm_or_mem => Some(Register::XMM1),
                    K::mm_reg | K::mm_rm | K::mm_or_mem => Some(Register::MM1),
                    K::r32_reg | K::r32_rm | K::r32_or_mem | K::r32_opcode => Some(Register::ECX),
                    K::r16_reg | K::r16_rm | K::r16_or_mem => Some(Register::CX),
                    K::ax => Some(Register::AX),
                    K::st0 => Some(Register::ST0),
                    K::sti_opcode => Some(Register::ST1),
                    K::imm8 => {
                        i.set_op_kind(n, OpKind::Immediate8);
                        continue;
                    }
                    _ => {
                        known = false;
                        continue;
                    }
                };
                match r {
                    Some(r) => {
                        i.set_op_kind(n, OpKind::Register);
                        i.set_op_register(n, r);
                    }
                    None => {
                        has_mem = true;
                        i.set_op_kind(n, OpKind::Memory);
                    }
                }
            }
            // A memory-only form, the memory pass's already; a register-free one, only here.
            if mem != has_mem {
                continue;
            }
            if !known {
                bad.push(format!("{code:?}: operand kinds {:?}", info.op_kinds()));
            } else if !crate::front::supported(&i) {
                bad.push(format!("{code:?} {}", if mem { "mem" } else { "reg" }));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} not lowered:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// movntps, movntpd and movntdq store their register's 16 bytes, lddqu loads 16 from an
/// unaligned address, and ldmxcsr of the reset value changes nothing (Intel SDM vol. 2A LDDQU,
/// LDMXCSR, 2B MOVNTPS).
#[test]
fn tc_native_memory_moves() {
    let f = case("", |a| -> Result<(), IcedError> {
        a.movntps(xmmword_ptr(edi + 0x40), xmm0)?;
        a.movntpd(xmmword_ptr(edi + 0x50), xmm1)?;
        a.movntdq(xmmword_ptr(edi + 0x60), xmm2)?;
        a.movups(xmmword_ptr(edi + 0x81), xmm1)?;
        a.lddqu(xmm3, xmmword_ptr(edi + 0x81))?;
        a.mov(dword_ptr(edi + 0x30), 0x1f80)?;
        a.ldmxcsr(dword_ptr(edi + 0x30))?;
        a.ret()
    })
    .1;
    let prep = |k: usize, ctx: &mut runtime::Context| {
        ctx.cpu64.xmm[..4].copy_from_slice(&input(k).x);
    };
    let oracle = |_: &str, k: usize, c: &Out, _: &Out| {
        let i = input(k);
        let mut bad = Vec::new();
        for (n, at) in [0x140, 0x150, 0x160].into_iter().enumerate() {
            if c.mem[at..at + 16] != i.x[n].to_le_bytes() {
                bad.push(format!(
                    "store {n}: {:x?}, want {:x}",
                    &c.mem[at..at + 16],
                    i.x[n]
                ));
            }
        }
        if c.xmm[..4] != [i.x[0], i.x[1], i.x[2], i.x[1]] {
            bad.push(format!("registers {:x?}", &c.xmm[..4]));
        }
        bad
    };
    check_hooked(
        "tc_native_memory_moves",
        vec![fun("memory moves", f, Vec::new())],
        40,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}

/// The host running a whole guest function: 32-bit code that addresses memory only as
/// [esi + n] (the 0x100 bytes it reads) and [edi + n] (the 0x100 it writes), uses no other
/// registers than eax, ecx, edx, xmm, mm and the x87's, and has no stack, inc/dec r32 or
/// absolute addresses, means the same in 64-bit code.
struct Whole(unsafe extern "C" fn(*mut u8, *mut u8));

impl Whole {
    fn new(page: &mut Page, body: &Asm) -> Whole {
        let mut a = CodeAssembler::new(32).unwrap();
        body(&mut a).unwrap();
        let mut c = vec![
            0x48, 0x87, 0xf7, // xchg rdi, rsi (the arguments are (out, in))
        ];
        c.extend(a.assemble(0).unwrap());
        // SAFETY: a SysV function of two pointers (the code's contract above); it ends in ret,
        // with the x87 stack empty and mm unused or emms run.
        Whole(unsafe {
            std::mem::transmute::<*const u8, unsafe extern "C" fn(*mut u8, *mut u8)>(page.put(&c))
        })
    }

    /// The 0x200 bytes at DATA after a run on `win`.
    fn run(&self, win: [u8; 0x200]) -> [u8; 0x200] {
        /// As DATA is aligned: fxrstor needs that.
        #[repr(align(16))]
        struct Aligned([u8; 0x200]);
        let mut win = Aligned(win);
        let p = win.0.as_mut_ptr();
        // `new` swaps them: rdi = the input's address on entry, rsi = the output's.
        // SAFETY: both halves are 0x100 bytes of `win`.
        unsafe { (self.0)(p, p.add(0x100)) };
        win.0
    }
}

/// Functions of [esi + 0..0xff] into [edi + 0..0xff] as `Whole` runs them: the window after the
/// compiled run and the interpreter's against the host's. `fill` makes run k's input.
pub(crate) fn whole(
    name: &str,
    cases: Vec<(String, Asm)>,
    fill: &dyn Fn(usize) -> [u8; 0x100],
    runs: usize,
    x87: bool,
) {
    let mut page = Page::new();
    let host: HashMap<String, Whole> = cases
        .iter()
        .map(|(n, a)| (n.clone(), Whole::new(&mut page, a)))
        .collect();
    let win = |k: usize| {
        let mut w = [0u8; 0x200];
        w[..0x100].copy_from_slice(&fill(k));
        w
    };
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let at = ctx.cpu.regs.esi;
        for (o, b) in win(k).into_iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, b);
        }
    };
    let oracle = |n: &str, k: usize, c: &Out, _: &Out| {
        let Some(h) = host.get(n) else {
            return vec![format!("no case {n}")];
        };
        let w = h.run(win(k));
        let mut bad = Vec::new();
        for o in (0x100..0x200).step_by(8) {
            let widths = c.plain_fp | if x87 { 4 | 8 } else { 0 };
            if first_apart(&c.mem[o..o + 8], &w[o..o + 8], widths).is_some() {
                bad.push(format!(
                    "[edi+{:#x}] {:02x?}, host {:02x?} (input {:02x?})",
                    o - 0x100,
                    &c.mem[o..o + 8],
                    &w[o..o + 8],
                    &fill(k)[..0x20]
                ));
            }
        }
        bad
    };
    let cases: Vec<_> = cases
        .into_iter()
        .map(|(n, a)| fun(&n, a, Vec::new()))
        .collect();
    let hooks = Hooks {
        prep: &prep,
        oracle: &oracle,
    };
    for (n, group) in cases.chunks(24).enumerate() {
        check_target(&format!("{name}_{n}"), group, runs, &hooks, false, |_| {});
    }
}

/// Four doubles at [esi], flag bytes at [esi + 0x20], integers after them: x87 inputs.
fn x87_input(k: usize) -> [u8; 0x100] {
    let mut r = 0x87 ^ (k as u64) << 24;
    let mut b = [0u8; 0x100];
    for n in 0..4 {
        let v = match mix(&mut r) % 4 {
            0 => mix(&mut r),
            // Beside its neighbour's value: equal operands, and ones apart in the last bit.
            1 if n > 0 => {
                let p = u64::from_le_bytes(b[8 * n - 8..8 * n].try_into().unwrap());
                p ^ (mix(&mut r) % 3)
            }
            _ => F64S[(mix(&mut r) % 24) as usize],
        };
        b[8 * n..8 * n + 8].copy_from_slice(&v.to_le_bytes());
    }
    for n in 4..32 {
        let v = mix(&mut r);
        b[8 * n..8 * n + 8].copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// Three doubles pushed, the flags all set (OF by an add, the rest by sahf), `op`, the flags to
/// [edi], and the stack popped to memory (a value and the depth go to `pops` doubles).
fn x87_flags(
    name: String,
    pops: u32,
    op: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static,
) -> (String, Asm) {
    case(name, move |a| {
        a.fninit()?;
        a.fld(qword_ptr(esi + 0x10))?;
        a.fld(qword_ptr(esi + 8))?;
        a.fld(qword_ptr(esi))?;
        a.mov(eax, 0x7fff_ffff)?;
        a.add(eax, 1)?;
        a.mov(ah, byte_ptr(esi + 0x20))?;
        a.sahf()?;
        op(a)?;
        a.seto(byte_ptr(edi + 1))?;
        a.lahf()?;
        // AF isn't modelled (runtime Flags).
        a.and(ah, !0x10)?;
        a.mov(byte_ptr(edi), ah)?;
        for n in 0..pops {
            a.fstp(qword_ptr(edi + 8 + 8 * n))?;
        }
        a.ret()
    })
}

/// Group 2's compares and moves: fcomi, fucomi (and popping) of st(1), st(2) and st(0) itself;
/// each fcmovcc on every flag combination sahf can set.
#[test]
fn tc_native_fcomi_fcmov() {
    let mut v = Vec::new();
    for i in 0..3 {
        let st = [st0, st1, st2][i];
        v.push(x87_flags(format!("fcomi {i}"), 3, move |a| {
            a.fcomi(st0, st)
        }));
        v.push(x87_flags(format!("fucomi {i}"), 3, move |a| {
            a.fucomi(st0, st)
        }));
        v.push(x87_flags(format!("fcomip {i}"), 2, move |a| {
            a.fcomip(st0, st)
        }));
        v.push(x87_flags(format!("fucomip {i}"), 2, move |a| {
            a.fucomip(st0, st)
        }));
        v.push(x87_flags(format!("fcmovb {i}"), 3, move |a| {
            a.fcmovb(st0, st)
        }));
        v.push(x87_flags(format!("fcmove {i}"), 3, move |a| {
            a.fcmove(st0, st)
        }));
        v.push(x87_flags(format!("fcmovbe {i}"), 3, move |a| {
            a.fcmovbe(st0, st)
        }));
        v.push(x87_flags(format!("fcmovu {i}"), 3, move |a| {
            a.fcmovu(st0, st)
        }));
        v.push(x87_flags(format!("fcmovnb {i}"), 3, move |a| {
            a.fcmovnb(st0, st)
        }));
        v.push(x87_flags(format!("fcmovne {i}"), 3, move |a| {
            a.fcmovne(st0, st)
        }));
        v.push(x87_flags(format!("fcmovnbe {i}"), 3, move |a| {
            a.fcmovnbe(st0, st)
        }));
        v.push(x87_flags(format!("fcmovnu {i}"), 3, move |a| {
            a.fcmovnu(st0, st)
        }));
    }
    whole("tc_native_fcomi_fcmov", v, &x87_input, 400, true);
}

/// Integers and halves the conversions round, saturate or refuse: fisttp's input.
fn fisttp_input(k: usize) -> [u8; 0x100] {
    let mut b = x87_input(k);
    let mut r = 0xf1 ^ (k as u64) << 24;
    if !k.is_multiple_of(3) {
        // A signed value of up to 66 bits with a fraction.
        let e = (mix(&mut r) % 67) as i32 - 2;
        let v = (mix(&mut r) as i64 as f64) * 2f64.powi(e - 63);
        b[..8].copy_from_slice(&v.to_le_bytes());
    }
    b
}

#[test]
fn tc_native_control_word() {
    let code = case("fldcw reserved bits", |a| {
        a.fninit()?;
        a.fldcw(word_ptr(esi))?;
        a.fnstcw(word_ptr(edi))?;
        a.fninit()?;
        a.ret()
    });
    // Test each bit independently and the low-seven-bit test used by
    // the VC runtime after requesting double precision with 0x023f.
    let mut words = vec![0u16, 0xffff, 0x023f, 0x027f, 0x0c3f];
    words.extend((0..16).map(|bit| 1u16 << bit));
    whole(
        "tc_native_control_word",
        vec![code],
        &|k| {
            let mut bytes = [0; 0x100];
            bytes[..2].copy_from_slice(&words[k].to_le_bytes());
            bytes
        },
        words.len(),
        false,
    );
}

/// The bits of a control word loaded from an image: fldenv, frstor and fxrstor keep the reserved
/// ones as fldcw does, whatever the runtime's PC force. fxrstor's 512 bytes are all of [esi]'s and
/// [edi]'s: of the latter it reads XMM registers, 0 here, and bytes the processor ignores.
#[test]
fn tc_native_image_control_word() {
    type Load = fn(&mut CodeAssembler) -> Result<(), IcedError>;
    let loads: [(&str, Load); 6] = [
        ("fldcw", |a| a.fldcw(word_ptr(esi))),
        ("fldenv", |a| a.fldenv(ptr(esi))),
        ("frstor", |a| a.frstor(ptr(esi))),
        // o16 fldenv [esi+0x7f], o16 frstor [esi+0x7f].
        ("fldenv, 14 bytes", |a| a.db(&[0x66, 0xd9, 0x66, 0x7f])),
        ("frstor, 94 bytes", |a| a.db(&[0x66, 0xdd, 0x66, 0x7f])),
        ("fxrstor", |a| a.fxrstor(ptr(esi))),
    ];
    let mut words = vec![0u16, 0xffff, 0x023f, 0x027f, 0x0c3f];
    words.extend((0..16).map(|bit| 1u16 << bit));
    // The status word 0 and an empty stack for each: no exception is pending, so clearing its
    // mask raises none.
    let fill = |k: usize| {
        let word: [u8; 2] = words[k].to_le_bytes();
        let mut b = [0u8; 0x100];
        // The 28-byte environment, and fxrstor's: its tags are the byte at 4, MXCSR's at 24.
        b[..2].copy_from_slice(&word);
        b[8..10].fill(0xff);
        b[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        b[0x7f..0x81].copy_from_slice(&word);
        b[0x83..0x85].fill(0xff);
        b
    };
    for honoured in [false, true] {
        let _pc = crate::tests_exec::pc_scope(honoured);
        let cases = loads.map(|(name, load)| {
            case(name, move |a| {
                a.fninit()?;
                load(a)?;
                a.fnstcw(word_ptr(edi))?;
                a.fninit()?;
                a.ret()
            })
        });
        let name = format!("tc_native_image_control_word_{honoured}");
        whole(&name, cases.into(), &fill, words.len(), false);
    }
}

/// fisttp to 16, 32 and 64 bits, under every rounding control (it truncates by all of them and
/// leaves the control word alone); fninit's control word; ffree and fincstp after it.
#[test]
fn tc_native_fisttp_fninit() {
    let mut v = Vec::new();
    for rc in 0..4u32 {
        let cw = 0x027f | rc << 10;
        let with = move |a: &mut CodeAssembler| -> Result<(), IcedError> {
            a.fninit()?;
            a.mov(dword_ptr(edi + 0x40), cw)?;
            a.fldcw(word_ptr(edi + 0x40))?;
            a.fld(qword_ptr(esi))
        };
        v.push(case(format!("fisttp m16 rc {rc}"), move |a| {
            with(a)?;
            a.fisttp(word_ptr(edi))?;
            a.fnstcw(word_ptr(edi + 0x10))?;
            a.ret()
        }));
        v.push(case(format!("fisttp m32 rc {rc}"), move |a| {
            with(a)?;
            a.fisttp(dword_ptr(edi))?;
            a.fnstcw(word_ptr(edi + 0x10))?;
            a.ret()
        }));
        v.push(case(format!("fisttp m64 rc {rc}"), move |a| {
            with(a)?;
            a.fisttp(qword_ptr(edi))?;
            a.fnstcw(word_ptr(edi + 0x10))?;
            a.ret()
        }));
    }
    v.push(case("fninit", |a| {
        a.fninit()?;
        a.fld(qword_ptr(esi))?;
        a.fninit()?;
        a.fnstcw(word_ptr(edi))?;
        a.fnstsw(word_ptr(edi + 2))?;
        a.ret()
    }));
    v.push(case("ffree st(0); fincstp", |a| {
        a.fninit()?;
        a.fld(qword_ptr(esi + 8))?;
        a.fld(qword_ptr(esi))?;
        a.ffree(st0)?;
        a.fincstp()?;
        a.fstp(qword_ptr(edi))?;
        a.ret()
    }));
    whole("tc_native_fisttp_fninit", v, &fisttp_input, 600, true);
}

/// Group 1's x87 ops on the host: fprem and fprem1 with their condition codes (the loop and one
/// step), fxam of each class.
#[test]
fn tc_native_fprem_fxam() {
    let step = |one: bool| {
        move |a: &mut CodeAssembler| -> Result<(), IcedError> {
            a.fninit()?;
            a.fld(qword_ptr(esi + 8))?;
            a.fld(qword_ptr(esi))?;
            if one {
                a.fprem1()?
            } else {
                a.fprem()?
            }
            a.fnstsw(ax)?;
            a.and(eax, 0x4700)?;
            a.mov(dword_ptr(edi), eax)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.fstp(qword_ptr(edi + 0x10))?;
            a.ret()
        }
    };
    let v = vec![
        case("fprem", step(false)),
        case("fprem1", step(true)),
        case("fxam", |a| {
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fxam()?;
            a.fnstsw(ax)?;
            a.and(eax, 0x4700)?;
            a.mov(dword_ptr(edi), eax)?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
    ];
    whole("tc_native_fprem_fxam", v, &x87_input, 2000, true);
}

/// maskmovq and maskmovdqu: the selected bytes of [edi] alone change; movdq2q and movq2dq.
#[test]
fn tc_native_maskmov() {
    let v = vec![
        case("maskmovq", |a| {
            a.movups(xmm0, xmmword_ptr(esi + 0x20))?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.movq(mm1, qword_ptr(esi + 0x30))?;
            a.movq(mm2, qword_ptr(esi + 0x38))?;
            a.maskmovq(mm1, mm2)?;
            a.emms()?;
            // A load of what it wrote.
            a.mov(eax, dword_ptr(edi + 4))?;
            a.mov(dword_ptr(edi + 0x40), eax)?;
            a.ret()
        }),
        case("maskmovdqu", |a| {
            a.movups(xmm0, xmmword_ptr(esi + 0x20))?;
            a.movups(xmmword_ptr(edi), xmm0)?;
            a.movups(xmm1, xmmword_ptr(esi + 0x30))?;
            a.movups(xmm2, xmmword_ptr(esi + 0x40))?;
            a.maskmovdqu(xmm1, xmm2)?;
            a.movups(xmm3, xmmword_ptr(edi))?;
            a.movups(xmmword_ptr(edi + 0x40), xmm3)?;
            a.ret()
        }),
        case("maskmovdqu by a compare's mask", |a| {
            a.movups(xmm1, xmmword_ptr(esi + 0x30))?;
            a.movups(xmm2, xmmword_ptr(esi + 0x40))?;
            a.pcmpgtw(xmm2, xmm1)?;
            a.maskmovdqu(xmm1, xmm2)?;
            a.ret()
        }),
        case("movdq2q, movq2dq", |a| {
            a.movups(xmm1, xmmword_ptr(esi + 0x30))?;
            a.movups(xmm2, xmmword_ptr(esi + 0x40))?;
            a.movdq2q(mm3, xmm1)?;
            a.movq2dq(xmm2, mm3)?;
            a.movq(qword_ptr(edi), mm3)?;
            a.emms()?;
            a.movups(xmmword_ptr(edi + 0x10), xmm2)?;
            a.ret()
        }),
    ];
    whole("tc_native_maskmov", v, &x87_input, 400, false);
}

/// The host's maskmovq or maskmovdqu of `v` by `mask` to `page`[at..].
fn host_maskmov(page: &mut [u8; 0x2000], at: usize, wide: bool, v: u128, mask: u128) {
    assert!(at + 16 <= page.len());
    let to = page[at..].as_mut_ptr();
    let (v, mask) = (&v as *const u128, &mask as *const u128);
    // SAFETY: the 16 bytes at `to` are in `page`; emms leaves the x87 unit as it was.
    unsafe {
        if wide {
            std::arch::asm!("movdqu xmm1, [{v}]", "movdqu xmm2, [{m}]", "maskmovdqu xmm1, xmm2",
                v = in(reg) v, m = in(reg) mask, in("rdi") to, clobber_abi("C"));
        } else {
            std::arch::asm!("movq mm1, [{v}]", "movq mm2, [{m}]", "maskmovq mm1, mm2", "emms",
                v = in(reg) v, m = in(reg) mask, in("rdi") to, clobber_abi("C"));
        }
    }
}

/// maskmovq and maskmovdqu across a page boundary (every split of the bytes), by an empty, a
/// full and other masks, through ds spelled out and through fs with a base. The case saves edi,
/// stores through its own, and copies the 32 bytes about the boundary to the window.
#[test]
fn tc_native_maskmov_pages() {
    /// The page boundary the stores straddle (free guest memory after the window).
    const EDGE: u32 = 0xD_0000;
    const FS: u32 = 0x4560;
    let input = |k: usize| -> [u128; 4] {
        let mut r = 0x9a6e ^ (k as u64) << 24;
        let mut q = || mix(&mut r) as u128 | (mix(&mut r) as u128) << 64;
        let sign = u128::from_le_bytes([0x80; 16]);
        let (v, m, b0, b1) = (q(), q(), q(), q());
        let m = match k % 8 {
            0 => 0,
            1 => !0,
            2 => sign,
            3 => !sign,
            4 => 0x80 << (8 * (m % 16)),
            _ => m,
        };
        [v, m, b0, b1]
    };
    let mut cases = Vec::new();
    let mut at = HashMap::new();
    for wide in [false, true] {
        for (seg, base) in [(Register::None, 0), (Register::DS, 0), (Register::FS, FS)] {
            for before in (0..=16u32).filter(|b| wide || *b <= 8) {
                let name = format!("maskmov wide {wide} {seg:?} {before} before the edge");
                at.insert(name.clone(), (wide, before));
                let (_, body) = case("", move |a| {
                    a.mov(edx, edi)?;
                    a.movups(xmm1, xmmword_ptr(esi))?;
                    a.movups(xmm2, xmmword_ptr(esi + 0x10))?;
                    a.movq(mm1, qword_ptr(esi))?;
                    a.movq(mm2, qword_ptr(esi + 0x10))?;
                    a.mov(edi, EDGE - before - base)?;
                    a.add_instruction(if wide {
                        Instruction::with_maskmovdqu(32, Register::XMM1, Register::XMM2, seg)?
                    } else {
                        Instruction::with_maskmovq(32, Register::MM1, Register::MM2, seg)?
                    })?;
                    a.emms()?;
                    a.mov(edi, edx)?;
                    a.movups(xmm3, xmmword_ptr(EDGE - 16))?;
                    a.movups(xmm4, xmmword_ptr(EDGE))?;
                    a.movups(xmmword_ptr(edi), xmm3)?;
                    a.movups(xmmword_ptr(edi + 0x10), xmm4)?;
                    a.ret()
                });
                cases.push(fun(&name, body, Vec::new()));
            }
        }
    }
    let prep = |k: usize, ctx: &mut runtime::Context| {
        ctx.cpu.regs.fs_base = FS;
        let (base, i) = (ctx.cpu.regs.esi, input(k));
        for (to, x) in [
            (base, i[0]),
            (base + 16, i[1]),
            (EDGE - 16, i[2]),
            (EDGE, i[3]),
        ] {
            for (o, b) in x.to_le_bytes().into_iter().enumerate() {
                ctx.memory.write::<u8>(to + o as u32, b);
            }
        }
    };
    let oracle = |n: &str, k: usize, c: &Out, _: &Out| {
        let (Some(&(wide, before)), i) = (at.get(n), input(k)) else {
            return vec![format!("no case {n}")];
        };
        let mut p = Box::new([0u8; 0x2000]);
        p[0xff0..0x1000].copy_from_slice(&i[2].to_le_bytes());
        p[0x1000..0x1010].copy_from_slice(&i[3].to_le_bytes());
        host_maskmov(&mut p, 0x1000 - before as usize, wide, i[0], i[1]);
        if c.mem[0x100..0x120] == p[0xff0..0x1010] {
            return Vec::new();
        }
        vec![format!(
            "{:02x?}, host {:02x?} (mask {:x})",
            &c.mem[0x100..0x120],
            &p[0xff0..0x1010],
            i[1]
        )]
    };
    let mut n = 0;
    while !cases.is_empty() {
        let rest = cases.split_off(cases.len().min(24));
        check_hooked(
            &format!("tc_native_maskmov_pages_{n}"),
            std::mem::replace(&mut cases, rest),
            48,
            &Hooks {
                prep: &prep,
                oracle: &oracle,
            },
        );
        n += 1;
    }
}

/// x87_input with packed BCD integers (fbld's operand) at [esi + 0x40], of up to 18 digits,
/// and at [esi + 0x60], of up to 15: digits only (Intel SDM vol. 1 4.7: other nibbles are
/// undefined), either sign. The second round-trips through the f64 model exactly (15 digits
/// fit 53 bits); the first's 16 to 18 digits only through the hardware's 64-bit significand.
fn bcd_input(k: usize) -> [u8; 0x100] {
    let mut b = fisttp_input(k);
    let mut r = 0xbcd ^ (k as u64) << 24;
    for (at, most) in [(0x40, 18), (0x60, 15)] {
        // A few digits, all of them or none.
        let digits = [0, 1, 4, 15, most][(mix(&mut r) % 5) as usize];
        b[at..at + 10].fill(0);
        for d in 0..digits {
            b[at + d / 2] |= ((mix(&mut r) % 10) as u8) << (4 * (d % 2));
        }
        b[at + 9] = if mix(&mut r) % 2 == 0 { 0 } else { 0x80 };
    }
    b
}

/// The rest of the x87 forms a program can hold (ticket 2444): fxtract; fbld and fbstp under
/// every rounding control; fstp st(i)'s aliases fstp1 (d9 d8+i), fstp8 (df d0+i) and fstp9
/// (df d8+i); ffreep st(0); fneni and fndisi; fdecstp's TOP; movnti beside them.
#[test]
fn tc_native_x87_more() {
    let mut v = vec![
        case("fxtract", |a| {
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fxtract()?;
            a.fstp(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        case("fbld", |a| {
            a.fninit()?;
            a.fbld(tword_ptr(esi + 0x40))?;
            a.fstp(qword_ptr(edi))?;
            a.fbld(tword_ptr(esi + 0x60))?;
            a.fst(qword_ptr(edi + 0x8))?;
            a.fbstp(tword_ptr(edi + 0x10))?;
            a.ret()
        }),
        case("fstp aliases", |a| {
            a.fninit()?;
            for n in 0..4 {
                a.fld(qword_ptr(esi + 8 * n))?;
            }
            // fstp1 st(1), fstp8 st(1), fstp9 st(0): each a pop.
            a.db(&[0xd9, 0xd9, 0xdf, 0xd1, 0xdf, 0xd8])?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("ffreep st0", |a| {
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.ffreep(st0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("fneni fndisi", |a| {
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.db(&[0xdb, 0xe0, 0xdb, 0xe1])?;
            a.fnstsw(ax)?;
            // TOP and C0-C3: the model keeps no exception flags (fld of a signaling NaN sets IE).
            a.and(ax, 0x7f00)?;
            a.mov(word_ptr(edi + 8), ax)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        case("fdecstp", |a| {
            a.fninit()?;
            a.fdecstp()?;
            a.fnstsw(ax)?;
            a.mov(word_ptr(edi), ax)?;
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fdecstp()?;
            a.fnstsw(ax)?;
            a.and(ax, 0x7f00)?;
            a.mov(word_ptr(edi + 8), ax)?;
            a.fninit()?;
            a.ret()
        }),
        case("fincstp", |a| {
            // Standalone fincstp from empty stack (TOP 0 -> 1).
            a.fninit()?;
            a.fincstp()?;
            a.fnstsw(ax)?;
            a.and(ax, 0x7f00)?;
            a.mov(word_ptr(edi), ax)?;
            // Standalone fincstp wrapping TOP 7 -> 0.
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fincstp()?;
            a.fnstsw(ax)?;
            a.and(ax, 0x7f00)?;
            a.mov(word_ptr(edi + 2), ax)?;
            // Standalone fincstp advancing TOP 6 -> 7 (old st(1) becomes st(0)).
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fincstp()?;
            a.fstp(qword_ptr(edi + 8))?;
            // Paired `ffree st(0); fincstp` remains a single pop (must not double-pop) and
            // allows a subsequent push without overflow.
            a.fninit()?;
            a.fld(qword_ptr(esi))?;
            a.fld(qword_ptr(esi + 8))?;
            a.ffree(st0)?;
            a.fincstp()?;
            a.fstp(qword_ptr(edi + 16))?;
            a.fld(qword_ptr(esi + 8))?;
            a.fstp(qword_ptr(edi + 24))?;
            a.fninit()?;
            a.ret()
        }),
        case("movnti", |a| {
            a.mov(eax, dword_ptr(esi + 0x28))?;
            a.movnti(dword_ptr(edi + 4), eax)?;
            a.ret()
        }),
    ];
    for rc in 0..4u32 {
        let cw = 0x037f | rc << 10;
        v.push(case(format!("fbstp rc {rc}"), move |a| {
            a.fninit()?;
            a.mov(dword_ptr(edi + 0x40), cw)?;
            a.fldcw(word_ptr(edi + 0x40))?;
            a.fld(qword_ptr(esi))?;
            a.fbstp(tword_ptr(edi))?;
            a.fninit()?;
            a.ret()
        }));
    }
    whole("tc_native_x87_more", v, &bcd_input, 400, true);
}

/// cvtpi2pd, cvtpd2pi and cvttpd2pi: two dwords to doubles, two doubles to dwords rounded or
/// truncated, the integer indefinite out of range (Intel SDM vol. 2A).
#[test]
fn tc_native_cvtpi_pd() {
    native(
        "tc_native_cvtpi_pd",
        &[
            (Cvtpi2pd_xmm_mmm64, &[]),
            (Cvtpd2pi_mm_xmmm128, &[]),
            (Cvttpd2pi_mm_xmmm128, &[]),
        ],
        400,
    );
}
