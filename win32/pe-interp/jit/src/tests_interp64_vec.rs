//! SSE, MMX and x87 in the 64-bit interpreter against the host processor: what the forms of
//! tests_interp64.rs `every_form` leave out, and the entries of tests_long_gen.rs
//! `MISSING_FROM_FRONT_LONG`. The states a case ends in are equal but for what the shared
//! bodies don't model, which the cases keep out of sight: MXCSR's sticky flags, the last x87
//! instruction's address, and x87 results beyond a double's precision and range.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::tests_interp64::{GS, Guest, REGION, all_stop, alone, compare, run_one, same};
use crate::tests_long_hw::{Case, Lay, case, lay};
use iced_x86::code_asm::*;
use iced_x86::{IcedError, Mnemonic};

type A = CodeAssembler;
type R = Result<(), IcedError>;

/// Where a case's control words, operands and results are.
const CW: u64 = 0xf0;
const IN: u64 = 0x100;
const OUT: u64 = 0x200;

/// mxcsr with nothing set but the masks.
const MXCSR: u32 = 0x1f80;

fn set_mxcsr(a: &mut A, l: &Lay, v: u32) -> R {
    a.mov(dword_ptr(l.data + CW), v)?;
    a.ldmxcsr(dword_ptr(l.data + CW))
}

