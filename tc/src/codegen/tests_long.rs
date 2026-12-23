//! 64-bit code in function mode (issue 890): rax..r15 and gs_base live in `Regs64` locals, so an
//! instruction that only reads and writes them (and the flags, memory and xmm registers) runs on
//! the locals with no 16-register spill/reload around it. Instructions implemented as Context
//! methods (string ops, cpuid) keep the sync.

use super::tests_sse::{function_text_in, instr_text_in};

/// No full sync around the 64-bit instruction `code`: no register spill or reload, no flags
/// round trip, and no register or flags access left on ctx. Returns its text.
fn assert_local64(code: &[u8]) -> String {
    let t = instr_text_in(64, code);
    for bad in [
        "spill",
        "reload",
        "to_flags",
        "from_flags",
        "ctx.cpu64.regs",
        "ctx.cpu.regs",
        "ctx.cpu.flags",
    ] {
        assert!(!t.contains(bad), "`{bad}` in {code:02x?}:\n{t}");
    }
    t
}

#[test]
fn integer_ops_run_on_the_locals() {
    // (code, a local access it must make)
    for (code, want) in [
        (&[0x48, 0x01, 0xc8][..], "regs.rax"),         // add rax, rcx
        (&[0x4c, 0x29, 0xc3], "regs.rbx"),             // sub rbx, r8
        (&[0x48, 0x8b, 0x44, 0x24, 0x08], "regs.rsp"), // mov rax, [rsp+8]
        (&[0x89, 0xc8], "regs.rax"),                   // mov eax, ecx (zero-extends)
        (&[0x48, 0x0f, 0xaf, 0xc1], "regs.rax"),       // imul rax, rcx
        (&[0x48, 0xf7, 0xe1], "regs.rdx"),             // mul rcx
        (&[0x48, 0x8d, 0x04, 0x8a], "regs.rdx"),       // lea rax, [rdx+rcx*4]
        (&[0x48, 0x85, 0xc0], "flags"),                // test rax, rax
        (&[0x48, 0x0f, 0x44, 0xc1], "regs.rcx"),       // cmove rax, rcx
        (&[0x53], "push64(&mut regs"),                 // push rbx
        (&[0x5b], "pop64(&mut regs"),                  // pop rbx
        (
            &[0x65, 0x48, 0x8b, 0x04, 0x25, 0x30, 0, 0, 0],
            "regs.gs_base",
        ), // mov rax, gs:[30h]
    ] {
        let t = assert_local64(code);
        assert!(t.contains(want), "`{want}` in {code:02x?}:\n{t}");
    }
}

#[test]
fn sse_runs_on_the_locals() {
    for code in [
        &[0xf3, 0x0f, 0x10, 0x04, 0x88][..], // movss xmm0, [rax+rcx*4]
        &[0xf2, 0x0f, 0x59, 0xc1],           // mulsd xmm0, xmm1
        &[0x66, 0x48, 0x0f, 0x7e, 0xc0],     // movq rax, xmm0
        &[0xf2, 0x48, 0x0f, 0x2c, 0xc1],     // cvttsd2si rax, xmm1
        &[0x0f, 0x2e, 0xc1],                 // ucomiss xmm0, xmm1
    ] {
        let t = assert_local64(code);
        assert!(t.contains("ctx.cpu64.xmm["), "{code:02x?}:\n{t}");
    }
}

#[test]
fn context_methods_keep_the_sync() {
    // cpuid and rep movsq are Context methods on the real CPU state: still synced, on the
    // 64-bit registers.
    for code in [&[0x0f, 0xa2][..], &[0xf3, 0x48, 0xa5]] {
        let t = instr_text_in(64, code);
        assert!(
            t.contains("regs.spill64(&mut ctx.cpu64.regs)")
                && t.contains("regs.reload64(&ctx.cpu64.regs)"),
            "{code:02x?}:\n{t}"
        );
    }
}

#[test]
fn retf_in_64_bit_code_stays_on_regs64() {
    // 2876: in 64-bit code, retf (CB) and retf imm16 (CA iw) decode as Retfd/Retfd_imm16 (o32,
    // the 64-bit default operand size for a far return). As a block's terminator they must not
    // take the Win32 far-return arm (func.rs, FlowControl::Return): Regs64 has no esp or cs
    // field and pop32 takes Regs, so that text doesn't compile in a 64-bit module's crate. They
    // stay a translation gap. (The retf alone, so it is the terminator: instr_text_in's
    // trailing ret would make it a mid-block instruction.)
    for code in [&[0xcb][..], &[0xca, 0x08, 0x00]] {
        let t = function_text_in(64, code);
        assert!(
            t.contains("unsupported terminator in function mode")
                && !t.contains("regs.esp")
                && !t.contains("pop32(&mut regs")
                && !t.contains("regs.cs"),
            "{code:02x?}:\n{t}"
        );
    }
}
