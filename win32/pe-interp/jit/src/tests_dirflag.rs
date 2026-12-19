//! cld and std (the direction flag) and `fs:` operands lowered in the front end: the two most
//! common reasons tc functions stayed out of IR mode (Abe: `cld` in 398 functions, before a
//! string op or a call into the CRT; the SEH prologue's `mov eax, fs:[0]` in 358). DF sits outside the pending flag computation (CF PF ZF SF OF), so a computation
//! pending before cld/std must survive it: the cases branch on, or carry, flags computed before.
//! An `fs:` address adds the thread's FS base (Regs::fs_base, the TEB; test_ctx puts it at
//! DATA + 0x80), loads and stores, with and without a base register.
//! Checked against the interpreter (registers, the whole flags word with DF, memory, the exit)
//! from every init, with nothing falling back.

use iced_x86::code_asm::*;

use crate::tests_exec::{case, check};

#[test]
fn cld_std_lowered() {
    check(
        vec![
            case("std", |a| {
                a.std()?;
                a.ret()
            }),
            case("std; cld", |a| {
                a.std()?;
                a.cld()?;
                a.ret()
            }),
            case("sub eax, ebx; std; jb", |a| {
                let mut l = a.create_label();
                a.sub(eax, ebx)?;
                a.std()?;
                a.jb(l)?;
                a.mov(ecx, 7)?;
                a.set_label(&mut l)?;
                a.ret()
            }),
            case("std; add eax, ebx; cld; adc ecx, edx; jo", |a| {
                let mut l = a.create_label();
                a.std()?;
                a.add(eax, ebx)?;
                a.cld()?;
                a.adc(ecx, edx)?;
                a.jo(l)?;
                a.mov(esi, 3)?;
                a.set_label(&mut l)?;
                a.ret()
            }),
            case("cmp eax, ecx; cld; setl; std; sete", |a| {
                a.cmp(eax, ecx)?;
                a.cld()?;
                a.setl(bl)?;
                a.std()?;
                a.sete(dl)?;
                a.ret()
            }),
        ],
        true,
    );
}

#[test]
fn fs_operands_lowered() {
    check(
        vec![
            // The SEH prologue and epilogue (MSVC): link a frame into fs:[0], unlink it.
            case("seh prologue/epilogue", |a| {
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.push(-1)?;
                a.mov(eax, dword_ptr(0).fs())?;
                a.push(eax)?;
                a.mov(dword_ptr(0).fs(), esp)?;
                a.mov(ecx, dword_ptr(esp))?;
                a.mov(dword_ptr(0).fs(), ecx)?;
                a.mov(esp, ebp)?;
                a.pop(ebp)?;
                a.ret()
            }),
            case("fs: loads, base + disp, sizes", |a| {
                a.mov(ebx, 8)?;
                a.mov(eax, dword_ptr(ebx + 0x10).fs())?;
                a.movzx(ecx, byte_ptr(ebx + 3).fs())?;
                a.add(edx, dword_ptr(0x18).fs())?;
                a.ret()
            }),
            // LEA ignores the segment override: ebx + 4, not fs_base + ebx + 4 (review, tcir-front
            // round 1: ea() added fs_base for lea too).
            case("lea eax, fs:[ebx+4]", |a| {
                a.lea(eax, dword_ptr(ebx + 4).fs())?;
                a.ret()
            }),
            case("fs: store then ds: load of the same byte", |a| {
                a.mov(dword_ptr(0x20).fs(), esi)?;
                a.mov(eax, dword_ptr(DATA_FS + 0x20))?;
                a.ret()
            }),
        ],
        true,
    );
}

const DATA_FS: u32 = crate::tests_exec::DATA + 0x80;

/// DF set by std reaching a string op that falls back in the same region (the host's step reads
/// the slot's flags word), then cleared by cld before the next: stosd stores downward, then up.
#[test]
fn df_reaches_fallback_string_op() {
    check(
        vec![case("std; stosd; cld; stosd", |a| {
            a.mov(edi, crate::tests_exec::DATA + 0x40)?;
            a.std()?;
            a.stosd()?;
            a.cld()?;
            a.stosd()?;
            a.ret()
        })],
        false,
    );
}
