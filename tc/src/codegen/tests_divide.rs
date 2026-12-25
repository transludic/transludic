//! Divide errors (issue 1528): div/idiv check for #DE before writing any register and hand it
//! to Context::divide_error, in block and function mode; the normal path stays on locals.

use super::CodeGen;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::HashMap;

/// A flat DOS module (32-bit) whose code is `code` at 0x1000, cut into blocks at `cuts`.
fn state(code: &[u8], cuts: &[usize]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut bounds = cuts.to_vec();
    bounds.push(code.len());
    let mut at = 0;
    for &end in &bounds {
        let instrs: Vec<Instr> = iced_x86::Decoder::with_ip(
            32,
            &code[at..end],
            0x1000 + at as u64,
            iced_x86::DecoderOptions::NONE,
        )
        .into_iter()
        .map(|iced| Instr {
            ip: crate::IP::Flat(iced.ip32()),
            iced,
            hint: None,
        })
        .collect();
        state.blocks.insert(
            0x1000 + at as u32,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
        at = end;
    }
    state
}

/// The function-mode text of the function at 0x1000.
fn function_text(state: &State) -> String {
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(state, false, true, false);
    let f = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    cg.gen_function(f, &part, &state.blocks, &HashMap::new());
    cg.buf.clone()
}

/// `idiv ebp` (0x1000, 2 bytes; SSHOCK.EXE's faulting 49e335) then `ret`.
const IDIV_EBP_RET: [u8; 3] = [0xf7, 0xfd, 0xc3];

#[test]
fn function_mode_delivers_the_fault_and_keeps_the_fast_path_local() {
    let text = function_text(&state(&IDIV_EBP_RET, &[]));
    let at = text.find("'de: {").expect(&text);
    let body = &text[at..];
    // The check comes before any register is written.
    let check = body.find("match idiv32(x, y)").expect(&text);
    let store = body.find("regs.eax = q as u32;").expect(&text);
    assert!(check < store, "{text}");
    // The fast path isn't wrapped in a full sync (localize's needs_sync): no spill right
    // before the division.
    let before = &text[..at];
    let line_start = before.rfind('\n').unwrap_or(0);
    assert!(
        !text[line_start..at].contains("spill"),
        "the division is behind a spill:\n{text}"
    );
    // Slow path: spill everything and the flags, call the hook with the instruction's address
    // (a fault: Intel SDM vol. 3A 6.15) and the next one's, then resume in place, leave, or
    // complete truncated.
    let slow = &body[body.find("None => {").expect(&text)..];
    let spill = slow.find("regs.spill(&mut ctx.cpu.regs);").expect(&text);
    let flags = slow
        .find("flags.spill_arith(&mut ctx.cpu.flags);")
        .or_else(|| slow.find("ctx.cpu.flags = flags.to_flags();"))
        .expect(&text);
    let call = slow
        .find("ctx.divide_error(0x1000, 0x1002, y == 0)")
        .expect(&text);
    assert!(spill < call && flags < call, "{text}");
    let resume = slow.find("Some(to) if to == 0x1002 =>").expect(&text);
    let reload = slow.find("regs.reload(&ctx.cpu.regs);").expect(&text);
    let brk = slow.find("break 'de").expect(&text);
    assert!(resume < reload && reload < brk, "{text}");
    assert!(
        slow.contains("flags = LFlags::from_flags(ctx.cpu.flags);"),
        "{text}"
    );
    assert!(
        slow.contains("Some(to) => { ctx.unwinding = true; return to; }"),
        "{text}"
    );
    assert!(slow.contains("idiv32_truncated(x, y)"), "{text}");
    assert!(!text.contains("@DE "), "placeholder left:\n{text}");
}

#[test]
fn block_mode_delivers_the_fault() {
    let state = state(&IDIV_EBP_RET, &[]);
    let mut cg = CodeGen::new(&state, false, false, false);
    cg.gen_block(&state.blocks[&0x1000]);
    let text = &cg.buf;
    assert!(
        text.contains(
            "match ctx.divide_error(0x1000, 0x1002, y == 0) { None => idiv32_truncated(x, y), \
             Some(to) if to == 0x1002 => break 'de, Some(to) => return ctx.indirect32(to) }"
        ),
        "{text}"
    );
    assert!(!text.contains("@DE "), "placeholder left:\n{text}");
}

/// Operand sizes and signedness pick the checked helper; 8-bit divides AX.
#[test]
fn each_size_and_sign() {
    for (code, f, x) in [
        (&[0xf6, 0xf1][..], "div8", "regs.get_ax()"), // div cl
        (&[0x66, 0xf7, 0xf1][..], "div16", "regs.get_dx_ax()"), // div cx
        (&[0xf7, 0xf1][..], "div32", "regs.get_edx_eax()"), // div ecx
        (&[0xf6, 0xf9][..], "idiv8", "regs.get_ax() as i16"), // idiv cl
        (&[0x66, 0xf7, 0xf9][..], "idiv16", "regs.get_dx_ax() as i32"),
    ] {
        let mut bytes = code.to_vec();
        bytes.push(0xc3);
        let text = function_text(&state(&bytes, &[]));
        assert!(text.contains(&format!("match {f}(x, y)")), "{f}:\n{text}");
        assert!(text.contains(&format!("let x = {x};")), "{f}:\n{text}");
        assert!(
            text.contains(&format!("{f}_truncated(x, y)")),
            "{f}:\n{text}"
        );
    }
}

/// A jump to an address that is no block (SSHOCK.EXE's divide-error handler jumps to an
/// instruction it has just written, which then branches on the flags the handler set) hands
/// the flags over with the registers.
#[test]
fn jump_to_an_unknown_block_spills_the_flags() {
    // 0x1000: dec bh; jmp 0x2000 (no block there)
    let code = [0xfe, 0xcf, 0xe9, 0xf9, 0x0f, 0x00, 0x00];
    let text = function_text(&state(&code, &[]));
    let exit = text.find("return ctx.dispatch(0x2000)").expect(&text);
    let line = &text[text[..exit].rfind('\n').unwrap_or(0)..exit];
    assert!(
        line.contains("flags.spill_arith(&mut ctx.cpu.flags);")
            || line.contains("ctx.cpu.flags = flags.to_flags();"),
        "flags not spilled:\n{text}"
    );
}
