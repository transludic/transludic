//! SSE in function mode (issue 2288): the XMM registers live in `ctx.cpu64.xmm`, apart from the
//! general registers and flags function-mode code keeps in locals, so an SSE instruction runs on
//! the locals like any other, with no full register+flags sync around it. The forms that touch
//! the general registers or flags (movd, cvt*2si, pmovmskb, pextrw, pinsrw, comiss/ucomiss) use
//! the locals; only instructions that hand `ctx` to a runtime method (fxsave) keep the sync.

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::HashMap;

/// The function-mode text of `code` (one block at 0x1000) in a 32-bit Windows module, --sse.
fn function_text(code: &[u8]) -> String {
    function_text_in(32, code)
}

/// The function-mode text of `code` (one block at 0x1000) in a `bits`-bit Windows module, --sse.
pub(super) fn function_text_in(bits: u32, code: &[u8]) -> String {
    function_text_of(
        WindowsModule {
            bits,
            ..Default::default()
        },
        code,
    )
}

/// As `function_text_in`, in `module`.
pub(super) fn function_text_of(module: WindowsModule, code: &[u8]) -> String {
    let bits = module.bits;
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut state = State {
        module: Module::Windows(module),
        ..Default::default()
    };
    let instrs: Vec<Instr> =
        iced_x86::Decoder::with_ip(bits, code, 0x1000, iced_x86::DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: crate::IP::Flat(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
    state.blocks.insert(
        0x1000,
        Block {
            name: None,
            ty: BlockType::Instrs(instrs),
        },
    );
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(&state, false, true, false);
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    cg.buf.clone()
}

/// The text generated for the first instruction of `code` (followed by `ret`) in function mode:
/// from its `// address instruction` comment to the next instruction's, plus the line before the
/// comment when it's localize's full sync (which wraps the instruction, comment included).
fn instr_text(code: &[u8]) -> String {
    instr_text_in(32, code)
}

/// instr_text in a `bits`-bit module.
pub(super) fn instr_text_in(bits: u32, code: &[u8]) -> String {
    let mut bytes = code.to_vec();
    bytes.push(0xc3); // ret
    let text = function_text_in(bits, &bytes);
    let first = iced_x86::Decoder::with_ip(bits, code, 0x1000, iced_x86::DecoderOptions::NONE)
        .decode()
        .to_string();
    let at = text
        .find(&format!("{first}\n"))
        .unwrap_or_else(|| panic!("no `{first}` in:\n{text}"));
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let prev = text[..line.saturating_sub(1)]
        .rfind('\n')
        .map_or(0, |i| i + 1);
    let before = &text[prev..line];
    let before = if before.contains("regs.spill") {
        before
    } else {
        ""
    };
    let rest = &text[at..];
    let rest = &rest[rest.find('\n').unwrap() + 1..];
    let end = rest.find("// ").unwrap_or(rest.len());
    format!("{before}{}", &rest[..end])
}

/// No full sync around the instruction: no register spill or reload, no flags round trip, and
/// no general register or flags access left on ctx.
fn assert_local(code: &[u8]) -> String {
    let t = instr_text(code);
    for bad in [
        "spill",
        "reload",
        "to_flags",
        "from_flags",
        "ctx.cpu.regs",
        "ctx.cpu.flags",
    ] {
        assert!(!t.contains(bad), "`{bad}` in {code:02x?}:\n{t}");
    }
    t
}

#[test]
fn pure_xmm_ops_have_no_sync() {
    for code in [
        &[0xf3, 0x0f, 0x5c, 0xc8][..], // subss xmm1, xmm0
        &[0xf3, 0x0f, 0x59, 0xc1],     // mulss xmm0, xmm1
        &[0xf2, 0x0f, 0x58, 0xd3],     // addsd xmm2, xmm3
        &[0x0f, 0x28, 0xc1],           // movaps xmm0, xmm1
        &[0x0f, 0x57, 0xc0],           // xorps xmm0, xmm0
        &[0x0f, 0x58, 0xc1],           // addps xmm0, xmm1
        &[0x0f, 0xc6, 0xc1, 0x1b],     // shufps xmm0, xmm1, 1bh
        &[0x66, 0x0f, 0xfe, 0xc1],     // paddd xmm0, xmm1 (mmx.rs's wide form)
        &[0xf2, 0x0f, 0x5a, 0xc1],     // cvtsd2ss xmm0, xmm1
    ] {
        let t = assert_local(code);
        assert!(t.contains("ctx.cpu64.xmm["), "{code:02x?}:\n{t}");
    }
}

#[test]
fn memory_operands_use_the_local_address() {
    // movss xmm0, [esp+4] / movups [eax+ecx*4], xmm1 / addss xmm0, [ebx]: the address from
    // the local registers, the access through mem.
    for (code, regs) in [
        (&[0xf3, 0x0f, 0x10, 0x44, 0x24, 0x04][..], &["regs.esp"][..]),
        (&[0x0f, 0x11, 0x0c, 0x88], &["regs.eax", "regs.ecx"]),
        (&[0xf3, 0x0f, 0x58, 0x03], &["regs.ebx"]),
    ] {
        let t = assert_local(code);
        assert!(t.contains("mem."), "{code:02x?}:\n{t}");
        assert!(!t.contains("ctx.memory"), "{code:02x?}:\n{t}");
        for r in regs {
            assert!(t.contains(r), "{r} in {code:02x?}:\n{t}");
        }
    }
}

#[test]
fn compares_set_the_local_flags() {
    // comiss xmm0, xmm1 / ucomiss xmm0, [eax] / comisd xmm2, xmm3 / ucomisd xmm0, xmm1: ZF PF CF
    // (and OF SF cleared) into the function's flags locals, which the jcc/setcc after reads.
    for code in [
        &[0x0f, 0x2f, 0xc1][..],
        &[0x0f, 0x2e, 0x00],
        &[0x66, 0x0f, 0x2f, 0xd3],
        &[0x66, 0x0f, 0x2e, 0xc1],
    ] {
        let t = assert_local(code);
        assert!(
            t.contains("ucomi(") && t.contains("&mut flags)"),
            "{code:02x?}:\n{t}"
        );
    }
    // comiss xmm0, xmm1; seta al: the setcc reads the same locals.
    let t = function_text(&[0x0f, 0x2f, 0xc1, 0x0f, 0x97, 0xc0, 0xc3]);
    let cmp = t.find("&mut flags)").expect(&t);
    let set = t[cmp..].find("seta al").expect(&t);
    let after = &t[cmp + set..];
    assert!(after.contains("flags.contains(Flags::CF)"), "{t}");
}

#[test]
fn moves_between_general_and_xmm_registers_use_the_locals() {
    // (code, the local registers it must read or write)
    for (code, regs) in [
        (&[0x66, 0x0f, 0x7e, 0xc0][..], "regs.eax ="), // movd eax, xmm0
        (&[0x66, 0x0f, 0x6e, 0xc1], "regs.ecx"),       // movd xmm0, ecx
        (&[0xf3, 0x0f, 0x2c, 0xc1], "regs.eax ="),     // cvttss2si eax, xmm1
        (&[0xf2, 0x0f, 0x2d, 0xd0], "regs.edx ="),     // cvtsd2si edx, xmm0
        (&[0xf3, 0x0f, 0x2a, 0xc2], "regs.edx"),       // cvtsi2ss xmm0, edx
        (&[0xf2, 0x0f, 0x2a, 0xc6], "regs.esi"),       // cvtsi2sd xmm0, esi
        (&[0x66, 0x0f, 0xd7, 0xc0], "regs.eax ="),     // pmovmskb eax, xmm0
        (&[0x0f, 0x50, 0xd9], "regs.ebx ="),           // movmskps ebx, xmm1
        (&[0x66, 0x0f, 0xc5, 0xc0, 0x03], "regs.eax ="), // pextrw eax, xmm0, 3
        (&[0x66, 0x0f, 0xc4, 0xc1, 0x02], "regs.ecx"), // pinsrw xmm0, ecx, 2
    ] {
        let t = assert_local(code);
        assert!(t.contains(regs), "`{regs}` in {code:02x?}:\n{t}");
        assert!(t.contains("ctx.cpu64.xmm["), "{code:02x?}:\n{t}");
    }
}

#[test]
fn context_methods_keep_the_sync() {
    // fxsave [eax] hands ctx to a runtime method that reads the CPU state: still synced.
    let t = instr_text(&[0x0f, 0xae, 0x00]);
    assert!(t.contains("spill") && t.contains("reload"), "{t}");
}