fn sse_cases() -> Vec<Case> {
    let mut out = Vec::new();
    for rc in 0..4u32 {
        out.push(case(format!("to integers, rounding {rc}"), move |a, l| {
            set_mxcsr(a, l, MXCSR | rc << 13)?;
            a.stmxcsr(dword_ptr(l.data + CW + 4))?;
            a.cvtss2si(eax, xmm0)?;
            a.cvtss2si(rcx, xmm1)?;
            a.cvtsd2si(edx, xmm2)?;
            a.cvtsd2si(r8, xmm3)?;
            a.mov(rsi, l.data + IN)?;
            a.cvtss2si(r9, dword_ptr(rsi))?;
            a.cvtsd2si(r10, qword_ptr(rsi + 8))?;
            a.cvttss2si(r11, xmm1)?;
            a.cvttsd2si(rbx, xmm3)?;
            a.cvtps2dq(xmm4, xmm4)?;
            a.cvtpd2dq(xmm5, xmm5)?;
            a.cvtps2pi(mm0, xmm6)?;
            a.cvtpd2pi(mm1, xmm7)?;
            a.cvttps2dq(xmm8, xmm8)?;
            set_mxcsr(a, l, MXCSR)?;
            a.stmxcsr(dword_ptr(l.data + CW + 8))?;
            a.ret()
        }));
    }
    // Every bit up to 15 is the program's, denormals-are-zero among them.
    for v in [0x1fc0, 0x9f80, 0x9fc0, 0x1fbf, 0xffff] {
        out.push(case(format!("mxcsr {v:#x}"), move |a, l| {
            set_mxcsr(a, l, v)?;
            a.stmxcsr(dword_ptr(l.data + CW + 4))?;
            set_mxcsr(a, l, MXCSR)?;
            a.ret()
        }));
    }
    out.push(case("mxcsr 0x9fc0 by fxrstor", |a, l| {
        set_mxcsr(a, l, MXCSR)?;
        a.mov(rdi, l.data + 0x400)?;
        a.db(&[0x0f, 0xae, 0x07])?;
        a.movzx(ebx, word_ptr(rdi + 28))?;
        a.mov(dword_ptr(rdi + 24), 0x9fc0)?;
        a.db(&[0x0f, 0xae, 0x0f])?;
        a.stmxcsr(dword_ptr(l.data + CW + 4))?;
        // The rest of the image isn't this case's.
        a.lea(rsi, qword_ptr(rdi))?;
        a.xor(eax, eax)?;
        a.mov(ecx, 64)?;
        a.db(&[0xf3, 0x48, 0xab])?; // rep stosq
        set_mxcsr(a, l, MXCSR)?;
        a.ret()
    }));
    out.push(case("maskmovdqu", |a, l| {
        a.mov(rdi, l.data + OUT + 3)?;
        a.maskmovdqu(xmm0, xmm1)?;
        a.maskmovdqu(xmm10, xmm11)?;
        a.mov(rdi, l.data + 0x70_0000_0000 + OUT + 0x21)?;
        a.db(&[0x67, 0x66, 0x0f, 0xf7, 0xd3])?; // maskmovdqu xmm2, xmm3 at edi
        a.ret()
    }));
    out.push(case("maskmovq", |a, l| {
        a.mov(rdi, l.data + OUT + 3)?;
        a.maskmovq(mm0, mm1)?;
        a.mov(rdi, l.data + 0x70_0000_0000 + OUT + 0x21)?;
        a.db(&[0x67, 0x0f, 0xf7, 0xd3])?; // maskmovq mm2, mm3 at edi
        a.ret()
    }));
    out.push(case("unaligned", |a, l| {
        a.mov(rsi, l.data + IN + 1)?;
        a.mov(rdi, l.data + OUT + 7)?;
        a.movups(xmm0, xmmword_ptr(rsi))?;
        a.movupd(xmm1, xmmword_ptr(rsi + 17))?;
        a.movdqu(xmm2, xmmword_ptr(rsi + 34))?;
        a.movdqu(xmmword_ptr(rdi), xmm3)?;
        a.movups(xmmword_ptr(rdi + 16), xmm4)?;
        a.movupd(xmmword_ptr(rdi + 33), xmm5)?;
        a.movss(dword_ptr(rdi + 50), xmm6)?;
        a.movsd_2(qword_ptr(rdi + 55), xmm7)?;
        a.movq(xmm8, qword_ptr(rsi + 2))?;
        a.movq(mm1, qword_ptr(rsi + 4))?;
        a.ret()
    }));
    // The address of a store is of the register's 64 bits, 32 with a 67 prefix.
    out.push(case("32-bit addresses", |a, l| {
        a.mov(rsi, l.data + 0x70_0000_0000 + IN)?;
        a.movaps(xmm0, xmmword_ptr(esi))?;
        a.movdqa(xmmword_ptr(esi + 0x100), xmm1)?;
        a.cvtsi2sd(xmm2, qword_ptr(esi + 8))?;
        a.movq(qword_ptr(esi + 0x80), mm2)?;
        a.fld(qword_ptr(esi + 16))?;
        a.fistp(qword_ptr(esi + 0x90))?;
        a.ret()
    }));
    type Write = fn(&mut A) -> R;
    let writes: [(&str, Write); 4] = [
        ("movups", |a| a.movups(xmmword_ptr(rsi), xmm0)),
        ("maskmovdqu", |a| {
            a.pcmpeqd(xmm2, xmm2)?;
            a.mov(rdi, rsi)?;
            a.maskmovdqu(xmm0, xmm2)
        }),
        ("movntq", |a| {
            a.movdq2q(mm0, xmm0)?;
            a.movntq(qword_ptr(rsi), mm0)
        }),
        ("fistp", |a| {
            a.movq(qword_ptr(rsp - 8), xmm0)?;
            a.fild(qword_ptr(rsp - 8))?;
            a.fistp(qword_ptr(rsi))
        }),
    ];
    for (name, write) in writes {
        out.push(case(format!("code changed by {name}"), move |a, _| {
            let mut to = a.create_label();
            a.lea(rsi, qword_ptr(to))?;
            a.mov(eax, 0x200)?;
            a.movd(xmm1, eax)?;
            a.movdqu(xmm0, xmmword_ptr(rsi))?;
            a.por(xmm0, xmm1)?;
            write(a)?;
            a.set_label(&mut to)?;
            // 5 becomes 7. Its first 8 bytes are below 2^53: fild makes a double of them.
            a.mov(eax, 5)?;
            a.db(&[0x0f, 0x1f, 0])?; // nop dword [rax]
            a.ret()?;
            // xmm0 holds up to here.
            a.db(&[0x90; 7])
        }));
    }
    out
}

