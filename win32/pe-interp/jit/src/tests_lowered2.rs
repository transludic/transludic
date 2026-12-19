//! HBM's next fallbacks after the packed and x87 lowering (lane 27; bench at 9b514271), each
//! lowered with no fallback and matched against the interpreter (`check`, every init):
//!
//! `pushad_popad`: pushad stores eax, ecx, edx, ebx, the original esp, ebp, esi, edi below esp
//! and popad loads them back skipping esp (Intel SDM vol. 2B PUSHA/PUSHAD, vol. 2B POPA/POPAD:
//! "the value on the stack for the ESP register is ignored"; esp moves by 32 either way).
//!
//! `packed_lowered2`: paddsw/psubsw (signed word saturation, SDM vol. 2B PADDSB/PADDSW,
//! PSUBSB/PSUBSW), punpcklbw/punpckhbw (bytes of the low/high half interleaved, the destination's
//! first; SDM vol. 2B PUNPCKLBW..), in MMX and XMM forms, from a register, itself and memory.
//! The interpreter's paddsw/psubsw are the host's _mm_adds_epi16/_mm_subs_epi16 (runtime
//! ops/mmx.rs), the hardware's answer.

use iced_x86::code_asm::*;

use crate::tests_exec::{case, check};

#[test]
fn pushad_popad() {
    let v = vec![
        case("pushad popad", |a| {
            a.pushad()?;
            a.mov(eax, dword_ptr(esp + 12))?;
            a.mov(ecx, dword_ptr(esp + 28))?;
            a.mov(edx, dword_ptr(esp))?;
            a.add(dword_ptr(esp + 4), 3i32)?;
            a.mov(dword_ptr(esp + 12), 0x1234i32)?;
            a.popad()?;
            a.ret()
        }),
        // popad ignores the stacked esp; pushad stores the esp it started with.
        case("esp slot", |a| {
            a.mov(dword_ptr(esp - 20), 0i32)?;
            a.mov(ebx, esp)?;
            a.pushad()?;
            a.mov(dword_ptr(esp + 12), 7i32)?;
            a.mov(eax, dword_ptr(esp + 12))?;
            a.popad()?;
            a.sub(ebx, esp)?;
            a.pushad()?;
            a.pushad()?;
            a.popad()?;
            a.mov(esi, dword_ptr(esp + 12))?;
            a.popad()?;
            a.ret()
        }),
    ];
    check(v, true);
}

#[test]
fn packed_lowered2() {
    let v = vec![
        case("paddsw psubsw", |a| {
            a.paddsw(mm0, mm1)?;
            a.paddsw(mm2, mm2)?;
            a.paddsw(mm3, qword_ptr(esi + 6))?;
            a.paddsw(xmm0, xmm1)?;
            a.paddsw(xmm2, xmm2)?;
            a.paddsw(xmm3, xmmword_ptr(esi + 0x10))?;
            a.psubsw(mm4, mm5)?;
            a.psubsw(mm6, mm6)?;
            a.psubsw(mm7, qword_ptr(esi + 0xa))?;
            a.psubsw(xmm4, xmm5)?;
            a.psubsw(xmm6, xmmword_ptr(esi + 0x20))?;
            a.psubsw(xmm7, xmm0)?;
            a.ret()
        }),
        // Saturating edges from the integer registers: VALS words 0x7fff, 0x8000, 0xffff.
        case("paddsw psubsw edges", |a| {
            a.movd(mm0, eax)?;
            a.movd(mm1, ebx)?;
            a.movd(mm2, edx)?;
            a.punpckldq(mm0, mm1)?;
            a.punpckldq(mm1, mm2)?;
            a.movq(mm3, mm0)?;
            a.paddsw(mm0, mm1)?;
            a.psubsw(mm3, mm1)?;
            a.movd(xmm0, eax)?;
            a.movd(xmm1, ebx)?;
            a.paddsw(xmm0, xmm1)?;
            a.psubsw(xmm1, xmm0)?;
            a.ret()
        }),
        case("punpck bw", |a| {
            a.punpcklbw(mm0, mm1)?;
            a.punpcklbw(mm2, mm2)?;
            a.punpcklbw(mm3, dword_ptr(esi + 5))?;
            a.punpcklbw(xmm0, xmm1)?;
            a.punpcklbw(xmm2, xmmword_ptr(esi + 0x10))?;
            a.punpckhbw(mm4, mm5)?;
            a.punpckhbw(mm6, qword_ptr(esi + 3))?;
            a.punpckhbw(xmm3, xmm4)?;
            a.punpckhbw(xmm5, xmm5)?;
            a.punpckhbw(xmm6, xmmword_ptr(esi + 0x20))?;
            a.ret()
        }),
    ];
    check(v, true);
}
