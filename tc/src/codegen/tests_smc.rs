//! Self-modifying code that rewrites instructions (issue 1591, smc.rs): the program's constant
//! stores into opcode and ModRM bytes give translated variants, picked by the guest bytes at
//! run time; bytes no translation matches run in the interpreter.

use crate::{Block, BlockType, Instr, Module, State, WindowsModule};

/// A flat DOS module with code at 1000h..2000h: the writer at 1000h (`stores`), then each
/// (address, bytes) of `blocks` as a block of its own.
pub(super) fn state(stores: &[u8], blocks: &[(u32, &[u8])]) -> State {
    state_with(stores, blocks, &[])
}

/// `state`, with data at 2000h..3000h (the image 1000h..3000h) holding each (address, bytes)
/// of `data`.
pub(super) fn state_with(stores: &[u8], blocks: &[(u32, &[u8])], data: &[(u32, &[u8])]) -> State {
    let (image_base, image_size) = if data.is_empty() {
        (0, 0)
    } else {
        (0x1000, 0x2000)
    };
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            code_memory: 0x1000..0x2000,
            image_base,
            image_size,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    if !data.is_empty() {
        state.mem.reserve("data".into(), 0x2000, 0x1000);
    }
    for (addr, bytes) in data {
        state.mem.write_bytes(*addr, bytes);
    }
    let mut all = vec![(0x1000u32, stores)];
    all.extend_from_slice(blocks);
    for (addr, bytes) in all {
        state.mem.write_bytes(addr, bytes);
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(32, bytes, addr as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
        state.blocks.insert(
            addr,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state.detect_smc();
    state
}

/// The block-mode text of the block at `addr`.
pub(super) fn block_text(state: &State, addr: u32) -> String {
    let mut cg = super::CodeGen::new(state, false, false, false);
    cg.gen_block(&state.blocks[&addr]);
    cg.buf.clone()
}

/// System Shock's u/v setup (f_46cd54) patches `imul esi; dec edx` into `shl eax, N`:
/// `mov word [46d1f3], 0E0C1h; mov [46d1f5], bl`. The translation runs whichever is there.
#[test]
fn opcode_rewrite_gets_a_variant() {
    let s = state(
        &[
            0x66, 0xc7, 0x05, 0x00, 0x18, 0x00, 0x00, 0xc1, 0xe0, // mov word [1800h], 0E0C1h
            0x88, 0x1d, 0x02, 0x18, 0x00, 0x00, // mov [1802h], bl
            0xc3,
        ],
        &[(0x1800, &[0xf7, 0xee, 0x4a, 0xc3])], // imul esi; dec edx; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let site = &s.smc_sites[0];
    assert_eq!((site.start, site.end), (0x1800, 0x1803));
    assert_eq!(
        site.variants,
        vec![vec![0xf7, 0xee, 0x4a], vec![0xc1, 0xe0, 0x4a]]
    );
    let text = block_text(&s, 0x1800);
    // The original's bytes (all three decide it), then the shift's opcode and ModRM; its
    // count (1802h, written from bl) is read from memory.
    assert!(
        text.contains("if ctx.memory.read::<u32>(0x1800) & 0xffffff == 0x4aeef7 {"),
        "{text}"
    );
    assert!(
        text.contains("} else if ctx.memory.read::<u32>(0x1800) & 0xffff == 0xe0c1 {"),
        "{text}"
    );
    assert!(
        text.contains("shl(ctx.cpu.regs.eax, ctx.memory.read::<u8>(0x1802)"),
        "{text}"
    );
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
}

/// Build's mappers swap the registers of their ModRM bytes (`mov byte [m+1], 0C1h`):
/// `mov al, dl` becomes `mov al, cl`.
#[test]
fn modrm_swap_gets_a_variant() {
    let s = state(
        &[0xc6, 0x05, 0x21, 0x18, 0x00, 0x00, 0xc1, 0xc3], // mov byte [1821h], 0C1h
        &[(0x1820, &[0x8a, 0xc2, 0xc3])],                  // mov al, dl; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let text = block_text(&s, 0x1820);
    assert!(
        text.contains("if ctx.memory.read::<u16>(0x1820) == 0xc28a {"),
        "{text}"
    );
    assert!(
        text.contains("} else if ctx.memory.read::<u16>(0x1820) == 0xc18a {"),
        "{text}"
    );
    assert!(text.contains("set_al(ctx.cpu.regs.get_cl())"), "{text}");
}

/// A shift count of 20h or more is a placeholder (the processor masks counts to 5 bits): it's
/// read from memory, not baked.
#[test]
fn placeholder_shift_count_is_read() {
    let s = state(&[0xc3], &[(0x1840, &[0xc1, 0xe0, 0x20, 0xc3])]); // shl eax, 20h
    let text = block_text(&s, 0x1840);
    assert!(text.contains("ctx.memory.read::<u8>(0x1842)"), "{text}");
    // An ordinary count stays baked.
    let s = state(&[0xc3], &[(0x1840, &[0xc1, 0xe0, 0x08, 0xc3])]); // shl eax, 8
    assert!(!block_text(&s, 0x1840).contains("read::<u8>(0x1842)"));
}

/// Bytes no translation matches run in the interpreter: here the only rewrite is a jump
/// (`mov ebx, [ebx+8]` -> `jmp short`), which isn't translated in place.
#[test]
fn unknown_bytes_fall_back_to_the_interpreter() {
    let s = state(
        &[
            0x66, 0xc7, 0x05, 0x30, 0x18, 0x00, 0x00, 0xeb, 0x01, // mov word [1830h], 01EBh
            0xc3,
        ],
        &[(0x1830, &[0x8b, 0x5b, 0x08, 0xc3])], // mov ebx, [ebx+8]; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let text = block_text(&s, 0x1830);
    assert!(
        text.contains("if ctx.memory.read::<u32>(0x1830) & 0xffff == 0x5b8b {"),
        "{text}"
    );
    assert!(!text.contains("} else if"), "{text}");
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1830, \"smc: "),
        "{text}"
    );
}

/// Function mode: the same choice on its locals, the interpreter's exit with every register
/// spilled to ctx (not localized), and the site's registers all synced (regmask).
#[test]
fn function_mode_site() {
    use std::collections::HashMap;
    let s = state(
        &[
            0x66, 0xc7, 0x05, 0x00, 0x18, 0x00, 0x00, 0xc1, 0xe0, // mov word [1800h], 0E0C1h
            0xc3,
        ],
        &[(0x1800, &[0xf7, 0xee, 0x4a, 0xc3])], // imul esi; dec edx; ret
    );
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1800, &[]);
    let mut cg = super::CodeGen::new(&s, false, true, false);
    let f = part.funcs.iter().find(|f| f.entry == 0x1800).unwrap();
    cg.gen_function(f, &part, &s.blocks, &HashMap::new());
    let text = &cg.buf;
    assert!(
        text.contains("if mem.read::<u32>(0x1800) & 0xffffff == 0x4aeef7 {"),
        "{text}"
    );
    assert!(
        text.contains("shl(regs.eax, mem.read::<u8>(0x1802)"),
        "{text}"
    );
    assert!(text.contains("regs.spill(&mut ctx.cpu.regs);"), "{text}");
    assert!(
        text.contains("translation_gap(ctx, 0x1800, \"smc: "),
        "{text}"
    );
}

/// A jump into the middle of a site (here to `dec edx`, the second instruction of 1800..1803):
/// when the bytes don't match, the interpreter resumes at that instruction, so the ones
/// before it don't run twice.
#[test]
fn mid_site_entry_resumes_at_its_own_address() {
    let s = state(
        &[
            0x66, 0xc7, 0x05, 0x00, 0x18, 0x00, 0x00, 0xc1, 0xe0, // mov word [1800h], 0E0C1h
            0xc3,
        ],
        &[
            (0x1800, &[0xf7, 0xee, 0x4a, 0xc3]), // imul esi; dec edx; ret
            (0x1802, &[0x4a, 0xc3]),             // the same dec edx; ret, entered by a jump
        ],
    );
    let text = block_text(&s, 0x1802);
    assert!(text.contains("checked only"), "{text}");
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1802, \"smc: "),
        "{text}"
    );
    assert!(!text.contains("translation_gap_cont(0x1800"), "{text}");
}

/// Flag liveness treats a site's instructions like `int` (a variant or the interpreter runs
/// there and may read any flag): the flags are live into the site, though the original
/// `imul` writes them all. A placeholder shift count (Build's 0FFh, patched at run time,
/// maybe to 0) may keep the flags.
#[test]
fn flags_are_live_into_a_site() {
    let s = state(
        &[
            0x66, 0xc7, 0x05, 0x00, 0x18, 0x00, 0x00, 0xc1, 0xe0, // mov word [1800h], 0E0C1h
            0xc3,
        ],
        &[(0x1800, &[0xf7, 0xee, 0x4a, 0xc3])], // imul esi; dec edx; ret
    );
    let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1800, &[]);
    let _cg = super::CodeGen::new(&s, false, true, false); // registers the sites (in_site)
    let f = part.funcs.iter().find(|f| f.entry == 0x1800).unwrap();
    let live =
        super::flaglive::live_in(&super::dataflow::Cfg::new(f, &s.blocks, &part.jump_targets));
    let all = iced_x86::RflagsBits::CF
        | iced_x86::RflagsBits::PF
        | iced_x86::RflagsBits::ZF
        | iced_x86::RflagsBits::SF
        | iced_x86::RflagsBits::OF;
    assert_eq!(
        live.get(&0x1800).copied().unwrap_or(0) & all,
        all,
        "{live:x?}"
    );
    let shl = |count: u8| {
        iced_x86::Decoder::with_ip(32, &[0xc1, 0xe0, count], 0, iced_x86::DecoderOptions::NONE)
            .decode()
    };
    assert!(super::flaglive::may_keep_flags(&shl(0xff)));
    assert!(!super::flaglive::may_keep_flags(&shl(8)));
}

