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

/// Issue 1765, real mode: `mov byte cs:[0109h], 20h` retargets `jmp short`. Real-mode code
/// has no sites: the jmp isn't taken as a patched immediate (it would bake the old target
/// silently); detect_smc16 warns of the miscompile (issue 1765).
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

/// Thief II's span loop (f_569da9): `mov al, 0B0h; mov ds:[569ECFh], al` retargets the `jg`
/// closing the loop at 569ece, for good. The store's value is a variant of the branch, so the
/// translation takes the patched target too (a goto inside the function) instead of running the
/// loop in the interpreter.
#[test]
fn patched_branch_displacement_is_a_variant() {
    let mut s = state(
        &[0xb0, 0x0d, 0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3], // mov al, 0Dh; mov [1802h], al; ret
        &[
            (0x1800, &[0x49, 0x7f, 0xfd]), // dec ecx; jg 1800h
            (0x1803, &[0xc3]),             // ret
            (0x1810, &[0x42, 0xeb, 0xed]), // inc edx; jmp 1800h
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let site = &s.smc_sites[0];
    assert_eq!((site.start, site.end), (0x1801, 0x1803));
    assert_eq!(site.variants, vec![vec![0x7f, 0xfd], vec![0x7f, 0x0d]]);
    s.add_smc_retarget_edges();
    assert_eq!(s.jump_targets.get(&0x1801), Some(&vec![0x1810]));
    let text = func_text(&s, 0x1800);
    assert!(text.contains("mem.read::<u16>(0x1801) == 0xd7f"), "{text}");
    // The variant's target and the fall-through are gotos inside the function, not nested
    // dispatch calls (a long loop through them would grow the stack).
    assert!(!text.contains("ctx.dispatch("), "{text}");
    assert!(!text.contains("return fn_"), "{text}");
    // The structurer places 1810 (inc edx; jmp 1800h) inside the variant's arm.
    let arm = text.split("(1 retargets)").nth(1).unwrap_or_default();
    let arm = arm
        .split("translation_gap(ctx, 0x1801")
        .next()
        .unwrap_or_default();
    assert!(arm.contains("regs.edx = inc(regs.edx"), "{text}");
    // Other bytes still run in the interpreter.
    assert!(
        text.contains("translation_gap(ctx, 0x1801, \"smc: "),
        "{text}"
    );
}

/// The same retarget in a function the structurer leaves in the dispatcher form (its loop
/// 1804-1806 is entered at 1804 and at 1805): the variant's goto sets pc and continues the
/// loop, or the original jg after it would set pc again (the branch would keep its image
/// target, as both Thief II 569ece and Thief Gold 53f3ae are dispatcher-form functions).
#[test]
fn dispatcher_form_variant_leaves_before_the_original_branch() {
    let mut s = state(
        &[0xb0, 0x08, 0xa2, 0x07, 0x18, 0x00, 0x00, 0xc3], // mov al, 08h; mov [1807h], al; ret
        &[
            (0x1800, &[0x85, 0xc0, 0x74, 0x0c]), // test eax, eax; jz 1810h
            (0x1804, &[0x43]),                   // inc ebx
            (0x1805, &[0x49, 0x7f, 0xfc]),       // dec ecx; jg 1804h
            (0x1808, &[0xc3]),                   // ret
            (0x1810, &[0x42, 0xeb, 0xf2]),       // inc edx; jmp 1805h
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    s.add_smc_retarget_edges();
    let text = func_text(&s, 0x1800);
    assert!(text.contains("loop { match pc {"), "{text}");
    assert!(!text.contains("ctx.dispatch("), "{text}");
    let arm = text.split("(1 retargets)").nth(1).unwrap_or_default();
    let arm = arm.split('\n').nth(1).unwrap_or_default();
    assert!(arm.contains("== 0x87f {"), "{text}");
    // Both ways out of the variant leave the block before the original jg's `pc =`.
    assert!(arm.contains("pc = 0x1810; continue;"), "{text}");
    assert!(arm.contains("pc = 0x1808; continue;"), "{text}");
}

/// The same in a structured function's cold re-entry dispatcher (f_X_r): the retargeted jg at
/// 1802 closes a loop nested in the loop at 1800, so its block is an inner one, which f_X_r
/// holds; the handoff to an inner target sets pc and continues f_X_r's loop as well.
#[test]
fn reentry_dispatcher_variant_leaves_before_the_original_branch() {
    let mut s = state(
        &[0xb0, 0x0c, 0xa2, 0x03, 0x18, 0x00, 0x00, 0xc3], // mov al, 0Ch; mov [1803h], al; ret
        &[
            (0x1800, &[0x40]),             // inc eax
            (0x1801, &[0x49, 0x7f, 0xfd]), // dec ecx; jg 1801h
            (0x1804, &[0x4a, 0x7f, 0xf9]), // dec edx; jg 1800h
            (0x1807, &[0xc3]),             // ret
            (0x1810, &[0x43, 0xeb, 0xee]), // inc ebx; jmp 1801h
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    s.add_smc_retarget_edges();
    let text = func_text(&s, 0x1800);
    let cold = text.split("fn f_1800_r(").nth(1).unwrap_or_default();
    assert!(cold.contains("loop { match pc {"), "{text}");
    let arm = cold.split("(1 retargets)").nth(1).unwrap_or_default();
    let arm = arm.split('\n').nth(1).unwrap_or_default();
    assert!(arm.contains("== 0xc7f {"), "{text}");
    assert!(arm.contains("pc = 0x1810; continue;"), "{text}");
    assert!(arm.contains("pc = 0x1804; continue;"), "{text}");
}

/// A variant whose target isn't one of the function's blocks (here no retarget edge joined it)
/// leaves through the SMC exit to the interpreter: never a call or a nested ctx.dispatch.
#[test]
fn variant_target_outside_the_function_takes_the_smc_exit() {
    let s = state(
        &[0xb0, 0x0d, 0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3], // mov al, 0Dh; mov [1802h], al; ret
        &[
            (0x1800, &[0x49, 0x7f, 0xfd]), // dec ecx; jg 1800h
            (0x1803, &[0xc3]),             // ret
            (0x1810, &[0x42, 0xeb, 0xed]), // inc edx; jmp 1800h
        ],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let text = func_text(&s, 0x1800);
    assert!(!text.contains("ctx.dispatch("), "{text}");
    assert!(!text.contains("return fn_"), "{text}");
    assert!(!text.contains("regs.edx = inc(regs.edx"), "{text}");
    // The variant's arm and any other bytes both exit to the interpreter.
    let arm = text.split("== 0xd7f {").nth(1).unwrap_or_default();
    assert!(
        arm.trim_start().starts_with("return { ") && arm.contains("translation_gap(ctx, 0x1801"),
        "{text}"
    );
}

/// A `mov [abs], r8` of a constant loaded into the register earlier in the block is a constant
/// store (the bytes a variant is made of), as `mov [abs], imm` is.
#[test]
fn constant_register_store_makes_a_variant() {
    let s = state(
        &[0xb0, 0x48, 0xa2, 0x00, 0x18, 0x00, 0x00, 0xc3], // mov al, 48h; mov [1800h], al; ret
        &[(0x1800, &[0x40, 0x4a, 0xc3])],                  // inc eax; dec edx; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!(s.smc_sites[0].variants.len(), 2, "{:x?}", s.smc_sites);
}