/// x87 values in, and the control word (0x27f: to nearest, 53 bits).
fn with(name: impl Into<String>, vals: &[f64], body: impl Fn(&mut A, &Lay) -> R + 'static) -> Case {
    let vals = vals.to_vec();
    case(name, move |a, l| {
        a.mov(word_ptr(l.data + CW), 0x27fu32)?;
        a.fldcw(word_ptr(l.data + CW))?;
        a.mov(rsi, l.data + IN)?;
        a.mov(rdi, l.data + OUT)?;
        for (k, v) in vals.iter().enumerate() {
            a.mov(rax, v.to_bits())?;
            a.mov(qword_ptr(rsi + 8 * k as u64), rax)?;
        }
        // The last is st(0).
        for k in 0..vals.len() {
            a.fld(qword_ptr(rsi + 8 * k as u64))?;
        }
        body(a, l)?;
        a.ret()
    })
}

/// The condition codes of the status word, in ax.
fn codes(a: &mut A) -> R {
    a.fnstsw(ax)?;
    a.and(ax, 0x4500)
}

/// Halves, the ends of each integer's range, and what is no integer.
const ROUND: [f64; 20] = [
    0.5,
    1.5,
    2.5,
    -0.5,
    -2.5,
    -0.0,
    32767.4,
    32767.5,
    -32768.4,
    -32769.0,
    40000.0,
    2147483647.5,
    -2147483648.5,
    -2147483649.0,
    1e10,
    -1e18,
    -9223372036854775808.0,
    9223372036854775808.0,
    f64::NAN,
    f64::NEG_INFINITY,
];

const EIGHT: [f64; 8] = [1.5, -2.0, 0.0, 1e300, -0.0, f64::INFINITY, 0.1, -7.25];

/// Store the stack's `n` values at `OUT + at`.
fn store(a: &mut A, at: u64, n: u64) -> R {
    for k in 0..n {
        a.fstp(qword_ptr(rdi + at + 8 * k))?;
    }
    Ok(())
}

