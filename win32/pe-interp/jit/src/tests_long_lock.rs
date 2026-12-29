//! 64-bit `lock`-prefixed read-modify-write instructions, `xadd`, and `prefetch*` (H515),
//! checked against the host x86-64 processor (tests_long_hw.rs), plus IR atomicity and
//! multi-thread CAS verification.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::llvm_long;
use crate::tests_long_hw::{Case, assemble, case, check, inputs, lay, lower, translate};
use iced_x86::code_asm::*;
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use runtime::Context;

/// Locked `add`, `sub`, `and`, `or`, `xor` in 8/16/32/64-bit sizes (register and immediate
/// sources, plus edge values 0, -1, INT_MIN, INT_MAX).
pub(crate) fn locked_alu() -> Vec<Case> {
    vec![
        case("lock add reg 8/16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lock().add(byte_ptr(rsi), cl)?;
            a.lock().add(word_ptr(rsi + 2), cx)?;
            a.lock().add(dword_ptr(rsi + 4), ecx)?;
            a.lock().add(qword_ptr(rsi + 8), rcx)?;
            a.ret()
        }),
        case("lock add imm and edges 8/16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x120)?;
            a.mov(byte_ptr(rsi), 0x7fu8 as i32)?;
            a.lock().add(byte_ptr(rsi), 1)?;
            a.mov(word_ptr(rsi + 2), 0xffffu16 as i32)?;
            a.lock().add(word_ptr(rsi + 2), 1)?;
            a.mov(dword_ptr(rsi + 4), 0x7fff_ffffi32)?;
            a.lock().add(dword_ptr(rsi + 4), 1)?;
            a.mov(rax, 0x8000_0000_0000_0000u64)?;
            a.mov(qword_ptr(rsi + 8), rax)?;
            a.lock().add(qword_ptr(rsi + 8), -1)?;
            a.ret()
        }),
        case("lock sub reg and edges 8/16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x140)?;
            a.lock().sub(byte_ptr(rsi), dl)?;
            a.lock().sub(word_ptr(rsi + 2), dx)?;
            a.lock().sub(dword_ptr(rsi + 4), edx)?;
            a.lock().sub(qword_ptr(rsi + 8), rdx)?;
            a.mov(rax, 0x8000_0000_0000_0000u64)?;
            a.mov(qword_ptr(rsi + 16), rax)?;
            a.lock().sub(qword_ptr(rsi + 16), 1)?;
            a.ret()
        }),
        case("lock sub imm 8/16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x160)?;
            a.mov(byte_ptr(rsi), 0)?;
            a.lock().sub(byte_ptr(rsi), 1)?;
            a.mov(word_ptr(rsi + 2), 0x8000u16 as i32)?;
            a.lock().sub(word_ptr(rsi + 2), 1)?;
            a.mov(dword_ptr(rsi + 4), 0)?;
            a.lock().sub(dword_ptr(rsi + 4), 0)?;
            a.mov(qword_ptr(rsi + 8), 0)?;
            a.lock().sub(qword_ptr(rsi + 8), -1)?;
            a.ret()
        }),
        case("lock and/or/xor reg and imm 8/16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x180)?;
            a.stc()?;
            a.lock().and(byte_ptr(rsi), r8b)?;
            a.stc()?;
            a.lock().and(word_ptr(rsi + 2), 0x0ff0)?;
            a.stc()?;
            a.lock().and(dword_ptr(rsi + 4), r8d)?;
            a.stc()?;
            a.lock().and(qword_ptr(rsi + 8), r8)?;
            a.stc()?;
            a.lock().or(byte_ptr(rsi + 16), 0x81u8 as i32)?;
            a.stc()?;
            a.lock().or(word_ptr(rsi + 18), r9w)?;
            a.stc()?;
            a.lock().or(dword_ptr(rsi + 20), 0x55aa_0000i32)?;
            a.stc()?;
            a.lock().or(qword_ptr(rsi + 24), r9)?;
            a.stc()?;
            a.lock().xor(byte_ptr(rsi + 32), r10b)?;
            a.stc()?;
            a.lock().xor(word_ptr(rsi + 34), 0x5555)?;
            a.stc()?;
            a.lock().xor(dword_ptr(rsi + 36), r10d)?;
            a.stc()?;
            a.lock().xor(qword_ptr(rsi + 40), -1)?;
            a.ret()
        }),
        // Check each logical op's final flags (CF=0, OF=0, ZF/SF/PF).
        case("lock and/or/xor zero result flags", |a, l| {
            a.mov(rsi, l.data + 0x1c0)?;
            a.mov(rax, r14)?;
            a.mov(qword_ptr(rsi), rax)?;
            a.stc()?;
            a.lock().xor(qword_ptr(rsi), rax)?;
            a.ret()
        }),
        case("lock or sign/parity flags", |a, l| {
            a.mov(rsi, l.data + 0x1c8)?;
            a.mov(qword_ptr(rsi), 0)?;
            a.stc()?;
            a.lock().or(qword_ptr(rsi), r14)?;
            a.ret()
        }),
        case("lock and flags", |a, l| {
            a.mov(rsi, l.data + 0x1d0)?;
            a.mov(qword_ptr(rsi), r14)?;
            a.stc()?;
            a.lock().and(qword_ptr(rsi), r15)?;
            a.ret()
        }),
    ]
}

