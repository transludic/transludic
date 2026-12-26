//! 64-bit `lock`-prefixed read-modify-write instructions, `xadd`, and `prefetch*` (H515),
//! checked against the host x86-64 processor (tests_long_hw.rs), plus IR atomicity and
//! multi-thread CAS verification.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::llvm_long;
use crate::tests_long_hw::{Case, assemble, case, check, lay, lower};
use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use runtime::Context;

/// Locked `add`, `sub`, `and`, `or`, `xor` in 8/16/32/64-bit sizes (register and immediate
/// sources, plus edge values 0, -1, INT_MIN, INT_MAX).
fn locked_alu() -> Vec<Case> {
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
fn locked_unary() -> Vec<Case> {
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
fn xadd_cases() -> Vec<Case> {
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
fn locked_bits() -> Vec<Case> {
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
fn prefetches() -> Vec<Case> {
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