/// Real-mode code (Fate of Atlantis's image decoders, issue 1597): a `cs:[abs]` store into an
/// instruction's immediate makes the translation read it from memory through cs; a store into
/// an opcode byte leaves the instruction as the image has it (logged).
#[test]
fn real_mode_patched_immediate() {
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
    let blocks: [(u16, &[u8]); 2] = [
        // mov byte ptr cs:[010Ch],3; mov byte ptr cs:[010Dh],90h
        (
            0x100,
            &[
                0x2e, 0xc6, 0x06, 0x0c, 0x01, 0x03, 0x2e, 0xc6, 0x06, 0x0d, 0x01, 0x90,
            ],
        ),
        // shr bl,4; and al,0Fh
        (0x10a, &[0xc0, 0xeb, 0x04, 0x24, 0x0f]),
    ];
    for (ofs, bytes) in blocks {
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
    assert_eq!(state.smc_writable16, vec![0x833a..0x833d]);
    let text = block_text(&state, 0x833a);
    assert!(
        text.contains("shr(ctx.cpu.regs.get_bl(), ctx.memory.read::<u8>(segofs(ctx.cpu.regs.get_cs(), 0x10cu16))"),
        "{text}"
    );
    assert!(text.contains("and(ctx.cpu.regs.get_al(), 0xfu8"), "{text}");
}

/// A variant with a memory operand is translated: System Shock's mappers swap the source
/// register of their texel stores (`mov [ebx+disp], dl` -> `cl`; issue 1591), and the
/// memory operand's implicit ds isn't a reason to interpret it.
#[test]
fn memory_operand_variant_is_translated() {
    let s = state(
        &[0xc6, 0x05, 0x21, 0x18, 0x00, 0x00, 0x8b, 0xc3], // mov byte [1821h], 8Bh
        &[(0x1820, &[0x88, 0x93, 0xef, 0xbe, 0xad, 0xde, 0xc3])], // mov [ebx-21524111h], dl; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let text = block_text(&s, 0x1820);
    assert!(text.contains("} else if "), "{text}");
    assert!(text.contains("ctx.cpu.regs.get_cl()"), "{text}");
}

/// Quake's R_Surf8Patch (issue 2573) stores the colormap into the `mov al, [ecx+12345678h]`
/// of its block loops through a table of operand addresses in data (`LPatchTable8: dd
/// LBPatch0-4, ...`; `mov edx, [ebx]; mov [edx], eax`). A word outside code holding the
/// address of a found instruction's displacement makes that displacement read from memory;
/// without one, or when the address is also an instruction start (another decode), it stays
/// baked.
#[test]
fn patch_table_operand_is_read() {
    let writer: &[u8] = &[0x8b, 0x13, 0x89, 0x02, 0xc3]; // mov edx, [ebx]; mov [edx], eax; ret
    // mov al, [ecx+12345678h]; mov al, [ecx+12345678h]; ret: displacements at 1842h and 1848h.
    let span: &[u8] = &[
        0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0xc3,
    ];
    let reads = [
        "ctx.memory.read::<u32>(0x1842)",
        "ctx.memory.read::<u32>(0x1848)",
    ];
    let s = state(writer, &[(0x1840, span)]);
    let text = block_text(&s, 0x1840);
    assert!(reads.iter().all(|r| !text.contains(r)), "{text}");
    let table: Vec<u8> = [0x1842u32, 0x1848]
        .iter()
        .flat_map(|a| a.to_le_bytes())
        .collect();
    let s = state_with(writer, &[(0x1840, span)], &[(0x2010, &table)]);
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    let text = block_text(&s, 0x1840);
    assert!(reads.iter().all(|r| text.contains(r)), "{text}");
    assert!(!text.contains("0x12345678"), "{text}");
    // 1842h also starts a decode (`js`): a pointer to code, not to an operand; that leaves the
    // 1848h word alone, so neither counts.
    let s = state_with(
        writer,
        &[(0x1840, span), (0x1842, &[0x78, 0x56])],
        &[(0x2010, &table)],
    );
    let text = block_text(&s, 0x1840);
    assert!(reads.iter().all(|r| !text.contains(r)), "{text}");
}

/// The neighbour rule's price (patch_table_targets): a lone word holding an operand's address
/// (a table of one) is taken for chance and not marked, while two such words in a row are. A
/// change to either half is a deliberate change of the rule.
#[test]
fn patch_table_lone_pointer_is_missed() {
    let writer: &[u8] = &[0x8b, 0x13, 0x89, 0x02, 0xc3]; // mov edx, [ebx]; mov [edx], eax; ret
    let span: &[u8] = &[
        0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0xc3,
    ];
    let first = "ctx.memory.read::<u32>(0x1842)";
    let second = "ctx.memory.read::<u32>(0x1848)";
    let lone = 0x1842u32.to_le_bytes();
    let s = state_with(writer, &[(0x1840, span)], &[(0x2010, &lone)]);
    let text = block_text(&s, 0x1840);
    assert!(!text.contains(first) && !text.contains(second), "{text}");
    // Words apart (a gap word between them) are two lone words.
    let apart: Vec<u8> = [0x1842u32, 0, 0x1848]
        .iter()
        .flat_map(|a| a.to_le_bytes())
        .collect();
    let s = state_with(writer, &[(0x1840, span)], &[(0x2010, &apart)]);
    let text = block_text(&s, 0x1840);
    assert!(!text.contains(first) && !text.contains(second), "{text}");
    let pair: Vec<u8> = [0x1842u32, 0x1848]
        .iter()
        .flat_map(|a| a.to_le_bytes())
        .collect();
    let s = state_with(writer, &[(0x1840, span)], &[(0x2010, &pair)]);
    let text = block_text(&s, 0x1840);
    assert!(text.contains(first) && text.contains(second), "{text}");
}

/// An operand only a patch table marks (issue 2573; `patch_table_operand_is_read`'s span) is
/// read from the code bytes in the IR too, and baked without the table.
#[test]
fn patch_table_operand_is_read_in_ir() {
    use crate::ir::Op;
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let writer: &[u8] = &[0x8b, 0x13, 0x89, 0x02, 0xc3]; // mov edx, [ebx]; mov [edx], eax; ret
    let span: &[u8] = &[
        0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0x8a, 0x81, 0x78, 0x56, 0x34, 0x12, 0xc3,
    ];
    let table: Vec<u8> = [0x1842u32, 0x1848]
        .iter()
        .flat_map(|a| a.to_le_bytes())
        .collect();
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![super::func::Func {
            entry: 0x1840,
            blocks: BTreeSet::from([0x1840]),
        }],
        owner: BTreeMap::from([(0x1840, 0x1840)]),
        emitted_blocks: 1,
        split: HashMap::new(),
    };
    // The constants, and the loads from constant addresses.
    let ops = |s: &State| {
        let cg = super::CodeGen::new(s, false, false, false);
        let r = cg
            .try_ir(&part.funcs[0], &part, &s.blocks)
            .expect("lowered");
        let mut loads = Vec::new();
        let mut consts = BTreeSet::new();
        for b in &r.blocks {
            for op in &b.ops {
                match op {
                    Op::Const(k) => {
                        consts.insert(*k);
                    }
                    Op::Load { size, addr, .. } => {
                        if let Some(Op::Const(a)) = b.ops.get(*addr as usize) {
                            loads.push((*a, *size));
                        }
                    }
                    _ => {}
                }
            }
        }
        (loads, consts.contains(&0x1234_5678))
    };
    let with = state_with(writer, &[(0x1840, span)], &[(0x2010, &table)]);
    assert_eq!(ops(&with), (vec![(0x1842, 4), (0x1848, 4)], false));
    let without = state_with(writer, &[(0x1840, span)], &[(0x2010, &[0; 8])]);
    assert_eq!(ops(&without), (vec![], true));
}

/// `s`'s function of the one block at `entry`, lowered to the IR.
fn lower_ir(s: &State, entry: u32) -> Result<crate::ir::Region, &'static str> {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![super::func::Func {
            entry,
            blocks: BTreeSet::from([entry]),
        }],
        owner: BTreeMap::from([(entry, entry)]),
        emitted_blocks: 1,
        split: HashMap::new(),
    };
    super::CodeGen::new(s, false, false, false)
        .try_ir(&part.funcs[0], &part, &s.blocks)
        .map_err(|e| e.0)
}