/// `lock inc`, `lock dec` (preserving CF), `lock not` (preserving ALL flags), and `lock neg`
/// (exact CF/OF/ZF/SF/PF on 0, 1, -1, INT_MIN, INT_MAX) in 8/16/32/64-bit sizes.
pub(crate) fn locked_unary() -> Vec<Case> {
    vec![
        case("lock inc preserves CF=0 and CF=1 (8/16/32/64)", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(byte_ptr(rsi), 0x7fu8 as i32)?;
            a.clc()?;
            a.lock().inc(byte_ptr(rsi))?;
            a.setc(r8b)?;
            a.seto(r12b)?;
            a.mov(byte_ptr(rsi + 1), 0xffu8 as i32)?;
            a.stc()?;
            a.lock().inc(byte_ptr(rsi + 1))?;
            a.setc(r9b)?;
            a.setz(r13b)?;
            a.mov(word_ptr(rsi + 2), 0x7fff)?;
            a.stc()?;
            a.lock().inc(word_ptr(rsi + 2))?;
            a.mov(dword_ptr(rsi + 4), 0xffff_ffffu32 as i32)?;
            a.clc()?;
            a.lock().inc(dword_ptr(rsi + 4))?;
            a.mov(rax, i64::MAX as u64)?;
            a.mov(qword_ptr(rsi + 8), rax)?;
            a.stc()?;
            a.lock().inc(qword_ptr(rsi + 8))?;
            a.ret()
        }),
        case("lock inc final flags with CF=0", |a, l| {
            a.mov(rsi, l.data + 0x120)?;
            a.mov(rax, -1i64 as u64)?;
            a.mov(qword_ptr(rsi), rax)?;
            a.clc()?;
            a.lock().inc(qword_ptr(rsi))?;
            a.ret()
        }),
        case("lock dec preserves CF=0 and CF=1 (8/16/32/64)", |a, l| {
            a.mov(rsi, l.data + 0x140)?;
            a.mov(byte_ptr(rsi), 0x80u8 as i32)?;
            a.stc()?;
            a.lock().dec(byte_ptr(rsi))?;
            a.mov(word_ptr(rsi + 2), 0)?;
            a.clc()?;
            a.lock().dec(word_ptr(rsi + 2))?;
            a.mov(dword_ptr(rsi + 4), 0x8000_0000u32 as i32)?;
            a.stc()?;
            a.lock().dec(dword_ptr(rsi + 4))?;
            a.mov(rax, 1u64)?;
            a.mov(qword_ptr(rsi + 8), rax)?;
            a.stc()?;
            a.lock().dec(qword_ptr(rsi + 8))?;
            a.ret()
        }),
        case("lock dec final flags with CF=0 on INT_MIN", |a, l| {
            a.mov(rsi, l.data + 0x160)?;
            a.mov(rax, i64::MIN as u64)?;
            a.mov(qword_ptr(rsi), rax)?;
            a.clc()?;
            a.lock().dec(qword_ptr(rsi))?;
            a.ret()
        }),
        case("lock not preserves all flags (8/16/32/64)", |a, l| {
            a.mov(rsi, l.data + 0x180)?;
            a.cmp(r14, r15)?;
            a.lock().not(byte_ptr(rsi))?;
            a.lock().not(word_ptr(rsi + 2))?;
            a.lock().not(dword_ptr(rsi + 4))?;
            a.lock().not(qword_ptr(rsi + 8))?;
            a.ret()
        }),
        case("lock neg 8/16/32/64 on data", |a, l| {
            a.mov(rsi, l.data + 0x1a0)?;
            a.lock().neg(byte_ptr(rsi))?;
            a.lock().neg(word_ptr(rsi + 2))?;
            a.lock().neg(dword_ptr(rsi + 4))?;
            a.lock().neg(qword_ptr(rsi + 8))?;
            a.ret()
        }),
        case("lock neg 0 clears CF and sets ZF", |a, l| {
            a.mov(rsi, l.data + 0x1c0)?;
            a.mov(qword_ptr(rsi), 0)?;
            a.stc()?;
            a.lock().neg(qword_ptr(rsi))?;
            a.ret()
        }),
        case("lock neg INT_MIN sets CF and OF (8/16/32/64)", |a, l| {
            a.mov(rsi, l.data + 0x1d0)?;
            a.mov(byte_ptr(rsi), 0x80u8 as i32)?;
            a.lock().neg(byte_ptr(rsi))?;
            a.seto(r8b)?;
            a.setc(r9b)?;
            a.mov(word_ptr(rsi + 2), 0x8000u16 as i32)?;
            a.lock().neg(word_ptr(rsi + 2))?;
            a.seto(r10b)?;
            a.setc(r11b)?;
            a.mov(dword_ptr(rsi + 4), 0x8000_0000u32 as i32)?;
            a.lock().neg(dword_ptr(rsi + 4))?;
            a.seto(r12b)?;
            a.setc(r13b)?;
            a.mov(rax, i64::MIN as u64)?;
            a.mov(qword_ptr(rsi + 8), rax)?;
            a.lock().neg(qword_ptr(rsi + 8))?;
            a.ret()
        }),
        case("lock neg -1 and 1", |a, l| {
            a.mov(rsi, l.data + 0x1f0)?;
            a.mov(dword_ptr(rsi), -1)?;
            a.lock().neg(dword_ptr(rsi))?;
            a.mov(byte_ptr(rsi + 4), 1)?;
            a.lock().neg(byte_ptr(rsi + 4))?;
            a.ret()
        }),
    ]
}