fn x87_cases() -> Vec<Case> {
    let mut out = Vec::new();
    // fcmovb, e, be, u, nb, ne, nbe, nu st0, st1.
    for (n, code) in [
        [0xda, 0xc1],
        [0xda, 0xc9],
        [0xda, 0xd1],
        [0xda, 0xd9],
        [0xdb, 0xc1],
        [0xdb, 0xc9],
        [0xdb, 0xd1],
        [0xdb, 0xd9],
    ]
    .into_iter()
    .enumerate()
    {
        out.push(with(format!("fcmov {n}"), &[1.5, 2.5], move |a, _| {
            a.cmp(r14, r15)?;
            a.db(&code)?;
            store(a, 0, 2)
        }));
    }
    for (x, y) in [
        (1.0, 2.0),
        (2.0, 1.0),
        (-3.0, -3.0),
        (0.0, -0.0),
        (f64::NAN, 1.0),
        (1.0, f64::NAN),
        (f64::INFINITY, 1e300),
    ] {
        for (name, code) in [
            ("fcomi", [0xdb, 0xf1]),
            ("fucomi", [0xdb, 0xe9]),
            ("fcomip", [0xdf, 0xf1]),
            ("fucomip", [0xdf, 0xe9]),
        ] {
            out.push(with(
                format!("{name} {x} {y}"),
                &[7.0, y, x],
                move |a, _| {
                    a.cmp(r14, r15)?;
                    a.db(&code)?;
                    store(a, 0, 2)
                },
            ));
        }
        out.push(with(format!("ftst {x} {y}"), &[y, x], |a, _| {
            a.ftst()?;
            codes(a)?;
            a.mov(ecx, eax)?;
            a.fstp(st0)?;
            a.ftst()?;
            codes(a)
        }));
    }
    // fiadd, fimul, fisub, fisubr, fidiv, fidivr, with the inputs' own integers.
    for (n, x) in [1.5, -2.25, 1e10, 0.1].into_iter().enumerate() {
        for wide in [true, false] {
            let op = if wide { 0xda } else { 0xde };
            out.push(with(format!("fiadd.. {x}, {wide}"), &[x], move |a, _| {
                for (k, reg) in [0u8, 1, 4, 5, 6, 7].into_iter().enumerate() {
                    a.fld(st0)?;
                    a.db(&[op, reg << 3 | 0x46, 0x20 + 4 * (n + k) as u8])?;
                    a.fstp(qword_ptr(rdi + 8 * k as u64))?;
                }
                Ok(())
            }));
            // ficom, then ficomp.
            out.push(with(
                format!("ficom {x}, {wide}"),
                &[1.0, x],
                move |a, _| {
                    a.db(&[op, 0x56, 0x20 + 4 * n as u8])?;
                    codes(a)?;
                    a.mov(ecx, eax)?;
                    a.db(&[op, 0x5e, 0x24 + 4 * n as u8])?;
                    codes(a)?;
                    store(a, 0, 1)
                },
            ));
        }
    }
    // fadd, fmul, fsub, fsubr, fdiv, fdivr with an m32; fcom, fcomp.
    for (x, y) in [(1.5, 0.1f32), (-2.25, 3e38), (1e10, -7.0), (0.1, 1e-40)] {
        out.push(with(format!("fadd.. m32 {x} {y}"), &[x], move |a, _| {
            a.mov(dword_ptr(rsi + 0x40), y.to_bits())?;
            for (k, reg) in [0u8, 1, 4, 5, 6, 7].into_iter().enumerate() {
                a.fld(st0)?;
                a.db(&[0xd8, reg << 3 | 0x46, 0x40])?;
                a.fstp(qword_ptr(rdi + 8 * k as u64))?;
            }
            a.db(&[0xd8, 0x56, 0x40])?;
            codes(a)?;
            a.mov(ecx, eax)?;
            a.db(&[0xd8, 0x5e, 0x40])?;
            codes(a)
        }));
    }
    // Arithmetic and narrower stores under each rounding, results a double can hold.
    for (x, y) in [(1.0, 10.0), (-1.0, 3.0), (2.0, 0.1), (-0.7, 1e17)] {
        for rc in 0..4u32 {
            out.push(with(
                format!("rounded {x} {y}, {rc}"),
                &[y, x],
                move |a, l| {
                    a.mov(word_ptr(l.data + CW), 0x27f | rc << 10)?;
                    a.fldcw(word_ptr(l.data + CW))?;
                    // fadd, fmul, fsub, fsubr, fdiv, fdivr with an m64.
                    for (k, reg) in [0u8, 1, 4, 5, 6, 7].into_iter().enumerate() {
                        a.fld(st0)?;
                        a.db(&[0xdc, reg << 3 | 0x06])?;
                        a.fstp(qword_ptr(rdi + 8 * k as u64))?;
                    }
                    a.fld(st1)?;
                    a.fsqrt()?;
                    a.fstp(qword_ptr(rdi + 0x30))?;
                    a.fld(st0)?;
                    a.fstp(dword_ptr(rdi + 0x38))?;
                    a.fld(st1)?;
                    a.fdivrp(st1, st0)?;
                    a.fstp(qword_ptr(rdi + 0x40))
                },
            ));
        }
    }
    for x in ROUND {
        for rc in 0..4u32 {
            out.push(with(format!("to integers {x}, {rc}"), &[x], move |a, l| {
                a.mov(word_ptr(l.data + CW), 0x27f | rc << 10)?;
                a.fldcw(word_ptr(l.data + CW))?;
                a.fist(word_ptr(rdi))?;
                a.fist(dword_ptr(rdi + 8))?;
                a.fld(st0)?;
                a.fistp(qword_ptr(rdi + 16))?;
                a.fld(st0)?;
                a.fistp(word_ptr(rdi + 4))?;
                a.fld(st0)?;
                a.fistp(dword_ptr(rdi + 12))?;
                a.frndint()?;
                a.fstp(qword_ptr(rdi + 24))
            }));
        }
    }
    for x in [0.25, -1.0, 0.0, 3.0] {
        out.push(with(format!("fptan, fsincos {x}"), &[x, x], |a, _| {
            a.fptan()?;
            codes(a)?;
            a.fstp(qword_ptr(rdi))?;
            a.fstp(dword_ptr(rdi + 8))?;
            a.fsincos()?;
            a.fstp(dword_ptr(rdi + 12))?;
            a.fstp(dword_ptr(rdi + 16))
        }));
    }
    for x in [8.0, -0.75, 1e-300, 1e300] {
        out.push(with(format!("fxtract {x}"), &[x], |a, _| {
            a.fxtract()?;
            store(a, 0, 2)
        }));
    }
    for x in [1234567.0, -99.0, 0.0, -0.0, 999999999999999.0, 2.5] {
        out.push(with(format!("fbstp, fbld {x}"), &[x], |a, _| {
            a.db(&[0xdf, 0x37])?;
            a.db(&[0xdf, 0x27])?;
            store(a, 16, 1)
        }));
    }
    // The other encodings of fcom, fcomp, fxch, fstp and ffree with a pop.
    for (name, code) in [
        ("fcom dc d0", [0xdc, 0xd1]),
        ("fcomp dc d8", [0xdc, 0xd9]),
        ("fcomp de d0", [0xde, 0xd1]),
        ("fxch dd c8", [0xdd, 0xc9]),
        ("fxch df c8", [0xdf, 0xc9]),
        ("fstp df d0", [0xdf, 0xd1]),
        ("fstp df d8", [0xdf, 0xd9]),
        ("fstpnce", [0xd9, 0xd9]),
        ("ffreep", [0xdf, 0xc0]),
        ("fst dd d0", [0xdd, 0xd1]),
        ("fneni", [0xdb, 0xe0]),
        ("fndisi", [0xdb, 0xe1]),
        ("fnsetpm", [0xdb, 0xe4]),
        ("fnop", [0xd9, 0xd0]),
        ("fnclex", [0xdb, 0xe2]),
    ] {
        out.push(with(name, &[4.0, 3.0, 2.0, 1.0], move |a, _| {
            a.db(&code)?;
            store(a, 0, 2)?;
            codes(a)
        }));
    }
    // The images, with the bytes for the last instruction and operand cleared: their offsets.
    let images: [(&str, &[u8], &[u8], &[u64], u64); 6] = [
        ("env", &[0xd9, 0x37], &[0xd9, 0x27], &[12, 16, 20, 24], 0),
        (
            "env, 16 bits",
            &[0x66, 0xd9, 0x37],
            &[0x66, 0xd9, 0x27],
            &[6, 10],
            0,
        ),
        ("save", &[0xdd, 0x37], &[0xdd, 0x27], &[12, 16, 20, 24], 0),
        (
            "save, 16 bits",
            &[0x66, 0xdd, 0x37],
            &[0x66, 0xdd, 0x27],
            &[6, 10],
            0,
        ),
        (
            "fx",
            &[0x0f, 0xae, 0x07],
            &[0x0f, 0xae, 0x0f],
            &[8, 12, 16, 20],
            6,
        ),
        (
            "fx64",
            &[0x48, 0x0f, 0xae, 0x07],
            &[0x48, 0x0f, 0xae, 0x0f],
            &[8, 12, 16, 20],
            6,
        ),
    ];
    for (name, save, load, clear, word) in images {
        for mmx in [false, true] {
            let vals: &[f64] = if mmx { &[1.0, 2.0] } else { &EIGHT };
            let name = format!("{name}{}", if mmx { ", mmx" } else { "" });
            out.push(with(name, vals, move |a, l| {
                set_mxcsr(a, l, MXCSR)?;
                a.mov(rdi, l.data + 0x400)?;
                if mmx {
                    // Every register written: the tags are valid and the top is 0.
                    for (k, m) in [mm0, mm1, mm2, mm3, mm4, mm5, mm6, mm7]
                        .into_iter()
                        .enumerate()
                    {
                        a.movq(m, qword_ptr(rsi + 0x20 + 8 * k as u64))?;
                    }
                }
                a.db(save)?;
                for &at in clear {
                    a.mov(dword_ptr(rdi + at), 0)?;
                }
                if word != 0 {
                    a.mov(word_ptr(rdi + word), 0)?;
                    // (Bits 16 and up of the mask are the processor's own: AMD's bit 17.)
                    a.and(dword_ptr(rdi + 28), 0xffff)?;
                }
                if mmx && word == 0 {
                    // Of the tags, only which are empty: the processor calls the others special
                    // for what is in them, the shared bodies valid.
                    let tags = clear[0] - 4 + 2 * (clear.len() == 2) as u64;
                    a.and(word_ptr(rdi + tags), 0x5555)?;
                }
                a.pxor(xmm1, xmm1)?;
                a.pxor(xmm13, xmm13)?;
                a.fninit()?;
                a.db(load)?;
                a.fnstcw(word_ptr(rdi - 8))?;
                a.fnstsw(ax)?;
                if mmx {
                    a.movq(rbx, mm3)?;
                    a.paddw(mm4, mm5)?;
                    a.movq(r8, mm4)?;
                    return a.emms();
                }
                a.sub(rdi, 0x80)?;
                store(a, 0, 8)
            }));
        }
    }
    // Whether a conversion from an integer pair in memory empties the x87 stack for mm
    // registers: cvtpi2ps, cvtpi2pd.
    for (name, code) in [
        ("cvtpi2ps m64", &[0x0f, 0x2a, 0x06][..]),
        ("cvtpi2pd m64", &[0x66, 0x0f, 0x2a, 0x06]),
    ] {
        out.push(with(name, &[], move |a, _| {
            a.fninit()?;
            a.db(code)?;
            a.db(&[0xd9, 0x37])?; // fnstenv [rdi]
            for k in [12, 16, 20, 24] {
                a.mov(dword_ptr(rdi + k), 0)?;
            }
            a.emms()
        }));
    }
    // What isn't a number, and the bits of it: `y` is in memory, `x` in st0.
    let [quiet, negative, signaling] = [
        0x7ff8_0000_0000_1234,
        0xfff8_0000_0000_5678,
        0x7ff0_0000_0000_9abc,
    ]
    .map(f64::from_bits);
    for (name, x, y, reg) in [
        ("inf - inf", f64::INFINITY, f64::INFINITY, 4u8),
        ("0 / 0", 0.0, 0.0, 6),
        ("0 * inf", 0.0, f64::INFINITY, 1),
        ("quiet + quiet", quiet, negative, 0),
        ("quiet + quiet, swapped", negative, quiet, 0),
        ("quiet + signaling", quiet, signaling, 0),
        ("1 + signaling", 1.0, signaling, 0),
    ] {
        out.push(with(name, &[y, x], move |a, _| {
            a.db(&[0xdc, reg << 3 | 0x06])?;
            store(a, 0, 2)
        }));
    }
    out.push(with("sqrt(-1)", &[-1.0], |a, _| {
        a.fsqrt()?;
        store(a, 0, 1)
    }));
    for (name, code) in [("fsin", 0xfe), ("fcos", 0xff), ("fptan", 0xf2)] {
        out.push(with(format!("{name} 2^63"), &[ROUND[17]], move |a, _| {
            a.db(&[0xd9, code])?;
            a.fnstsw(ax)?;
            a.and(ax, 0x400)?;
            store(a, 0, 1)
        }));
    }
    // Which registers are empty, in the tags of an image.
    out.push(with("fincstp, fdecstp, ffree", &[1.0, 2.0, 3.0], |a, _| {
        a.ffree(st1)?;
        a.fincstp()?;
        for at in [0u64, 28] {
            a.db(&[0xd9, 0x77, at as u8])?; // fnstenv
            for k in [12, 16, 20, 24] {
                a.mov(dword_ptr(rdi + at + k), 0)?;
            }
            a.fdecstp()?;
        }
        a.fincstp()?;
        store(a, 0x40, 1)?;
        a.fincstp()?;
        store(a, 0x48, 1)
    }));
    out.push(with("x87 after emms", &[1.0, 2.0], |a, _| {
        a.paddd(mm0, mm1)?;
        a.movq(qword_ptr(rdi), mm0)?;
        a.emms()?;
        a.fld1()?;
        a.fldpi()?;
        store(a, 8, 2)
    }));
    out.push(with("sib and 80-bit operands", &[0.1, 5.5], |a, l| {
        a.fld(qword_ptr(l.data + IN))?;
        a.mov(eax, 2)?;
        a.fadd(qword_ptr(rsi + rax * 4))?;
        a.db(&[0xdb, 0x7c, 0x47, 0x30])?; // fstp tbyte [rdi + rax*2 + 0x30]
        a.db(&[0xdb, 0x6f, 0x34])?; // fld tbyte [rdi + 0x34]
        store(a, 0, 3)
    }));
    out
}

