//! tc IR's lowerings of the forms front::supported() admits that no other tc-mode test runs
//! (tc's allowlist, tc/src/codegen/tcir.rs tc_supported, admits only forms with a tc-mode
//! test): every cmovcc and setcc, the SSE logic ops, packed single arithmetic, shufps,
//! movmskps/pd and the aligned/unaligned moves, the MMX logic, saturating, multiply, shift and
//! unpack forms, one-operand mul, cbw/cwde, leave, pushad/popad, push imm, sal, scasw, wait,
//! the prefetches, fdivp/fsubrp and the waiting fsave/fstenv; each run whole against the
//! interpreter (tests_tcexec_fns' harness).

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{check, fun};

fn run(name: &str, cases: Vec<(String, Asm)>, runs: usize) {
    let v = cases
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check(name, v, runs);
}

/// Each condition: cmovcc of a dword from memory over a marker (stored after), setcc of a byte
/// in memory, all off one set of flags (mov keeps them).
fn conds(a: &mut CodeAssembler) -> Result<(), IcedError> {
    macro_rules! each {
        ($($cm:ident $sc:ident),*) => {{
            let mut k = 0u32;
            $(
                a.mov(ecx, 0x5a5a_0000 + k)?;
                a.$cm(ecx, dword_ptr(esi + 4 * k))?;
                a.mov(dword_ptr(edi + 4 * k), ecx)?;
                a.$sc(byte_ptr(edi + 0x40 + k))?;
                k += 1;
            )*
            let _ = k;
        }};
    }
    each!(cmovo seto, cmovno setno, cmovb setb, cmovae setae, cmove sete, cmovne setne,
        cmovbe setbe, cmova seta, cmovs sets, cmovns setns, cmovp setp, cmovnp setnp,
        cmovl setl, cmovge setge, cmovle setle, cmovg setg);
    Ok(())
}