/// `lock xadd` and plain `xadd` across 8/16/32/64-bit, including 32-bit zero extension, 8/16-bit
/// upper-bit preservation, high-byte `ah`/`bh`, same-register aliasing, and base-register
/// aliasing (`[rax], eax` / `[rax], rax`).
pub(crate) fn xadd_cases() -> Vec<Case> {
    vec![
        case("lock xadd 8/16/32/64 and upper bits", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lock().xadd(byte_ptr(rsi), al)?;
            a.lock().xadd(byte_ptr(rsi + 1), bh)?;
            a.lock().xadd(word_ptr(rsi + 2), cx)?;
            a.lock().xadd(dword_ptr(rsi + 4), edx)?;
            a.lock().xadd(qword_ptr(rsi + 8), r8)?;
            a.lock().xadd(byte_ptr(rsi + 16), r9b)?;
            a.lock().xadd(word_ptr(rsi + 18), r10w)?;
            a.lock().xadd(dword_ptr(rsi + 20), r11d)?;
            a.ret()
        }),
        case("lock xadd flags on overflow/carry/zero", |a, l| {
            a.mov(rsi, l.data + 0x130)?;
            a.mov(rax, r14)?;
            a.mov(qword_ptr(rsi), r15)?;
            a.lock().xadd(qword_ptr(rsi), rax)?;
            a.ret()
        }),
        case("lock xadd with src aliasing memory base", |a, l| {
            a.mov(rax, l.data + 0x140)?;
            a.lock().xadd(dword_ptr(rax), eax)?;
            a.mov(rcx, l.data + 0x148)?;
            a.lock().xadd(qword_ptr(rcx), rcx)?;
            a.ret()
        }),
        case("plain xadd mem aliasing and same/sub registers", |a, l| {
            a.mov(rax, l.data + 0x160)?;
            a.xadd(dword_ptr(rax), eax)?;
            a.mov(rcx, l.data + 0x168)?;
            a.xadd(qword_ptr(rcx), rcx)?;
            a.xadd(r8, r8)?;
            a.xadd(r9d, r9d)?;
            a.xadd(r10w, r10w)?;
            a.xadd(r11b, r11b)?;
            a.xadd(ah, al)?;
            a.xadd(dl, dh)?;
            a.ret()
        }),
    ]
}

/// `lock bts`, `lock btr`, `lock btc` in 16/32/64-bit sizes with both immediate bit offsets and
/// signed register bit offsets (0, 1, width-1, width, width+3, -1, -17, -65).
pub(crate) fn locked_bits() -> Vec<Case> {
    vec![
        case("lock bts/btr/btc imm8 16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.cmp(r14, r15)?;
            a.lock().bts(word_ptr(rsi), 0)?;
            a.setc(r8b)?;
            a.lock().bts(word_ptr(rsi), 15)?;
            a.lock().bts(word_ptr(rsi), 0xff)?;
            a.lock().btr(dword_ptr(rsi + 4), 0)?;
            a.lock().btr(dword_ptr(rsi + 4), 31)?;
            a.lock().btr(dword_ptr(rsi + 4), 35)?;
            a.lock().btc(qword_ptr(rsi + 8), 0)?;
            a.lock().btc(qword_ptr(rsi + 8), 63)?;
            a.cmp(r14, r15)?;
            a.lock().btc(qword_ptr(rsi + 8), 0x81)?;
            a.ret()
        }),
        case("lock bts reg signed offsets 16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x200)?;
            for off in [0i16, 1, 15, 16, 19, -1, -17, -65] {
                a.mov(cx, off as u16 as u32)?;
                a.lock().bts(word_ptr(rsi), cx)?;
                a.adc(r8, 0)?;
            }
            for off in [0i32, 1, 31, 32, 35, -1, -17, -65] {
                a.mov(ecx, off as u32)?;
                a.lock().bts(dword_ptr(rsi + 0x40), ecx)?;
                a.adc(r9, 0)?;
            }
            for off in [0i64, 1, 63, 64, 67, -1, -17, -65] {
                a.mov(rcx, off as u64)?;
                a.cmp(r14, r15)?;
                a.lock().bts(qword_ptr(rsi + 0x80), rcx)?;
                a.adc(r10, 0)?;
            }
            a.ret()
        }),
        case("lock btr reg signed offsets 16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x200)?;
            for off in [0i16, 1, 15, 16, 19, -1, -17, -65] {
                a.mov(dx, off as u16 as u32)?;
                a.lock().btr(word_ptr(rsi), dx)?;
                a.adc(r8, 0)?;
            }
            for off in [0i32, 1, 31, 32, 35, -1, -17, -65] {
                a.mov(edx, off as u32)?;
                a.lock().btr(dword_ptr(rsi + 0x40), edx)?;
                a.adc(r9, 0)?;
            }
            for off in [0i64, 1, 63, 64, 67, -1, -17, -65] {
                a.mov(rdx, off as u64)?;
                a.lock().btr(qword_ptr(rsi + 0x80), rdx)?;
                a.adc(r10, 0)?;
            }
            a.ret()
        }),
        case("lock btc reg signed offsets 16/32/64", |a, l| {
            a.mov(rsi, l.data + 0x200)?;
            for off in [0i16, 1, 15, 16, 19, -1, -17, -65] {
                a.mov(bx, off as u16 as u32)?;
                a.lock().btc(word_ptr(rsi), bx)?;
                a.adc(r8, 0)?;
            }
            for off in [0i32, 1, 31, 32, 35, -1, -17, -65] {
                a.mov(ebx, off as u32)?;
                a.lock().btc(dword_ptr(rsi + 0x40), ebx)?;
                a.adc(r9, 0)?;
            }
            for off in [0i64, 1, 63, 64, 67, -1, -17, -65] {
                a.mov(rbx, off as u64)?;
                a.cmp(r14, r15)?;
                a.lock().btc(qword_ptr(rsi + 0x80), rbx)?;
                a.adc(r10, 0)?;
            }
            a.ret()
        }),
        // Verify ZF is preserved across lock bts/btr/btc (SDM leaves ZF unaffected).
        case("lock bts/btr/btc preserve ZF", |a, l| {
            a.mov(rsi, l.data + 0x200)?;
            a.mov(rcx, -17i64 as u64)?;
            a.cmp(r14, r15)?;
            a.lock().btc(qword_ptr(rsi), rcx)?;
            a.ret()
        }),
    ]
}

