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

/// A real-mode COM program at 823:0 (linear 8230h) with each (offset, bytes) of `blocks` as a
/// block of its own, SMC detection run.
fn real_mode(blocks: &[(u16, &[u8])]) -> crate::State {
    use crate::{Block, BlockType, Instr, Module, State};
    let mut state = State {
        module: Module::DOS(crate::DOSModule {
            is_com: true,
            psp_segment: 0x813,
            load_segment: 0x823,
            stack_segment: 0x823,
            stack_pointer: 0xfffe,
            entry_point: 0x100,
            code_memory: 0x8230..0x18230,
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x8230, 0x10000);
    for &(ofs, bytes) in blocks {
        let ip = state.module.local_addr(ofs as u32);
        state.mem.write_bytes(ip.to_addr(), bytes);
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(16, bytes, ofs as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: ip.with_local(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        state.blocks.insert(
            ip.to_addr(),
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state.detect_smc();
    state
}

/// Issue 1765: a store into a jcc's displacement retargets it. That byte decides where the
/// branch goes (codegen bakes the target), so the jcc is a site, checked in function mode.
#[test]
fn patched_branch_displacement_is_a_site() {
    let s = state(
        &[0xc6, 0x05, 0x01, 0x18, 0x00, 0x00, 0x00, 0xc3], // mov byte [1801h], 0; ret
        &[
            (0x1800, &[0x75, 0x01]), // jnz 1803h
            (0x1802, &[0xc3]),       // ret
            (0x1803, &[0xc3]),       // ret
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let text = func_text(&s, 0x1800);
    assert!(
        text.contains("translation_gap(ctx, 0x1800, \"smc: "),
        "{text}"
    );
}

/// Issue 1765: `mov [1801h], eax` retargets a call rel32 (a register store: no variant). The
/// call is a site, interpreted when its bytes differ.
#[test]
fn patched_call_target_is_a_site() {
    let s = state(
        &[0xa3, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], eax; ret
        &[(0x1800, &[0xe8, 0xfb, 0x07, 0x00, 0x00, 0xc3])], // call 2000h; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!((s.smc_sites[0].start, s.smc_sites[0].end), (0x1800, 0x1805));
    let text = block_text(&s, 0x1800);
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
}

/// Issue 1765, real mode: `mov byte cs:[0105h], 20h` retargets `jmp short`. Real-mode code
/// has no sites: the jmp isn't taken as a patched immediate (it would bake the old target
/// silently); detect_smc16 warns that it's translated as the image has it.
#[test]
fn real_mode_patched_jmp_is_not_an_immediate() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xc6, 0x06, 0x05, 0x01, 0x20]), // mov byte cs:[0105h], 20h
        (0x104, &[0xeb, 0x00]),                         // jmp short 0106h
    ]);
    assert!(s.smc_writable16.is_empty(), "{:x?}", s.smc_writable16);
}
