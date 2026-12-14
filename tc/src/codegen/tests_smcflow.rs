//! Self-modifying code that rewrites control flow or an immediate codegen bakes (issues
//! 1764-1766): a patched branch (opcode or displacement), `int`/`in`/`out` imm8, `ret imm16`.
//! Such an instruction is either read from memory at run time or checked as an SMC site, with
//! the interpreter behind the check; never silently translated as the image has it. A patched
//! branch target (issue 1765) is still baked, with a once-per-branch warning.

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

/// Issue 1765 (scope cut; the fix is on tcvariant-fixes): a store into a jcc's displacement
/// retargets it. Codegen bakes the image's target and the jcc isn't a site, but detect_smc
/// records the branch and warns once.
#[test]
fn patched_branch_displacement_warns() {
    let s = state(
        &[0xc6, 0x05, 0x01, 0x18, 0x00, 0x00, 0x00, 0xc3], // mov byte [1801h], 0; ret
        &[
            (0x1800, &[0x75, 0x01]), // jnz 1803h
            (0x1802, &[0xc3]),       // ret
            (0x1803, &[0xc3]),       // ret
        ],
    );
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    assert_eq!(s.smc_baked_branches, vec![0x1800]);
}

/// Issue 1765: `mov [1801h], eax` retargets a call rel32: warned about once, like a jcc.
#[test]
fn patched_call_target_warns() {
    let s = state(
        &[
            0xa3, 0x01, 0x18, 0x00, 0x00, // mov [1801h], eax
            0xc6, 0x05, 0x03, 0x18, 0x00, 0x00, 0x00, // mov byte [1803h], 0
            0xc3, // ret
        ],
        &[(0x1800, &[0xe8, 0xfb, 0x07, 0x00, 0x00, 0xc3])], // call 2000h; ret
    );
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    assert_eq!(s.smc_baked_branches, vec![0x1800]);
}

/// A store into a branch's opcode isn't a target patch: it is a site (issue 1764), no warning.
#[test]
fn patched_branch_opcode_does_not_warn() {
    let s = state(
        &[0xc6, 0x05, 0x00, 0x18, 0x00, 0x00, 0xeb, 0xc3], // mov byte [1800h], 0EBh; ret
        &[
            (0x1800, &[0x75, 0x01]), // jnz 1803h
            (0x1802, &[0xc3]),       // ret
            (0x1803, &[0xc3]),       // ret
        ],
    );
    assert!(
        s.smc_baked_branches.is_empty(),
        "{:x?}",
        s.smc_baked_branches
    );
}

/// Issue 1765, real mode: `mov byte cs:[0109h], 20h` retargets `jmp short`. Real-mode code
/// has no sites: the jmp isn't taken as a patched immediate (it would bake the old target
/// silently); detect_smc16 warns that it's translated as the image has it.
#[test]
fn real_mode_patched_jmp_is_not_an_immediate() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xc6, 0x06, 0x09, 0x01, 0x20]), // mov byte cs:[0109h], 20h
        (0x108, &[0xeb, 0x00]),                         // jmp short 010Ah
    ]);
    assert!(s.smc_writable16.is_empty(), "{:x?}", s.smc_writable16);
    assert_eq!(s.smc_baked_branches.len(), 1, "{:x?}", s.smc_baked_branches);
}

/// Issue 1766, the DOS pattern `mov cs:[intn+1], al; intn: int 0`: the vector is read from
/// memory at run time.
#[test]
fn real_mode_patched_int_vector_is_read() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xa2, 0x07, 0x01]), // mov cs:[0107h], al
        (0x106, &[0xcd, 0x00]),             // int 0
    ]);
    assert_eq!(s.smc_writable16, vec![0x8336..0x8338]);
    let text = block_text(&s, 0x8336);
    assert!(text.contains("::dos::int(ctx, 0x108, "), "{text}");
    assert!(
        text.contains("ctx.memory.read::<u8>(segofs(ctx.cpu.regs.get_cs(), 0x107u16))"),
        "{text}"
    );
}

/// Issue 1766: a patched port of `out imm8, al` and count of `ret imm16` in real mode.
#[test]
fn real_mode_patched_port_and_ret_count_are_read() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xa2, 0x0b, 0x01, 0x2e, 0xa2, 0x0d, 0x01]), // mov cs:[10Bh],al; mov cs:[10Dh],al
        (0x10a, &[0xe6, 0x40]),                                     // out 40h, al
        (0x10c, &[0xc2, 0x04, 0x00]),                               // ret 4
    ]);
    assert_eq!(s.smc_writable16, vec![0x833a..0x833c, 0x833c..0x833f]);
    let out = block_text(&s, 0x833a);
    assert!(
        out.contains("ctx.memory.read::<u8>(segofs(ctx.cpu.regs.get_cs(), 0x10bu16))"),
        "{out}"
    );
    let ret = block_text(&s, 0x833c);
    assert!(
        ret.contains("ctx.memory.read::<u16>(segofs(ctx.cpu.regs.get_cs(), 0x10du16))"),
        "{ret}"
    );
}

/// Issue 1766, flat DOS: a patched `int` vector is read from memory; a patched `ret imm16`
/// (function mode's stack analyses use its count) is a site instead.
#[test]
fn flat_patched_int_is_read_and_ret_count_is_a_site() {
    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], al; ret
        &[(0x1800, &[0xcd, 0x21, 0xc3])],      // int 21h; ret
    );
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    let text = block_text(&s, 0x1800);
    assert!(text.contains("ctx.memory.read::<u8>(0x1801)"), "{text}");
    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], al; ret
        &[(0x1800, &[0xc2, 0x04, 0x00])],      // ret 4
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
}