/// `prefetch*` lowered as no-ops (registers, flags and memory untouched).
pub(crate) fn prefetches() -> Vec<Case> {
    vec![case("prefetch* are no-ops", |a, l| {
        a.mov(rsi, l.data + 0x100)?;
        a.cmp(r14, r15)?;
        a.prefetchnta(ptr(rsi))?;
        a.prefetcht0(ptr(rsi + 64))?;
        a.prefetcht1(ptr(rsi + 128))?;
        a.prefetcht2(ptr(rsi + 192))?;
        a.prefetchw(ptr(rsi + 256))?;
        a.prefetchwt1(ptr(rsi + 320))?;
        a.prefetch(ptr(rsi + 384))?;
        a.ret()
    })]
}

#[test]
fn locked_alu_cases() {
    check(locked_alu(), "long-lock-alu");
}

#[test]
fn locked_unary_cases() {
    check(locked_unary(), "long-lock-unary");
}

#[test]
fn xadd_host_cases() {
    check(xadd_cases(), "long-lock-xadd");
}

#[test]
fn locked_bit_cases() {
    check(locked_bits(), "long-lock-bits");
}

#[test]
fn prefetch_cases() {
    check(prefetches(), "long-prefetch");
}

/// One locked instruction per case (preceded by `cmp r14, r15` so every modified and untouched
/// flag is compared directly against the processor) across 8, 16, 32 and 64 bits, including
/// `inc`/`dec` CF preservation at 8/16/32 bits and `bts`/`btr`/`btc` ZF preservation (H517).
pub(crate) fn locked_width_flags() -> Vec<Case> {
    let mut v: Vec<Case> = Vec::new();
    let mut add = |name: &str, f: fn(&mut CodeAssembler) -> Result<(), IcedError>| {
        v.push(case(name, move |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.cmp(r14, r15)?;
            f(a)?;
            a.ret()
        }));
    };
    // lock add (reg & imm) at 8/16/32/64
    add("lock add r8", |a| a.lock().add(byte_ptr(rsi), cl));
    add("lock add r16", |a| a.lock().add(word_ptr(rsi), cx));
    add("lock add r32", |a| a.lock().add(dword_ptr(rsi), ecx));
    add("lock add r64", |a| a.lock().add(qword_ptr(rsi), rcx));
    add("lock add imm8", |a| a.lock().add(byte_ptr(rsi), 0x7f));
    add("lock add imm16", |a| a.lock().add(word_ptr(rsi), 0x7fff));
    add("lock add imm32", |a| a.lock().add(dword_ptr(rsi), -1));
    // lock sub (reg & imm) at 8/16/32/64
    add("lock sub r8", |a| a.lock().sub(byte_ptr(rsi), dl));
    add("lock sub r16", |a| a.lock().sub(word_ptr(rsi), dx));
    add("lock sub r32", |a| a.lock().sub(dword_ptr(rsi), edx));
    add("lock sub r64", |a| a.lock().sub(qword_ptr(rsi), rdx));
    add("lock sub imm8", |a| a.lock().sub(byte_ptr(rsi), 1));
    add("lock sub imm16", |a| a.lock().sub(word_ptr(rsi), -1));
    add("lock sub imm32", |a| a.lock().sub(dword_ptr(rsi), 0x8000));
    // lock and / or / xor at 8/16/32/64
    add("lock and 8", |a| a.lock().and(byte_ptr(rsi), r8b));
    add("lock and 16", |a| a.lock().and(word_ptr(rsi), r8w));
    add("lock and 32", |a| a.lock().and(dword_ptr(rsi), r8d));
    add("lock and 64", |a| a.lock().and(qword_ptr(rsi), r8));
    add("lock or 8", |a| a.lock().or(byte_ptr(rsi), r9b));
    add("lock or 16", |a| a.lock().or(word_ptr(rsi), r9w));
    add("lock or 32", |a| a.lock().or(dword_ptr(rsi), r9d));
    add("lock or 64", |a| a.lock().or(qword_ptr(rsi), r9));
    add("lock xor 8", |a| a.lock().xor(byte_ptr(rsi), r10b));
    add("lock xor 16", |a| a.lock().xor(word_ptr(rsi), r10w));
    add("lock xor 32", |a| a.lock().xor(dword_ptr(rsi), r10d));
    add("lock xor 64", |a| a.lock().xor(qword_ptr(rsi), r10));
    // lock inc / dec at 8/16/32/64 (cmp r14, r15 varies CF across inputs)
    add("lock inc 8", |a| a.lock().inc(byte_ptr(rsi)));
    add("lock inc 16", |a| a.lock().inc(word_ptr(rsi)));
    add("lock inc 32", |a| a.lock().inc(dword_ptr(rsi)));
    add("lock inc 64", |a| a.lock().inc(qword_ptr(rsi)));
    add("lock dec 8", |a| a.lock().dec(byte_ptr(rsi)));
    add("lock dec 16", |a| a.lock().dec(word_ptr(rsi)));
    add("lock dec 32", |a| a.lock().dec(dword_ptr(rsi)));
    add("lock dec 64", |a| a.lock().dec(qword_ptr(rsi)));
    // lock inc / dec wrap with explicit CF=0 and CF=1 at 8/16/32 bits
    add("lock inc 8 wrap cf0", |a| {
        a.mov(byte_ptr(rsi), 0xffu8 as i32)?;
        a.clc()?;
        a.lock().inc(byte_ptr(rsi))
    });
    add("lock inc 16 wrap cf1", |a| {
        a.mov(word_ptr(rsi), 0xffffu16 as i32)?;
        a.stc()?;
        a.lock().inc(word_ptr(rsi))
    });
    add("lock inc 32 of cf0", |a| {
        a.mov(dword_ptr(rsi), 0x7fff_ffffi32)?;
        a.clc()?;
        a.lock().inc(dword_ptr(rsi))
    });
    add("lock dec 8 zero cf1", |a| {
        a.mov(byte_ptr(rsi), 0)?;
        a.stc()?;
        a.lock().dec(byte_ptr(rsi))
    });
    add("lock dec 16 int_min cf0", |a| {
        a.mov(word_ptr(rsi), 0x8000u16 as i32)?;
        a.clc()?;
        a.lock().dec(word_ptr(rsi))
    });
    add("lock dec 32 zero cf1", |a| {
        a.mov(dword_ptr(rsi), 0)?;
        a.stc()?;
        a.lock().dec(dword_ptr(rsi))
    });
    // lock not at 8/16/32/64 (all flags untouched)
    add("lock not 8", |a| a.lock().not(byte_ptr(rsi)));
    add("lock not 16", |a| a.lock().not(word_ptr(rsi)));
    add("lock not 32", |a| a.lock().not(dword_ptr(rsi)));
    add("lock not 64", |a| a.lock().not(qword_ptr(rsi)));
    // lock neg at 8/16/32/64 (data, 0, INT_MIN)
    add("lock neg 8", |a| a.lock().neg(byte_ptr(rsi)));
    add("lock neg 16", |a| a.lock().neg(word_ptr(rsi)));
    add("lock neg 32", |a| a.lock().neg(dword_ptr(rsi)));
    add("lock neg 64", |a| a.lock().neg(qword_ptr(rsi)));
    add("lock neg 8 zero", |a| {
        a.mov(byte_ptr(rsi), 0)?;
        a.stc()?;
        a.lock().neg(byte_ptr(rsi))
    });
    add("lock neg 16 int_min", |a| {
        a.mov(word_ptr(rsi), 0x8000u16 as i32)?;
        a.clc()?;
        a.lock().neg(word_ptr(rsi))
    });
    add("lock neg 32 int_min", |a| {
        a.mov(dword_ptr(rsi), 0x8000_0000u32 as i32)?;
        a.clc()?;
        a.lock().neg(dword_ptr(rsi))
    });
    // lock xadd at 8/16/32/64
    add("lock xadd 8", |a| a.lock().xadd(byte_ptr(rsi), al));
    add("lock xadd 8 high", |a| a.lock().xadd(byte_ptr(rsi), bh));
    add("lock xadd 16", |a| a.lock().xadd(word_ptr(rsi), cx));
    add("lock xadd 32", |a| a.lock().xadd(dword_ptr(rsi), edx));
    add("lock xadd 64", |a| a.lock().xadd(qword_ptr(rsi), r8));
    // lock bts / btr / btc at 16/32/64 (ZF preserved, CF updated)
    add("lock bts 16 imm", |a| a.lock().bts(word_ptr(rsi), 13));
    add("lock bts 32 imm", |a| a.lock().bts(dword_ptr(rsi), 29));
    add("lock bts 64 imm", |a| a.lock().bts(qword_ptr(rsi), 61));
    add("lock btr 16 imm", |a| a.lock().btr(word_ptr(rsi), 11));
    add("lock btr 32 imm", |a| a.lock().btr(dword_ptr(rsi), 27));
    add("lock btr 64 imm", |a| a.lock().btr(qword_ptr(rsi), 59));
    add("lock btc 16 imm", |a| a.lock().btc(word_ptr(rsi), 9));
    add("lock btc 32 imm", |a| a.lock().btc(dword_ptr(rsi), 25));
    add("lock btc 64 imm", |a| a.lock().btc(qword_ptr(rsi), 57));
    for (name, f) in [
        (
            "lock bts 16 reg",
            (|a: &mut CodeAssembler| a.lock().bts(word_ptr(rsi), cx))
                as fn(&mut CodeAssembler) -> Result<(), IcedError>,
        ),
        ("lock btr 32 reg", |a| a.lock().btr(dword_ptr(rsi), ecx)),
        ("lock bts 64 reg", |a| a.lock().bts(qword_ptr(rsi), rcx)),
        ("lock btr 64 reg", |a| a.lock().btr(qword_ptr(rsi), rcx)),
    ] {
        v.push(case(name, move |a, l| {
            a.mov(rsi, l.data + 0x200)?;
            a.mov(rcx, -17i64 as u64)?;
            a.cmp(r14, r15)?;
            f(a)?;
            a.ret()
        }));
    }
    v
}

