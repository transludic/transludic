//! maskmovq, maskmovdqu, movdq2q and movq2dq against this host's own (the hardware oracle):
//! the interpreter, and the statements tc's Rust mode writes for them (`rust_mode`; tc
//! codegen/mmx.rs's `maskmov_statements` test holds the two to the same text).
//!
//! Every run compares three whole pages, so a byte written beside the selected ones shows. The
//! destination starts at each offset around a page boundary; masks are all zero, all set, the
//! sign bits alone, everything but them, and random. Segment overrides: ds is the default's own
//! (the host's 64-bit code ignores it, bases being 0), and fs is matched by the host's gs with
//! the same base.

use std::arch::asm;

use super::isa::step;
use super::tests::serial;
use crate::Context;
#[allow(unused_imports)] // rust_mode's x64 half
use crate::{m64, m64_to_u64};
use iced_x86::{Decoder, DecoderOptions};

const PAGE: usize = 0x1000;
const LEN: usize = 3 * PAGE;
/// The three pages in guest memory (below 64 KB: [di] reaches them).
const AT: u32 = 0x8000;

#[repr(C, align(4096))]
struct Pages([u8; LEN]);

/// How the destination's address is made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seg {
    Default,
    /// 3e: ds, spelled out.
    Ds,
    /// 64: fs, with this base.
    Fs(u32),
    /// 67: a 16-bit address size, di alone (edi's upper half must not count).
    Di,
}

const SEGS: [Seg; 5] = [
    Seg::Default,
    Seg::Ds,
    Seg::Fs(0x1230),
    Seg::Fs(0xffff_f000),
    Seg::Di,
];

fn set_gs(base: u64) {
    let mut r = 158u64; // arch_prctl
    // SAFETY: ARCH_SET_GS (0x1001): the thread's gs base, which x86-64 user code here (libc,
    // std) doesn't use.
    unsafe {
        asm!("syscall", inout("rax") r, in("rdi") 0x1001u64, in("rsi") base,
            out("rcx") _, out("r11") _, options(nostack))
    };
    assert_eq!(r, 0, "arch_prctl(ARCH_SET_GS)");
}

/// The host's maskmovq (`wide` false) or maskmovdqu of `v` by `mask` to `p`[at].
fn native(p: &mut Pages, at: usize, seg: Seg, wide: bool, v: u128, mask: u128) {
    assert!(at + 16 <= LEN);
    let to = p.0.as_mut_ptr() as u64 + at as u64;
    let (v, mask) = (&v as *const u128, &mask as *const u128);
    macro_rules! go {
        ($pre:literal, $rdi:expr) => {
            // SAFETY: 16 bytes at `to` are in `p`; emms leaves the x87 unit as it was.
            unsafe {
                if wide {
                    asm!("movdqu {a}, [{v}]", "movdqu {b}, [{m}]", concat!($pre, "maskmovdqu {a}, {b}"),
                        a = out(xmm_reg) _, b = out(xmm_reg) _, v = in(reg) v, m = in(reg) mask,
                        in("rdi") $rdi)
                } else {
                    asm!("movq mm1, [{v}]", "movq mm2, [{m}]", concat!($pre, "maskmovq mm1, mm2"),
                        "emms", v = in(reg) v, m = in(reg) mask, in("rdi") $rdi,
                        out("mm1") _, out("mm2") _, out("st(0)") _, out("st(1)") _,
                        out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _,
                        out("st(6)") _, out("st(7)") _)
                }
            }
        };
    }
    match seg {
        Seg::Default | Seg::Di => go!("", to),
        Seg::Ds => go!(".byte 0x3e\n", to),
        Seg::Fs(base) => {
            set_gs(base as i32 as i64 as u64);
            go!(".byte 0x65\n", to.wrapping_sub(base as i32 as i64 as u64));
            set_gs(0);
        }
    }
}

/// tc Rust mode's statements for each form: maskmovq mm1, mm2 and maskmovdqu xmm1, xmm2.
fn rust_mode(ctx: &mut Context, seg: Seg, wide: bool) {
    #[rustfmt::skip]
    match (seg, wide) {
        (Seg::Default | Seg::Ds, false) => {
            ctx.maskmov(ctx.cpu.regs.edi, m64_to_u64(ctx.cpu.mmx.mm1) as u128, m64_to_u64(ctx.cpu.mmx.mm2) as u128, 8);
        }
        (Seg::Fs(_), false) => {
            ctx.maskmov(ctx.cpu.regs.fs_base.wrapping_add(ctx.cpu.regs.edi), m64_to_u64(ctx.cpu.mmx.mm1) as u128, m64_to_u64(ctx.cpu.mmx.mm2) as u128, 8);
        }
        #[cfg(feature = "x64")]
        (Seg::Default | Seg::Ds, true) => {
            ctx.maskmov(ctx.cpu.regs.edi, ctx.cpu64.xmm[1], ctx.cpu64.xmm[2], 16);
        }
        #[cfg(feature = "x64")]
        (Seg::Fs(_), true) => {
            ctx.maskmov(ctx.cpu.regs.fs_base.wrapping_add(ctx.cpu.regs.edi), ctx.cpu64.xmm[1], ctx.cpu64.xmm[2], 16);
        }
        // 16-bit addressing in 32-bit code: Rust mode has it in flat DOS programs only, where
        // the address is gen_addr's (tests_addr16.rs).
        _ => unreachable!("{seg:?} {wide}"),
    };
}

fn mix(x: &mut u64) -> u64 {
    *x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *x;
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

fn wide_random(r: &mut u64) -> u128 {
    mix(r) as u128 | (mix(r) as u128) << 64
}

fn run_step(ctx: &mut Context, bytes: &[u8]) {
    let i = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:02x?}");
    step(ctx, &i);
}