/// Instructions the program rewrites, in the IR: a guard compares the bytes that decide them
/// (codegen smc_byte_checks, as smc_cond does for Rust mode) and leaves for the interpreter on
/// others (jit ir::EXIT_GUARD). What Rust mode runs a variant for has IR blocks of its own.
#[test]
fn rewritten_site_in_ir() {
    use crate::front::ByteCheck;
    let c = |addr, size, mask, val| ByteCheck {
        addr,
        size,
        mask,
        val,
    };
    let guards = |s: &State, e: u32| {
        lower_ir(s, e).map(|r| {
            super::tcir::guard_addrs(&r)
                .into_iter()
                .collect::<Vec<u32>>()
        })
    };
    // mov [1801h], al: the ModRM of `add ebx, 12345678h`, whose operand isn't compared.
    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3],
        &[(
            0x1800,
            &[0x81, 0xc3, 0x78, 0x56, 0x34, 0x12, 0x01, 0xc8, 0xc3],
        )],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!(s.smc_sites[0].variants.len(), 1, "{:x?}", s.smc_sites);
    let cg = super::CodeGen::new(&s, false, false, false);
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[0], 0x1800),
        vec![c(0x1800, 4, 0xffff, 0xc381)]
    );
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1800]));
    // mov [1802h], eax over `lea eax, [ecx+edx+5]; mov ecx, eax; inc edx`, from 1801h: a site
    // for each instruction it reaches (smc_sites merges overlapping spans, not adjacent ones),
    // each compared without its displacement (1804h).
    let s = state(
        &[0xa3, 0x02, 0x18, 0x00, 0x00, 0xc3],
        &[
            (
                0x1800,
                &[0x41, 0x8d, 0x44, 0x11, 0x05, 0x8b, 0xc8, 0x42, 0xc3],
            ),
            (0x1805, &[0x8b, 0xc8, 0x42, 0xc3]),
        ],
    );
    let spans: Vec<(u32, u32)> = s.smc_sites.iter().map(|x| (x.start, x.end)).collect();
    assert_eq!(spans, vec![(0x1801, 0x1805), (0x1805, 0x1807)]);
    let cg = super::CodeGen::new(&s, false, false, false);
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[0], 0x1801),
        vec![c(0x1801, 4, 0x00ff_ffff, 0x0011_448d)]
    );
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[1], 0x1805),
        vec![c(0x1805, 2, 0xffff, 0xc88b)]
    );
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1801, 0x1805]));
    assert_eq!(guards(&s, 0x1805), Ok(vec![0x1805]));
    // One site over both (a constant store's variant grows a site so): 6 bytes in two compares;
    // entered inside, the instructions from there on.
    let both = crate::SmcSite {
        start: 0x1801,
        end: 0x1807,
        variants: vec![vec![0x8d, 0x44, 0x11, 0x05, 0x8b, 0xc8]],
    };
    assert_eq!(
        cg.smc_byte_checks(&both, 0x1801),
        vec![
            c(0x1801, 4, 0x00ff_ffff, 0x0011_448d),
            c(0x1805, 2, 0xffff, 0xc88b),
        ]
    );
    assert_eq!(
        cg.smc_byte_checks(&both, 0x1805),
        vec![c(0x1805, 2, 0xffff, 0xc88b)]
    );
    let odd = crate::SmcSite {
        start: 0x1800,
        end: 0x1803,
        variants: vec![vec![0x90, 0x01, 0xc8]],
    };
    assert_eq!(
        cg.smc_byte_checks(&odd, 0x1800),
        vec![c(0x1800, 2, 0xffff, 0x0190), c(0x1802, 1, 0xff, 0xc8)]
    );
    // A constant store: the variant's translation too, beside the original.
    let s = state(
        &[0xc6, 0x05, 0x00, 0x18, 0x00, 0x00, 0x29, 0xc3], // mov byte [1800h], 29h
        &[(0x1800, &[0x01, 0xc8, 0xc3])],
    );
    assert_eq!(s.smc_sites[0].variants.len(), 2, "{:x?}", s.smc_sites);
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1800]));
    // The original, the variant and the ret after the site; one entry.
    let r = lower_ir(&s, 0x1800).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.blocks.len(), r.entries.len()), (3, 1));
    let has = |b: usize, op| {
        let mut ops = r.blocks[b].ops.iter();
        ops.any(|o| matches!(o, crate::ir::Op::Bin(x, ..) if *x == op))
    };
    use crate::ir::Bin;
    assert!(has(0, Bin::Add) && !has(0, Bin::Sub));
    assert!(has(1, Bin::Sub));
    // A rewritten terminator (ret): guarded as the others.
    let s = state(
        &[0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x01, 0xc8, 0xc3])],
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1802]));
}