/// Locked operands with 67h 32-bit addressing, SIB scaled index, RIP-relative + immediate, and
/// misaligned 8-byte locked accesses (H517).
pub(crate) fn locked_addressing() -> Vec<Case> {
    let rip_imm = |code: Code, disp: u64, imm: u64, kind: OpKind| {
        let mut i = Instruction::default();
        i.set_code(code);
        i.set_has_lock_prefix(true);
        i.set_op_kind(0, OpKind::Memory);
        i.set_memory_base(Register::RIP);
        i.set_memory_displacement64(disp);
        i.set_memory_displ_size(8);
        i.set_op_kind(1, kind);
        match kind {
            OpKind::Immediate8 => i.set_immediate8(imm as u8),
            OpKind::Immediate8to32 => i.set_immediate8to32(imm as i32),
            OpKind::Immediate32to64 => i.set_immediate32to64(imm as i64),
            _ => unreachable!(),
        }
        i
    };
    vec![
        case("lock 67h 32-bit addressing (base and SIB32)", |a, l| {
            a.mov(esi, (l.data + 0x100) as u32)?;
            a.mov(ebx, (l.data + 0x200) as u32)?;
            a.mov(edi, 2u32)?;
            a.cmp(r14, r15)?;
            a.lock().add(dword_ptr(esi + 0x40), ecx)?;
            a.lock().xadd(word_ptr(esi + 0x44), dx)?;
            a.lock().inc(qword_ptr(ebx + edi * 8 + 0x30))?;
            a.lock().bts(dword_ptr(ebx + edi * 8 + 0x38), 19)?;
            a.ret()
        }),
        case("lock 64-bit SIB scaled index", |a, l| {
            a.mov(rbx, l.data + 0x200)?;
            a.mov(rdi, 3u64)?;
            a.cmp(r14, r15)?;
            a.lock().add(qword_ptr(rbx + rdi * 8 + 0x30), rcx)?;
            a.lock().xadd(qword_ptr(rbx + rdi * 8 + 0x38), rax)?;
            a.lock().neg(dword_ptr(rbx + rdi * 4 + 0x50))?;
            a.lock().btr(word_ptr(rbx + rdi * 2 + 0x60), 7)?;
            a.ret()
        }),
        case("lock RIP-relative with immediate (add64)", move |a, l| {
            a.cmp(r14, r15)?;
            a.add_instruction(rip_imm(
                Code::Add_rm64_imm32,
                l.data + 0x380,
                0x1234_5678,
                OpKind::Immediate32to64,
            ))?;
            a.ret()
        }),
        case("lock RIP-relative with immediate (or8)", move |a, l| {
            a.cmp(r14, r15)?;
            a.add_instruction(rip_imm(
                Code::Or_rm8_imm8,
                l.data + 0x388,
                0x81,
                OpKind::Immediate8,
            ))?;
            a.ret()
        }),
        case("lock RIP-relative with immediate (sub32)", move |a, l| {
            a.cmp(r14, r15)?;
            a.add_instruction(rip_imm(
                Code::Sub_rm32_imm8,
                l.data + 0x38c,
                7,
                OpKind::Immediate8to32,
            ))?;
            a.ret()
        }),
        case("lock RIP-relative with immediate (bts64)", move |a, l| {
            a.cmp(r14, r15)?;
            a.add_instruction(rip_imm(
                Code::Bts_rm64_imm8,
                l.data + 0x390,
                5,
                OpKind::Immediate8,
            ))?;
            a.ret()
        }),
        case("lock misaligned 8-byte accesses", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.cmp(r14, r15)?;
            a.lock().add(qword_ptr(rsi + 3), rcx)?;
            a.lock().xadd(qword_ptr(rsi + 13), rax)?;
            a.lock().inc(qword_ptr(rsi + 25))?;
            a.lock().neg(qword_ptr(rsi + 39))?;
            a.lock().bts(qword_ptr(rsi + 51), 17)?;
            a.ret()
        }),
        // Single misaligned 8-byte locked op right before ret so its flags are checked directly.
        case("lock misaligned 8-byte add flags", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.cmp(r14, r15)?;
            a.lock().add(qword_ptr(rsi + 5), rcx)?;
            a.ret()
        }),
    ]
}