fn maskmov(wide: bool) {
    let _serial = serial();
    let mut ctx = crate::test_context();
    let mut r = 0x2716 + wide as u64;
    let sign = u128::from_le_bytes([0x80; 16]);
    let offsets = (PAGE - 17..PAGE + 2).chain([0, 1, 7, 2 * PAGE - 9, LEN - 16]);
    for (seg, at) in offsets.flat_map(|a| SEGS.map(|s| (s, a))) {
        for k in 0..12 {
            let mask = match k {
                0 => 0,
                1 => !0,
                2 => sign,
                3 => !sign,
                // One byte alone, on either side of a boundary.
                4 => 0x80 << (8 * (mix(&mut r) % 16)),
                _ => wide_random(&mut r),
            };
            let v = wide_random(&mut r);
            let mut before = Box::new(Pages([0; LEN]));
            for b in before.0.chunks_exact_mut(8) {
                b.copy_from_slice(&mix(&mut r).to_le_bytes());
            }
            let mut host = Box::new(Pages(before.0));
            native(&mut host, at, seg, wide, v, mask);
            if mask & sign == 0 {
                assert!(host.0 == before.0, "the host wrote by an empty mask");
            }
            for rust in [false, true] {
                if rust && seg == Seg::Di {
                    continue;
                }
                for (o, b) in before.0.iter().enumerate() {
                    ctx.memory.write::<u8>(AT + o as u32, *b);
                }
                let to = AT + at as u32;
                let (edi, fs_base) = match seg {
                    Seg::Fs(base) => (to.wrapping_sub(base), base),
                    Seg::Di => (0xabcd_0000 | to, 0),
                    _ => (to, 0),
                };
                ctx.cpu.regs.edi = edi;
                ctx.cpu.regs.fs_base = fs_base;
                if wide {
                    #[cfg(feature = "x64")]
                    {
                        ctx.cpu64.xmm[1] = v;
                        ctx.cpu64.xmm[2] = mask;
                    }
                } else {
                    ctx.cpu.mmx.mm1 = m64(v as u64);
                    ctx.cpu.mmx.mm2 = m64(mask as u64);
                }
                if rust {
                    rust_mode(&mut ctx, seg, wide);
                } else {
                    let mut c = match seg {
                        Seg::Default => vec![],
                        Seg::Ds => vec![0x3e],
                        Seg::Fs(_) => vec![0x64],
                        Seg::Di => vec![0x67],
                    };
                    if wide {
                        c.push(0x66);
                    }
                    c.extend([0x0f, 0xf7, 0xca]);
                    run_step(&mut ctx, &c);
                }
                assert_eq!(ctx.cpu.regs.edi, edi, "edi is only read");
                for (o, want) in host.0.iter().enumerate() {
                    let got = ctx.memory.read::<u8>(AT + o as u32);
                    assert_eq!(
                        got,
                        *want,
                        "{} {seg:?} at {at:#x}, byte {o:#x}: v {v:x} mask {mask:x}",
                        if rust { "Rust mode" } else { "interpreter" }
                    );
                }
            }
        }
    }
    ctx.cpu.regs.fs_base = 0;
}

#[test]
fn maskmovq_native() {
    maskmov(false);
}

#[cfg(feature = "x64")]
#[test]
fn maskmovdqu_native() {
    maskmov(true);
}

/// movdq2q mm1, xmm2 and movq2dq xmm1, mm2.
#[cfg(feature = "x64")]
#[test]
fn movdq2q_movq2dq_native() {
    let _serial = serial();
    let mut ctx = crate::test_context();
    let mut r = 0x2717;
    for _ in 0..200 {
        let (x, m, old) = (wide_random(&mut r), mix(&mut r), wide_random(&mut r));
        let (mut dq2q, mut q2dq) = (0u64, old);
        // SAFETY: registers and these locals only; emms leaves the x87 unit as it was.
        unsafe {
            asm!("movdqu {t}, [{x}]", "movdq2q mm1, {t}", "movq [{d}], mm1",
                "movq mm2, [{m}]", "movdqu {t}, [{q}]", "movq2dq {t}, mm2", "movdqu [{q}], {t}",
                "emms", t = out(xmm_reg) _, x = in(reg) &x, m = in(reg) &m,
                d = in(reg) &mut dq2q, q = in(reg) &mut q2dq,
                out("mm1") _, out("mm2") _, out("st(0)") _, out("st(1)") _,
                out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _,
                out("st(6)") _, out("st(7)") _)
        }
        for rust in [false, true] {
            ctx.cpu64.xmm[2] = x;
            ctx.cpu64.xmm[1] = old;
            ctx.cpu.mmx.mm1 = m64(!x as u64);
            ctx.cpu.mmx.mm2 = m64(m);
            if rust {
                #[rustfmt::skip]
                {
                    ctx.cpu.mmx.mm1 = m64(ctx.cpu64.xmm[2] as u64);
                    ctx.cpu64.xmm[1] = m64_to_u64(ctx.cpu.mmx.mm2) as u128;
                };
            } else {
                run_step(&mut ctx, &[0xf2, 0x0f, 0xd6, 0xca]);
                run_step(&mut ctx, &[0xf3, 0x0f, 0xd6, 0xca]);
            }
            assert_eq!(m64_to_u64(ctx.cpu.mmx.mm1), dq2q, "movdq2q, rust {rust}");
            assert_eq!(ctx.cpu64.xmm[1], q2dq, "movq2dq, rust {rust}");
        }
    }
}
