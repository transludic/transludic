//! Self-modifying code that rewrites control flow or an immediate codegen bakes (issues
//! 1764-1766): a patched branch (opcode or displacement), `int`/`in`/`out` imm8, `ret imm16`.
//! Such an instruction is either read from memory at run time or checked as an SMC site, with
//! the interpreter behind the check; never silently translated as the image has it.

use super::tests_smc::{block_text, state};
use std::collections::HashMap;

/// The function-mode text of the function at `entry`.
fn func_text(s: &crate::State, entry: u32) -> String {
    let part = super::func::partition(&s.blocks, &s.jump_targets, entry, &[]);
    let mut cg = super::CodeGen::new(s, false, true, false);
    let f = part.funcs.iter().find(|f| f.entry == entry).unwrap();
    cg.gen_function(f, &part, &s.blocks, &HashMap::new());
    cg.buf.clone()
}

/// Issue 1764: `mov byte [1800h], 0EBh` turns the jnz ending a block into jmp short. Function
/// mode checks the terminator's bytes too (as block mode does) and interprets the jmp.
#[test]
fn function_mode_checks_a_patched_terminator() {
    let s = state(
        &[0xc6, 0x05, 0x00, 0x18, 0x00, 0x00, 0xeb, 0xc3], // mov byte [1800h], 0EBh; ret
        &[
            (0x1800, &[0x75, 0x01]), // jnz 1803h
            (0x1802, &[0xc3]),       // ret
            (0x1803, &[0xc3]),       // ret
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!((s.smc_sites[0].start, s.smc_sites[0].end), (0x1800, 0x1802));
    let text = func_text(&s, 0x1800);
    assert!(text.contains("checked only"), "{text}");
    assert!(
        text.contains("translation_gap(ctx, 0x1800, \"smc: "),
        "{text}"
    );
    // Block mode always did.
    let text = block_text(&s, 0x1800);
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
}