#[test]
fn locked_width_flag_cases() {
    check(locked_width_flags(), "long-lock-widths");
}

#[test]
fn locked_addressing_cases() {
    check(locked_addressing(), "long-lock-addr");
}

/// Locked memory operands with a `gs:` segment prefix add `Regs64::gs_base` (the harness puts
/// it at `data + 0x800`; H517).
#[test]
fn locked_gs_segment() {
    let l = lay();
    let cases = vec![case("lock gs", |a, _| {
        a.lock().add(qword_ptr(0x30).gs(), rcx)?;
        a.mov(edx, 0x10)?;
        a.lock().inc(dword_ptr(rdx + 0x30).gs())?;
        a.lock().xadd(word_ptr(0x48).gs(), ax)?;
        a.lock().bts(qword_ptr(0x50).gs(), 5)?;
        a.ret()
    })];
    let built = assemble(&cases, &l);
    let (mut xl, _lib) = translate(&built, "long-lock-gs", true, &|_| {});
    for (state, mem) in inputs(&l) {
        let (out, after) = xl.run(built[0].start, &state, &mem);
        let mut expect = mem.clone();
        let q0 = u64::from_le_bytes(expect.data[0x830..0x838].try_into().unwrap());
        expect.data[0x830..0x838].copy_from_slice(&q0.wrapping_add(state.gpr[1]).to_le_bytes());
        let d0 = u32::from_le_bytes(expect.data[0x840..0x844].try_into().unwrap());
        expect.data[0x840..0x844].copy_from_slice(&d0.wrapping_add(1).to_le_bytes());
        let w0 = u16::from_le_bytes(expect.data[0x848..0x84a].try_into().unwrap());
        let ax0 = state.gpr[0] as u16;
        expect.data[0x848..0x84a].copy_from_slice(&w0.wrapping_add(ax0).to_le_bytes());
        let q1 = u64::from_le_bytes(expect.data[0x850..0x858].try_into().unwrap());
        expect.data[0x850..0x858].copy_from_slice(&(q1 | (1u64 << 5)).to_le_bytes());

        assert_eq!(after.data, expect.data, "gs: locked memory mismatch");
        assert_eq!(
            out.gpr[0],
            (state.gpr[0] & !0xffff) | w0 as u64,
            "gs: lock xadd ax mismatch"
        );
        assert_eq!(out.flags & 1, (q1 >> 5) & 1, "gs: lock bts CF mismatch");
    }
}