/// A site the IR can't take whole doesn't send the function back to Rust mode: a rewritten
/// instruction left to an interpreter step has no guard (the step runs the bytes that are
/// there), and a version the IR can't take is interpreted, as unknown bytes are.
#[test]
fn a_step_or_an_unlowered_version_stays_in_ir() {
    use crate::ir::{EXIT_TRAP, Op, Target};
    // `state`'s module is a flat DOS one, which has no steps: a Windows one here.
    let steps = |s: &mut State| {
        if let Module::Windows(m) = &mut s.module {
            m.flat_dos = false;
        }
        s.ir_steps = Some(super::tcir_steps::Steps::default());
    };
    let traps = |r: &crate::ir::Region| {
        let ops = r.blocks.iter().flat_map(|b| &b.ops);
        ops.filter_map(|op| match op {
            Op::Br(Target::Out(e)) if e.kind == EXIT_TRAP => Some(e.at),
            _ => None,
        })
        .collect::<Vec<u32>>()
    };
    let guards = |r: &crate::ir::Region| super::tcir::guard_addrs(r).len();
    // mov [1802h], al: the ModRM of `verr ax` (0f 00 e0), which is stepped.
    let mut s = state(
        &[0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x0f, 0x00, 0xe0]), (0x1803, &[0x41, 0xc3])],
    );
    steps(&mut s);
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let r = lower_ir(&s, 0x1800).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((traps(&r), guards(&r)), (vec![0x1800], 0));
    // mov word [1801h], 0e000h: `imul eax, ecx` (0f af c1) becomes `verr ax`.
    let mut s = state(
        &[0x66, 0xc7, 0x05, 0x01, 0x18, 0x00, 0x00, 0x00, 0xe0, 0xc3],
        &[(0x1800, &[0x0f, 0xaf, 0xc1, 0xc3])],
    );
    steps(&mut s);
    assert_eq!(s.smc_sites[0].variants.len(), 2, "{:x?}", s.smc_sites);
    let r = lower_ir(&s, 0x1800).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((traps(&r), guards(&r)), (vec![], 1));
}