#[test]
fn sse_own_cases() {
    same(sse_cases, 18);
}

#[test]
fn x87_own_cases() {
    same(x87_cases, 216);
}

pub(crate) fn all() -> Vec<Case> {
    let mut out = sse_cases();
    out.extend(x87_cases());
    out
}

/// gs adds its base (tests_interp64.rs `gs_adds_its_base`).
#[test]
fn gs_operands() {
    type Build = fn(&mut A, &Lay, bool) -> R;
    let forms: [(&str, Build); 2] = [
        ("sse, mmx, x87", |a, l, seg| {
            let at = |n: u64| match seg {
                true => qword_ptr(n).gs(),
                false => qword_ptr(l.data + GS + n),
            };
            a.movaps(xmm0, at(0x20))?;
            a.movdqu(at(0x51), xmm1)?;
            a.addsd(xmm2, at(0x28))?;
            a.cvtsi2ss(xmm3, at(0x30))?;
            a.movq(at(0x70), mm0)?;
            a.fld(at(0x40))?;
            a.fistp(at(0x68))
        }),
        ("maskmovdqu", |a, l, seg| {
            a.mov(rdi, if seg { 0x81 } else { l.data + GS + 0x81 })?;
            if seg {
                a.db(&[0x65])?;
            }
            a.db(&[0x66, 0x0f, 0xf7, 0xc1])?;
            a.xor(edi, edi)
        }),
    ];
    let pairs = forms.map(|(name, build)| {
        let one = |seg| {
            case(name, move |a, l| {
                build(a, l, seg)?;
                a.ret()
            })
        };
        (one(false), one(true))
    });
    assert_eq!(compare(pairs.into()), 2);
}