/// Every locked instruction lowers to the atomic runtime entry (`@tcir_long_locked` for 64-bit,
/// `@tcir_locked` for 8/16/32-bit), never to a plain load/store.
#[test]
fn locked_emits_atomic_calls() {
    let l = lay();
    let cases = vec![
        case("qword", |a, _| {
            a.lock().add(qword_ptr(rsi), rax)?;
            a.lock().sub(qword_ptr(rsi), rax)?;
            a.lock().and(qword_ptr(rsi), rax)?;
            a.lock().or(qword_ptr(rsi), rax)?;
            a.lock().xor(qword_ptr(rsi), rax)?;
            a.lock().inc(qword_ptr(rsi))?;
            a.lock().dec(qword_ptr(rsi))?;
            a.lock().not(qword_ptr(rsi))?;
            a.lock().neg(qword_ptr(rsi))?;
            a.lock().xadd(qword_ptr(rsi), rax)?;
            a.lock().bts(qword_ptr(rsi), rax)?;
            a.lock().btr(qword_ptr(rsi), rax)?;
            a.lock().btc(qword_ptr(rsi), rax)?;
            a.ret()
        }),
        case("narrow", |a, _| {
            a.lock().add(byte_ptr(rsi), al)?;
            a.lock().sub(word_ptr(rsi), ax)?;
            a.lock().and(dword_ptr(rsi), eax)?;
            a.lock().or(byte_ptr(rsi), al)?;
            a.lock().xor(word_ptr(rsi), ax)?;
            a.lock().inc(dword_ptr(rsi))?;
            a.lock().dec(byte_ptr(rsi))?;
            a.lock().not(word_ptr(rsi))?;
            a.lock().neg(dword_ptr(rsi))?;
            a.lock().xadd(dword_ptr(rsi), eax)?;
            a.lock().bts(word_ptr(rsi), ax)?;
            a.lock().btr(dword_ptr(rsi), eax)?;
            a.lock().btc(word_ptr(rsi), 5)?;
            a.ret()
        }),
    ];
    let built = assemble(&cases, &l);
    let f64 = lower(&built[0]).unwrap();
    let (ll64, _) = llvm_long::module(&[f64], true);
    assert_eq!(
        ll64.matches("call i64 @tcir_long_locked(").count(),
        13,
        "{ll64}"
    );
    assert!(!ll64.contains("@tcir_locked("), "{ll64}");

    let fnarrow = lower(&built[1]).unwrap();
    let (lln, _) = llvm_long::module(&[fnarrow], true);
    assert_eq!(lln.matches("call i32 @tcir_locked(").count(), 13, "{lln}");
    assert!(!lln.contains("@tcir_long_locked("), "{lln}");
}