/// The bytes smc_fixed_bytes frees must be bytes both generators read at run time (issue
/// 2574): aam's and aad's base and the displacement of a 16-bit address form, of 2 bytes or of
/// 1, are baked, so they are fixed bytes and a store into one makes a checked site.
#[test]
fn baked_operand_bytes_are_fixed() {
    for b in [[0xd4u8, 0x0a], [0xd5, 0x0a]] {
        assert_eq!(
            crate::smc_fixed_bytes(&b, 0x1000, 32),
            [true, true],
            "{b:x?}"
        );
    }
    // mov eax, [si+0x1234] under a 67h prefix: a 2-byte displacement.
    let b = [0x67u8, 0x8b, 0x84, 0x34, 0x12];
    assert_eq!(crate::smc_fixed_bytes(&b, 0x1000, 32), [true; 5]);
    // mov eax, [bx+0x10] and mov eax, [bx+si+0x10] under a 67h prefix: a 1-byte displacement of
    // a 16-bit form, which a flat DOS program's addr16_offset bakes.
    for b in [[0x67u8, 0x8b, 0x47, 0x10], [0x67, 0x8b, 0x40, 0x10]] {
        assert_eq!(crate::smc_fixed_bytes(&b, 0x1000, 32), [true; 4], "{b:x?}");
    }
    // Control: the same ModRM without the prefix is mov eax, [edi+0x10], whose byte is read.
    assert_eq!(
        crate::smc_fixed_bytes(&[0x8b, 0x47, 0x10], 0x1000, 32),
        [true, true, false]
    );
    // Controls: operands the generators do read stay free.
    assert_eq!(
        crate::smc_fixed_bytes(&[0x04, 0x0a], 0x1000, 32), // add al, 0xa
        [true, false]
    );
    let b = [0x8bu8, 0x87, 0x80, 0, 0, 0]; // mov eax, [edi+0x80]
    assert_eq!(
        crate::smc_fixed_bytes(&b, 0x1000, 32),
        [true, true, false, false, false, false]
    );
}