/// An operand of 16 bytes must be aligned (Intel SDM vol. 1 4.1.1, #GP), all of an operand must
/// be the guest's, and mxcsr's reserved bits may not be set (vol. 2A LDMXCSR, #GP).
#[test]
fn bad_operands_stop_the_run() {
    let l = lay();
    let end = l.base + REGION;
    let bytes = |name: &str, at: u64, code: &'static [u8]| {
        case(format!("{name} {at:#x}"), move |a, _| {
            a.mov(rsi, at)?;
            a.mov(rdi, at)?;
            a.pcmpeqd(xmm1, xmm1)?;
            a.db(code)?;
            a.ret()
        })
    };
    let odd = l.data + 8;
    let unaligned = format!("an unaligned 16-byte operand at {odd:#x}");
    let read = |at: u64| format!("read of {at:#x}");
    let write = |at: u64| format!("write to {at:#x}");
    let mut cases = Vec::new();
    for (name, code) in [
        ("movaps load", &[0x0f, 0x28, 0x06][..]),
        ("movaps store", &[0x0f, 0x29, 0x06]),
        ("addps", &[0x0f, 0x58, 0x06]),
        ("movntdq", &[0x66, 0x0f, 0xe7, 0x06]),
        ("pshufd", &[0x66, 0x0f, 0x70, 0x06, 0]),
        ("fxsave", &[0x0f, 0xae, 0x06]),
        ("fxrstor", &[0x0f, 0xae, 0x0e]),
    ] {
        cases.push((bytes(name, odd, code), unaligned.clone()));
    }
    let limits: [(&str, u64, &'static [u8], bool); 10] = [
        ("movups load", end - 15, &[0x0f, 0x10, 0x06], false),
        ("movups store", end - 8, &[0x0f, 0x11, 0x06], true),
        ("movsd", end - 7, &[0xf2, 0x0f, 0x10, 0x06], false),
        ("cvtsi2sd", end - 7, &[0xf2, 0x48, 0x0f, 0x2a, 0x06], false),
        ("movaps", 0x8000, &[0x0f, 0x28, 0x06], false),
        ("movaps", l.data + (1 << 32), &[0x0f, 0x29, 0x06], true),
        ("movq mm", end - 4, &[0x0f, 0x6f, 0x06], false),
        ("fstp", end - 9, &[0xdb, 0x3e], true),
        ("fnsave", end - 107, &[0xdd, 0x36], true),
        ("fxsave", end - 0x1f0, &[0x0f, 0xae, 0x06], true),
    ];
    for (name, at, code, store) in limits {
        let want = if store { write(at) } else { read(at) };
        cases.push((bytes(name, at, code), want));
    }
    // maskmovdqu's bytes are looked at one by one.
    let mask = &[0x66, 0x0f, 0xf7, 0xc1];
    cases.push((bytes("maskmovdqu", end - 4, mask), write(end)));
    cases.push((bytes("maskmovdqu", 0xfffc, mask), write(0xfffc)));
    let ldmxcsr = case("ldmxcsr", |a, l| set_mxcsr(a, l, 0x1_1f80));
    cases.push((ldmxcsr, "reserved mxcsr bits".to_string()));
    let fxrstor = case("fxrstor", |a, l| {
        a.mov(rdi, l.data + 0x400)?;
        a.db(&[0x0f, 0xae, 0x07])?;
        a.mov(dword_ptr(rdi + 24), 0x8000_1f80u32)?;
        a.db(&[0x0f, 0xae, 0x0f])
    });
    cases.push((fxrstor, "reserved mxcsr bits".to_string()));
    let (cases, wants): (Vec<Case>, Vec<String>) = cases.into_iter().unzip();
    all_stop(
        cases
            .into_iter()
            .zip(wants.iter().map(|w| w.as_str()))
            .collect(),
    );
    // The bytes maskmovdqu leaves out may be anywhere.
    let mut guest = Guest::new(&l, &[]);
    let low = case("the first four", move |a, _| {
        a.mov(rdi, end - 4)?;
        a.mov(eax, -1)?;
        a.movd(xmm1, eax)?;
        a.maskmovdqu(xmm0, xmm1)?;
        a.ret()
    });
    assert_eq!(run_one(&mut guest, low).1, None);
}