/// The sixteen cmovcc and setcc conditions after a compare, an add that may overflow and a
/// test, over the harness's sixteen register sets; register sources too.
#[test]
fn tc_cmov_setcc() {
    run(
        "tc_cmov_setcc",
        vec![
            case("after cmp eax, edx", |a| {
                a.cmp(eax, edx)?;
                conds(a)?;
                a.ret()
            }),
            case("after add eax, edx", |a| {
                a.add(eax, edx)?;
                conds(a)?;
                a.ret()
            }),
            case("after test edx, eax", |a| {
                a.test(edx, eax)?;
                conds(a)?;
                a.ret()
            }),
            case("register sources", |a| {
                a.sub(edx, eax)?;
                a.cmovg(ebx, eax)?;
                a.cmovbe(ecx, edx)?;
                a.cmovp(eax, ebx)?;
                a.cmovns(ebp, ecx)?;
                a.setl(al)?;
                a.seta(dh)?;
                a.setnp(bl)?;
                a.setge(ch)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// andps .. xorpd (register and m128), addps/subps/mulps, subss, shufps by several selectors,
/// movmskps/movmskpd, movapd/movupd/movdqa/movdqu loads and stores, movhpd/movlpd and
/// cvttss2si (register and m32), on the starting XMM bits and the harness's data.
#[test]
fn tc_sse_logic_moves() {
    run(
        "tc_sse_logic_moves",
        vec![
            case("andps andnps orps xorps andpd andnpd orpd xorpd", |a| {
                a.andps(xmm0, xmm1)?;
                a.andnps(xmm1, xmm2)?;
                a.orps(xmm2, xmmword_ptr(esi + 0x10))?;
                a.xorps(xmm3, xmm4)?;
                a.andpd(xmm4, xmmword_ptr(esi + 0x20))?;
                a.andnpd(xmm5, xmmword_ptr(esi + 0x30))?;
                a.orpd(xmm6, xmm7)?;
                a.xorpd(xmm7, xmmword_ptr(esi + 0x40))?;
                a.xorps(xmm1, xmm1)?;
                a.ret()
            }),
            case("addps subps mulps subss", |a| {
                a.addps(xmm0, xmm1)?;
                a.subps(xmm1, xmmword_ptr(esi + 0x10))?;
                a.mulps(xmm2, xmm3)?;
                a.mulps(xmm4, xmmword_ptr(esi + 0x20))?;
                a.addps(xmm5, xmmword_ptr(esi + 0x30))?;
                a.subps(xmm6, xmm6)?;
                a.subss(xmm7, xmm0)?;
                a.subss(xmm3, dword_ptr(esi + 0x0c))?;
                a.ret()
            }),
            case("shufps movmskps movmskpd", |a| {
                a.shufps(xmm0, xmm1, 0x1b)?;
                a.shufps(xmm1, xmm1, 0xe4)?;
                a.shufps(xmm2, xmmword_ptr(esi + 0x10), 0x4e)?;
                a.shufps(xmm3, xmm4, 0x00)?;
                a.shufps(xmm4, xmm5, 0xff)?;
                a.movmskps(eax, xmm5)?;
                a.movmskpd(ecx, xmm6)?;
                a.movmskps(edx, xmm0)?;
                a.movmskpd(ebx, xmm7)?;
                a.ret()
            }),
            case("movapd movupd movdqa movdqu movhpd movlpd cvttss2si", |a| {
                a.movapd(xmm0, xmmword_ptr(esi + 0x20))?;
                a.movupd(xmm1, xmmword_ptr(esi + 0x14))?;
                a.movdqa(xmm2, xmmword_ptr(esi + 0x30))?;
                a.movdqu(xmm3, xmmword_ptr(esi + 0x0c))?;
                a.movapd(xmm4, xmm5)?;
                a.movdqa(xmm5, xmm6)?;
                a.movupd(xmm6, xmm7)?;
                a.movdqu(xmm7, xmm0)?;
                a.movhpd(xmm0, qword_ptr(esi + 0x80))?;
                a.movlpd(xmm1, qword_ptr(esi + 0x88))?;
                a.movapd(xmmword_ptr(edi), xmm2)?;
                a.movupd(xmmword_ptr(edi + 0x14), xmm3)?;
                a.movdqa(xmmword_ptr(edi + 0x30), xmm4)?;
                a.movdqu(xmmword_ptr(edi + 0x44), xmm1)?;
                a.movhpd(qword_ptr(edi + 0x60), xmm0)?;
                a.movlpd(qword_ptr(edi + 0x68), xmm6)?;
                a.cvttss2si(eax, xmm5)?;
                a.cvttss2si(ecx, dword_ptr(esi + 0x18))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// pand pandn por, paddsw psubsw psubusw psubd, pmullw pmulhw pmulhuw (mm and m64), the word
/// and dword shifts by immediates in and past range and by an mm count, the unpacks (mm, m32
/// for the low ones, m64 for the high ones); with and without emms after.
#[test]
fn tc_mmx_ops() {
    run(
        "tc_mmx_ops",
        vec![
            case("logic, saturating, multiplies", |a| {
                a.pand(mm0, mm1)?;
                a.pandn(mm1, qword_ptr(esi + 0x08))?;
                a.por(mm2, mm3)?;
                a.paddsw(mm3, mm4)?;
                a.psubsw(mm4, qword_ptr(esi + 0x10))?;
                a.psubusw(mm5, mm6)?;
                a.psubd(mm6, mm7)?;
                a.pmullw(mm7, mm0)?;
                a.pmulhw(mm0, qword_ptr(esi + 0x18))?;
                a.pmulhuw(mm1, mm2)?;
                a.psubusw(mm2, qword_ptr(esi + 0x20))?;
                a.movq(qword_ptr(edi), mm3)?;
                a.ret()
            }),
            case("shifts", |a| {
                a.psllw(mm0, 1)?;
                a.psllw(mm1, 15)?;
                a.pslld(mm2, 7)?;
                a.pslld(mm3, 32)?;
                a.psrlw(mm4, 16)?;
                a.psrld(mm5, 31)?;
                a.psraw(mm6, 3)?;
                a.psraw(mm7, 20)?;
                a.psrad(mm0, 33)?;
                a.psrad(mm1, 1)?;
                // The immediate forms' results, before the count forms overwrite them.
                for (k, r) in [mm0, mm1, mm2, mm3, mm4, mm5, mm6, mm7]
                    .into_iter()
                    .enumerate()
                {
                    a.movq(qword_ptr(edi + 8 * k as i32), r)?;
                }
                a.movd(mm2, ecx)?;
                a.pslld(mm3, mm2)?;
                a.psrlw(mm4, mm2)?;
                a.psrad(mm5, mm2)?;
                a.psraw(mm6, qword_ptr(esi + 0x28))?;
                a.psllw(mm7, mm2)?;
                a.psrld(mm1, mm2)?;
                a.emms()?;
                a.ret()
            }),
            case("unpacks", |a| {
                a.punpcklbw(mm0, mm1)?;
                a.punpcklwd(mm1, dword_ptr(esi + 0x04))?;
                a.punpckldq(mm2, mm3)?;
                a.punpckhbw(mm3, mm4)?;
                a.punpckhwd(mm4, qword_ptr(esi + 0x08))?;
                a.punpckhdq(mm5, mm6)?;
                a.punpcklbw(mm6, dword_ptr(esi + 0x10))?;
                a.punpckhdq(mm7, qword_ptr(esi + 0x18))?;
                a.ret()
            }),
        ],
        16,
    );
}

/// One-operand mul (8, 16, 32 bits; register and memory: the product and CF = OF), cbw,
/// cwde, sal, scasw, leave, pushad/popad and push imm8/imm32, wait, the prefetches.
#[test]
fn tc_misc_int() {
    run(
        "tc_misc_int",
        vec![
            case("mul", |a| {
                a.mul(cl)?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(dword_ptr(edi + 4), edx)?;
                a.mul(word_ptr(esi + 0x06))?;
                a.mov(dword_ptr(edi + 8), eax)?;
                a.mov(dword_ptr(edi + 0x0c), edx)?;
                a.mul(ebx)?;
                a.mov(dword_ptr(edi + 0x10), eax)?;
                a.mov(dword_ptr(edi + 0x14), edx)?;
                a.mul(dword_ptr(esi + 0x0c))?;
                a.mul(byte_ptr(esi + 0x11))?;
                a.mul(dx)?;
                a.ret()
            }),
            case("cbw cwde sal scasw", |a| {
                a.mov(ebx, eax)?;
                a.cbw()?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(eax, ebx)?;
                a.cwde()?;
                a.mov(dword_ptr(edi + 4), eax)?;
                a.sal(ebx, 3)?;
                a.sal(dx, 1)?;
                a.sal(byte_ptr(esi + 2), cl)?;
                a.scasw()?;
                a.ret()
            }),
            case("leave pushad popad push imm", |a| {
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.sub(esp, 0x10)?;
                a.mov(dword_ptr(ebp - 4), eax)?;
                a.pushad()?;
                a.mov(eax, 0x1234)?;
                a.mov(ecx, dword_ptr(esp + 8))?;
                a.mov(dword_ptr(esp + 0x14), ecx)?;
                a.popad()?;
                a.push(0x7f)?;
                a.push(-2i32)?;
                a.push(0x1234_5678)?;
                a.pop(edx)?;
                a.leave()?;
                a.pop(ebp)?;
                a.ret()
            }),
            case("wait and the prefetches", |a| {
                a.wait()?;
                a.prefetcht0(byte_ptr(esi))?;
                a.prefetcht1(byte_ptr(esi + 0x40))?;
                a.prefetcht2(byte_ptr(edi + ebx))?;
                a.prefetchnta(byte_ptr(esi + 0x80))?;
                a.add(eax, 1)?;
                a.ret()
            }),
        ],
        16,
    );
}

/// fdivp and fsubrp on values loaded first (over the starting stack), and the waiting forms of
/// fstenv and fsave (fsave reinitializes the FPU; the image is in memory).
#[test]
fn tc_x87_wait_pops() {
    run(
        "tc_x87_wait_pops",
        vec![
            case("fdivp fsubrp", |a| {
                a.fld(qword_ptr(esi + 0x80))?;
                a.fld(qword_ptr(esi + 0x88))?;
                a.fdivp(st1, st0)?;
                a.fld(qword_ptr(esi + 0x90))?;
                a.fsubrp(st1, st0)?;
                a.fld(qword_ptr(esi + 0x98))?;
                a.fdivp(st1, st0)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
            case("fstenv fsave", |a| {
                a.fld(qword_ptr(esi + 0xa0))?;
                a.fstenv(ptr(edi + 0x10))?;
                a.fsave(ptr(edi + 0x40))?;
                a.fld1()?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }),
        ],
        16,
    );
}