/// So a store into aam's base, or into a 2-byte displacement, gives what a store into an opcode
/// gives: Rust mode compares the instruction's bytes and leaves for the interpreter on others,
/// the IR has a guard that does, and what Rust mode has a variant for stays Rust.
#[test]
fn a_store_into_a_baked_operand_is_a_site() {
    use crate::front::ByteCheck;
    let c = |addr, size, mask, val| ByteCheck {
        addr,
        size,
        mask,
        val,
    };
    let guards = |s: &State, e: u32| {
        lower_ir(s, e).map(|r| {
            super::tcir::guard_addrs(&r)
                .into_iter()
                .collect::<Vec<u32>>()
        })
    };
    // mov [1801h], al over `aam 10; add eax, ecx; ret`: both of aam's bytes are compared.
    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0xd4, 0x0a, 0x01, 0xc8, 0xc3])],
    );
    let spans: Vec<(u32, u32)> = s.smc_sites.iter().map(|x| (x.start, x.end)).collect();
    assert_eq!(spans, vec![(0x1800, 0x1802)]);
    assert_eq!(s.smc_sites[0].variants.len(), 1, "{:x?}", s.smc_sites);
    let cg = super::CodeGen::new(&s, false, false, false);
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[0], 0x1800),
        vec![c(0x1800, 2, 0xffff, 0x0ad4)]
    );
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1800]));
    let text = block_text(&s, 0x1800);
    assert!(
        text.contains("if ctx.memory.read::<u16>(0x1800) == 0xad4 {"),
        "{text}"
    );
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
    // mov byte [1801h], 10h: `aam 16` too, in both.
    let s = state(
        &[0xc6, 0x05, 0x01, 0x18, 0x00, 0x00, 0x10, 0xc3],
        &[(0x1800, &[0xd4, 0x0a, 0x01, 0xc8, 0xc3])],
    );
    assert_eq!(s.smc_sites[0].variants.len(), 2, "{:x?}", s.smc_sites);
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1800]));
    let text = block_text(&s, 0x1800);
    assert!(
        text.contains("runtime::aam(ctx.cpu.regs.eax, 0xa,"),
        "{text}"
    );
    assert!(
        text.contains("runtime::aam(ctx.cpu.regs.eax, 0x10,"),
        "{text}"
    );
    // mov [1803h], al over `mov eax, [si+1234h]` under a 67h prefix, then `add eax, ecx; ret`:
    // all five bytes are compared, in a compare of four and one of one.
    let s = state(
        &[0xa2, 0x03, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x67, 0x8b, 0x84, 0x34, 0x12, 0x01, 0xc8, 0xc3])],
    );
    let spans: Vec<(u32, u32)> = s.smc_sites.iter().map(|x| (x.start, x.end)).collect();
    assert_eq!(spans, vec![(0x1800, 0x1805)]);
    let cg = super::CodeGen::new(&s, false, false, false);
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[0], 0x1800),
        vec![
            c(0x1800, 4, 0xffff_ffff, 0x3484_8b67),
            c(0x1804, 1, 0xff, 0x12)
        ]
    );
    // mov [1803h], al over `mov eax, [bx+10h]` under a 67h prefix, then `add eax, ecx; ret`:
    // its four bytes are compared, the 1-byte displacement among them.
    let s = state(
        &[0xa2, 0x03, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x67, 0x8b, 0x47, 0x10, 0x01, 0xc8, 0xc3])],
    );
    let spans: Vec<(u32, u32)> = s.smc_sites.iter().map(|x| (x.start, x.end)).collect();
    assert_eq!(spans, vec![(0x1800, 0x1804)]);
    let cg = super::CodeGen::new(&s, false, false, false);
    assert_eq!(
        cg.smc_byte_checks(&s.smc_sites[0], 0x1800),
        vec![c(0x1800, 4, 0xffff_ffff, 0x1047_8b67)]
    );
}