/// What the arithmetic won't follow in an mxcsr is told of once, with the instruction's address,
/// whichever instruction loads it.
#[test]
fn ignored_mxcsr_modes_are_reported() {
    if !alone("tests_interp64_vec::ignored_mxcsr_modes_are_reported") {
        return;
    }
    thread_local!(static TOLD: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });
    runtime::set_faked(|kind, area, what| {
        TOLD.with_borrow_mut(|t| t.push(format!("{kind} {area} {what}")));
    });
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let mut told = |name: &str, want: &[(&str, u32)], build: fn(&mut A, &Lay) -> R| {
        let (b, end) = run_one(
            &mut guest,
            case(name, move |a, l| {
                build(a, l)?;
                a.ret()
            }),
        );
        assert_eq!(end, None, "{name}");
        let load = b
            .instrs
            .iter()
            .find(|i| [Mnemonic::Ldmxcsr, Mnemonic::Fxrstor].contains(&i.mnemonic()));
        let at = load.unwrap().ip();
        let want: Vec<String> = want
            .iter()
            .map(|(what, v)| format!("flag sse ldmxcsr {what} (MXCSR {v:#06x} loaded at {at:#x})"))
            .collect();
        assert_eq!(TOLD.take(), want, "{name}");
    };
    let rounding = "rounding control other than nearest ignored by arithmetic, not by conversions \
                    to integers";
    told("the default", &[], |a, l| set_mxcsr(a, l, MXCSR));
    told("up, then down", &[(rounding, 0x5f80)], |a, l| {
        set_mxcsr(a, l, 0x5f80)?;
        set_mxcsr(a, l, 0x3f80)
    });
    told("down again", &[], |a, l| set_mxcsr(a, l, 0x3f80));
    told(
        "fxrstor",
        &[("FTZ (flush to zero) ignored", 0x9f80)],
        |a, l| {
            a.mov(rdi, l.data + 0x400)?;
            a.db(&[0x0f, 0xae, 0x07])?;
            a.mov(dword_ptr(rdi + 24), 0x9f80u32)?;
            a.db(&[0x0f, 0xae, 0x0f])
        },
    );
    told(
        "ldmxcsr",
        &[("DAZ (denormals are zero) ignored", 0x1fc0)],
        |a, l| set_mxcsr(a, l, 0x1fc0),
    );
}
