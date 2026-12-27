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

/// System Shock's u/v setup (f_46cd54) patches `imul esi; dec edx` into `shl eax, N`:
/// `mov word [46d1f3], 0E0C1h; mov [46d1f5], bl`.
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
    assert_eq!(
        s.smc_sites[0].variants,
        vec![vec![0x8a, 0xc2], vec![0x8a, 0xc1]]
    );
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
/// instruction's immediate makes the translation read it from memory through cs.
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
}

/// An operand only a patch table marks (issue 2573) is read from the code bytes in the IR,
/// and baked without the table; lone pointers and non-adjacent words are missed by the
/// neighbour rule.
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
    // Lone pointer or gap word between pointers: not marked.
    let lone = 0x1842u32.to_le_bytes();
    assert_eq!(
        ops(&state_with(writer, &[(0x1840, span)], &[(0x2010, &lone)])),
        (vec![], true)
    );
    let apart: Vec<u8> = [0x1842u32, 0, 0x1848]
        .iter()
        .flat_map(|a| a.to_le_bytes())
        .collect();
    assert_eq!(
        ops(&state_with(writer, &[(0x1840, span)], &[(0x2010, &apart)])),
        (vec![], true)
    );
    // 1842h also starts a decode: not an operand pointer.
    let decode_overlap = state_with(
        writer,
        &[(0x1840, span), (0x1842, &[0x78, 0x56])],
        &[(0x2010, &table)],
    );
    assert_eq!(ops(&decode_overlap), (vec![], true));
}

/// `s`'s function of the one block at `entry`, lowered to the IR.
fn lower_ir(s: &State, entry: u32) -> Result<crate::ir::Region, &'static str> {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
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
/// (codegen smc_byte_checks) and leaves for the interpreter on others (jit ir::EXIT_GUARD).
/// Constant stores get variant IR blocks of their own.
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

/// A site the IR can't take whole doesn't refuse the function: a rewritten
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

/// The bytes smc_fixed_bytes frees must be bytes the IR reads at run time (issue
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

/// A store into aam's base, or into a 2-byte displacement, makes a guarded site in IR mode.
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
    // mov byte [1801h], 10h: `aam 16` too.
    let s = state(
        &[0xc6, 0x05, 0x01, 0x18, 0x00, 0x00, 0x10, 0xc3],
        &[(0x1800, &[0xd4, 0x0a, 0x01, 0xc8, 0xc3])],
    );
    assert_eq!(s.smc_sites[0].variants.len(), 2, "{:x?}", s.smc_sites);
    assert_eq!(guards(&s, 0x1800), Ok(vec![0x1800]));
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
        // The module of the function at `entry`.
        let module = |entry: u32| {
            let part = super::func::partition(&s.blocks, &s.jump_targets, entry, &[]);
            let f = part.funcs.iter().find(|f| f.entry == entry).unwrap();
            let cg = super::CodeGen::new(&s, false, true, false);
            let region = cg
                .try_ir(f, &part, &s.blocks)
                .expect("rewritten code must lower to IR");
            let by_pc = HashMap::from([(region.pc, &region)]);
            let plan = crate::llvm::Indirect::default();
            crate::llvm::module_tc_linked(&region, &by_pc, &|pc| Some(format!("tcc_{pc:x}")), &plan)
                .0
        };
        let (ll, mov_ll) = (module(0x1800), module(0x1900));
        (s.smc_sites, ll, mov_ll)
    };

    let (first_sites, first_ll, first_mov_ll) = build_and_emit(false);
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
        let (sites, ll, mov_ll) = build_and_emit(round % 2 == 1);
        assert_eq!(sites, first_sites, "round {round}: smc_sites differed");
        assert_eq!(ll, first_ll, "round {round}: LLVM IR text differed");
        assert_eq!(mov_ll, first_mov_ll, "round {round}: mov IR text differed");
    }
}