/// Rust mode at a site made by a store into the displacement of a 16-bit address form (issue
/// 2983; it is the only mode that translates these forms). The text is worked out from the
/// instruction's bytes: the guard compares all of them, read little-endian, and the address
/// inside it is the 16-bit form's (Intel SDM vol. 2 table 2-1: ModRM 47h is [BX]+disp8, 84h is
/// [SI]+disp16; vol. 1 3.7.5: the sum wraps at 64 KB) with the displacement the image has. On
/// other bytes the block leaves for the interpreter at the instruction.
#[test]
fn a_16_bit_form_site_in_rust_mode() {
    // mov [1803h], al over `mov eax, [bx+10h]` under a 67h prefix, then `add eax, ecx; ret`.
    let s = state(
        &[0xa2, 0x03, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x67, 0x8b, 0x47, 0x10, 0x01, 0xc8, 0xc3])],
    );
    let text = block_text(&s, 0x1800);
    // 67 8b 47 10 as a dword: 10478b67h.
    assert!(
        text.contains("if ctx.memory.read::<u32>(0x1800) == 0x10478b67 {"),
        "{text}"
    );
    assert!(
        text.contains("((ctx.cpu.regs.get_bx() as u32).wrapping_add(0x10u32) & 0xffff)"),
        "{text}"
    );
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
    // The displacement is not read from the code: it is among the bytes compared.
    assert!(!text.contains("read::<u8>(0x1803)"), "{text}");
    // mov [1803h], al over `mov eax, [si+1234h]` under a 67h prefix: five bytes, compared in
    // one read of eight under a mask of five. 67 8b 84 34 12 is 1234848b67h.
    let s = state(
        &[0xa2, 0x03, 0x18, 0x00, 0x00, 0xc3],
        &[(0x1800, &[0x67, 0x8b, 0x84, 0x34, 0x12, 0x01, 0xc8, 0xc3])],
    );
    let text = block_text(&s, 0x1800);
    assert!(
        text.contains("if ctx.memory.read::<u64>(0x1800) & 0xffffffffff == 0x1234848b67 {"),
        "{text}"
    );
    assert!(
        text.contains("((ctx.cpu.regs.get_si() as u32).wrapping_add(0x1234u32) & 0xffff)"),
        "{text}"
    );
    assert!(
        text.contains("return ctx.translation_gap_cont(0x1800, \"smc: "),
        "{text}"
    );
    assert!(!text.contains("read::<u16>(0x1803)"), "{text}");
    // The control: no store, no site, and the same address text without a guard.
    let s = state(
        &[0xc3],
        &[(0x1800, &[0x67, 0x8b, 0x47, 0x10, 0x01, 0xc8, 0xc3])],
    );
    let text = block_text(&s, 0x1800);
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    assert!(!text.contains("if ctx.memory.read"), "{text}");
    assert!(
        text.contains("((ctx.cpu.regs.get_bx() as u32).wrapping_add(0x10u32) & 0xffff)"),
        "{text}"
    );
}