/// Non-memory `lock` prefixes and non-lockable mnemonics (`bt`, `prefetch*`) are refused with
/// `"lock prefix"`.
#[test]
fn invalid_lock_prefixes_are_refused() {
    use crate::front_long::{self, Env, Target};
    use std::collections::{HashMap, HashSet};

    // Raw x86-64 encodings that carry 0xF0 (`lock`) on register destinations or un-lockable ops.
    let raw: &[(&str, &[u8], Mnemonic)] = &[
        (
            "lock add rax, rcx",
            &[0xf0, 0x48, 0x01, 0xc8, 0xc3],
            Mnemonic::Add,
        ),
        (
            "lock xadd rax, rcx",
            &[0xf0, 0x48, 0x0f, 0xc1, 0xc8, 0xc3],
            Mnemonic::Xadd,
        ),
        (
            "lock inc rax",
            &[0xf0, 0x48, 0xff, 0xc0, 0xc3],
            Mnemonic::Inc,
        ),
        (
            "lock neg rax",
            &[0xf0, 0x48, 0xf7, 0xd8, 0xc3],
            Mnemonic::Neg,
        ),
        (
            "lock bts rax, rcx",
            &[0xf0, 0x48, 0x0f, 0xab, 0xc8, 0xc3],
            Mnemonic::Bts,
        ),
        (
            "lock bt [rsi], eax",
            &[0xf0, 0x0f, 0xa3, 0x06, 0xc3],
            Mnemonic::Bt,
        ),
        (
            "lock prefetcht0 [rsi]",
            &[0xf0, 0x0f, 0x18, 0x0e, 0xc3],
            Mnemonic::Prefetcht0,
        ),
    ];
    let env = Env {
        direct: &|_| Target::Dispatch,
        hinted: &|_| None,
        siblings: &HashSet::new(),
        spins: &HashMap::new(),
        barriers: &HashSet::new(),
        coverage: None,
    };
    for &(name, bytes, expect) in raw {
        let instrs: Vec<_> = Decoder::with_ip(64, bytes, 0x1000, DecoderOptions::NO_INVALID_CHECK)
            .into_iter()
            .collect();
        assert!(instrs[0].has_lock_prefix(), "{name}: no lock prefix");
        let r = front_long::lower(0x1000, &[(0x1000, instrs.as_slice())], &env).unwrap_err();
        assert_eq!(r.why, "lock prefix", "{name}: {r:?}");
        assert_eq!(r.mnemonic, expect, "{name}: {r:?}");
    }
}

/// `tcir_long_locked` loses no update across concurrent threads, and `LOCKED_NEG` works across
/// all widths.
#[test]
fn tcir_long_locked_is_atomic_and_neg_works() {
    use runtime::tcir::{
        LOCKED_ADD, LOCKED_AND, LOCKED_NEG, LOCKED_OR, LOCKED_SUB, LOCKED_XOR, tcir_locked,
    };
    use runtime::tcir_long::tcir_long_locked;

    const DATA: u32 = 0x2000;
    const N: u64 = 200_000;
    let mut ctx = crate::tests_exec::test_ctx(0);
    ctx.memory.write::<u64>(DATA, 0);
    let st =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) }
            as usize;
    let gate = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| {
                gate.wait();
                for _ in 0..N {
                    unsafe { tcir_long_locked(st as *mut u8, LOCKED_ADD, DATA, 1) };
                }
            });
        }
    });
    assert_eq!(ctx.memory.read::<u64>(DATA), 2 * N);

    // Direct sanity check of every op in tcir_long_locked and LOCKED_NEG in tcir_locked.
    ctx.memory.write::<u64>(DATA, 0x1122_3344_5566_7788);
    let old = unsafe { tcir_long_locked(st as *mut u8, LOCKED_SUB, DATA, 0x88) };
    assert_eq!(old, 0x1122_3344_5566_7788);
    assert_eq!(ctx.memory.read::<u64>(DATA), 0x1122_3344_5566_7700);
    let old = unsafe { tcir_long_locked(st as *mut u8, LOCKED_OR, DATA, 0x00ff) };
    assert_eq!(old, 0x1122_3344_5566_7700);
    assert_eq!(ctx.memory.read::<u64>(DATA), 0x1122_3344_5566_77ff);
    let old = unsafe { tcir_long_locked(st as *mut u8, LOCKED_AND, DATA, 0x00ff_ffff_ffff_ff0f) };
    assert_eq!(old, 0x1122_3344_5566_77ff);
    assert_eq!(ctx.memory.read::<u64>(DATA), 0x0022_3344_5566_770f);
    let old = unsafe { tcir_long_locked(st as *mut u8, LOCKED_XOR, DATA, u64::MAX) };
    assert_eq!(old, 0x0022_3344_5566_770f);
    assert_eq!(ctx.memory.read::<u64>(DATA), !0x0022_3344_5566_770f);
    let old = unsafe { tcir_long_locked(st as *mut u8, LOCKED_NEG, DATA, 0) };
    assert_eq!(old, !0x0022_3344_5566_770f);
    assert_eq!(
        ctx.memory.read::<u64>(DATA),
        0u64.wrapping_sub(!0x0022_3344_5566_770f)
    );

    for (size, init, want) in [
        (1u32, 0x80u32, 0x80u32),
        (1, 0x05, 0xfb),
        (2, 0x8000, 0x8000),
        (2, 0x1234, 0xedcc),
        (4, 0x8000_0000, 0x8000_0000),
        (4, 0x0102_0304, 0xfefd_fcfc),
    ] {
        ctx.memory.write::<u32>(DATA, 0);
        match size {
            1 => ctx.memory.write::<u8>(DATA, init as u8),
            2 => ctx.memory.write::<u16>(DATA, init as u16),
            _ => ctx.memory.write::<u32>(DATA, init),
        }
        let got_old = unsafe { tcir_locked(st as *mut u8, LOCKED_NEG, size, DATA, 0) };
        assert_eq!(got_old, init, "size {size} old");
        let got_new = match size {
            1 => ctx.memory.read::<u8>(DATA) as u32,
            2 => ctx.memory.read::<u16>(DATA) as u32,
            _ => ctx.memory.read::<u32>(DATA),
        };
        assert_eq!(got_new, want, "size {size} new");
    }
}