/// Regression: `detect_smc` previously iterated `State::blocks` (`HashMap`) directly when
/// collecting constant stores for rewritten branches, making SMC variant order and emitted LLVM IR
/// vary from run to run when multiple writer blocks patch the same instruction bytes.
#[test]
fn detect_smc_variants_and_ir_are_deterministic_across_runs() {
    use std::collections::HashMap;

    // Site 0 at 0x1800: `test eax, eax; jne +6 (0x180e)` with landing pads.
    // Three distinct writer blocks at 0x1000..0x1200 each write a different displacement into the
    // same `jne` at 0x1804 (multiple stores hitting the exact same bytes).
    // Site 1 at 0x1900: `mov al, dl; ret` (`8a c2 c3`) patched by three writer blocks at
    // 0x1300..0x1500 writing both byte 0 and byte 1 with two overlapping writes to byte 1 so
    // both variant order and combined-overlay precedence (last writer wins) depend on scan order.
    let writer_a: &[u8] = &[
        0xc7, 0x05, 0x04, 0x18, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00, 0xc3,
    ];
    let writer_b: &[u8] = &[
        0xc7, 0x05, 0x04, 0x18, 0x00, 0x00, 0x12, 0x00, 0x00, 0x00, 0xc3,
    ];
    let writer_c: &[u8] = &[
        0xc7, 0x05, 0x04, 0x18, 0x00, 0x00, 0x18, 0x00, 0x00, 0x00, 0xc3,
    ];
    let writer_d: &[u8] = &[0xc6, 0x05, 0x01, 0x19, 0x00, 0x00, 0xc1, 0xc3];
    let writer_e: &[u8] = &[0xc6, 0x05, 0x00, 0x19, 0x00, 0x00, 0x88, 0xc3];
    let writer_f: &[u8] = &[0xc6, 0x05, 0x01, 0x19, 0x00, 0x00, 0xc3, 0xc3];
    let branch_blk: &[u8] = &[0x85, 0xc0, 0x0f, 0x85, 0x06, 0x00, 0x00, 0x00];
    let mov_blk: &[u8] = &[0x8a, 0xc2, 0xc3];
    let ret1: &[u8] = &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3];
    let ret2: &[u8] = &[0xb8, 0x02, 0x00, 0x00, 0x00, 0xc3];
    let ret3: &[u8] = &[0xb8, 0x03, 0x00, 0x00, 0x00, 0xc3];
    let ret4: &[u8] = &[0xb8, 0x04, 0x00, 0x00, 0x00, 0xc3];
    let ret5: &[u8] = &[0xb8, 0x05, 0x00, 0x00, 0x00, 0xc3];

    let build_and_emit = |reverse: bool| {
        let mut blks: Vec<(u32, &[u8])> = vec![
            (0x1000, writer_a),
            (0x1100, writer_b),
            (0x1200, writer_c),
            (0x1300, writer_d),
            (0x1400, writer_e),
            (0x1500, writer_f),
            (0x1800, branch_blk),
            (0x1808, ret1),
            (0x180e, ret2),
            (0x1814, ret3),
            (0x181a, ret4),
            (0x1820, ret5),
            (0x1900, mov_blk),
        ];
        if reverse {
            blks.reverse();
        }
        let mut s = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                flat_dos: true,
                code_memory: 0x1000..0x2000,
                ..Default::default()
            }),
            ..Default::default()
        };
        s.mem.reserve("code".into(), 0x1000, 0x1000);
        for &(addr, bytes) in &blks {
            s.mem.write_bytes(addr, bytes);
            let instrs: Vec<Instr> =
                iced_x86::Decoder::with_ip(32, bytes, addr as u64, iced_x86::DecoderOptions::NONE)
                    .into_iter()
                    .map(|iced| Instr {
                        ip: s.module.local_addr(iced.ip32()),
                        iced,
                        hint: None,
                    })
                    .collect();
            s.blocks.insert(
                addr,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
        }
        s.detect_smc();
        s.add_smc_retarget_edges();
        let part = super::func::partition(&s.blocks, &s.jump_targets, 0x1800, &[]);
        let f = part.funcs.iter().find(|f| f.entry == 0x1800).unwrap();
        let cg = super::CodeGen::new(&s, false, true, false);
        let region = cg
            .try_ir(f, &part, &s.blocks)
            .expect("rewritten branch must lower to IR");
        let by_pc = HashMap::from([(region.pc, &region)]);
        let plan = crate::llvm::Indirect::default();
        let (ll, _) = crate::llvm::module_tc_linked(
            &region,
            &by_pc,
            &|pc| Some(format!("tcc_{pc:x}")),
            &plan,
        );
        let block = block_text(&s, 0x1800);
        let mov_block = block_text(&s, 0x1900);
        (s.smc_sites, block, mov_block, ll)
    };

    let (first_sites, first_block, first_mov_block, first_ll) = build_and_emit(false);
    assert_eq!(first_sites.len(), 2);
    // Site 0: original + 3 disp variants in ascending writer address order.
    assert_eq!(
        first_sites[0].variants,
        vec![
            vec![0x0f, 0x85, 0x06, 0x00, 0x00, 0x00],
            vec![0x0f, 0x85, 0x0c, 0x00, 0x00, 0x00],
            vec![0x0f, 0x85, 0x12, 0x00, 0x00, 0x00],
            vec![0x0f, 0x85, 0x18, 0x00, 0x00, 0x00],
        ]
    );
    // Site 1: original + 3 individual stores + combined overlay where last writer (0x1500) wins.
    assert_eq!(
        first_sites[1].variants,
        vec![
            vec![0x8a, 0xc2],
            vec![0x8a, 0xc1],
            vec![0x88, 0xc2],
            vec![0x8a, 0xc3],
            vec![0x88, 0xc3],
        ]
    );
    // H528: `add_smc_retarget_edges` keeps all 3 rewritten targets inside function 0x1800 so
    // `smc_versions` emits all 3 variant checks in ascending writer-address order in the LLVM IR.
    let c_orig = format!(" {}", 0x0006_850fi32);
    let c_a = format!(" {}", 0x000c_850fi32);
    let c_b = format!(" {}", 0x0012_850fi32);
    let c_c = format!(" {}", 0x0018_850fi32);
    let p_orig = first_ll
        .find(&c_orig)
        .unwrap_or_else(|| panic!("missing original variant check {c_orig} in IR:\n{first_ll}"));
    let p_a = first_ll
        .find(&c_a)
        .unwrap_or_else(|| panic!("missing writer_a variant check {c_a} in IR:\n{first_ll}"));
    let p_b = first_ll
        .find(&c_b)
        .unwrap_or_else(|| panic!("missing writer_b variant check {c_b} in IR:\n{first_ll}"));
    let p_c = first_ll
        .find(&c_c)
        .unwrap_or_else(|| panic!("missing writer_c variant check {c_c} in IR:\n{first_ll}"));
    assert!(
        p_orig < p_a && p_a < p_b && p_b < p_c,
        "variant checks must appear in ascending writer order (orig={p_orig}, a={p_a}, b={p_b}, c={p_c}):\n{first_ll}"
    );
    // Translate repeatedly with both forward and reversed insertion orders: must match byte-for-byte.
    for round in 0..8 {
        let (sites, block, mov_block, ll) = build_and_emit(round % 2 == 1);
        assert_eq!(sites, first_sites, "round {round}: smc_sites differed");
        assert_eq!(block, first_block, "round {round}: block text differed");
        assert_eq!(
            mov_block, first_mov_block,
            "round {round}: mov block text differed"
        );
        assert_eq!(ll, first_ll, "round {round}: LLVM IR text differed");
    }
}
