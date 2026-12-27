//! Self-modifying code that rewrites control flow or an immediate codegen bakes (issues
//! 1764-1766): a patched branch (opcode or displacement), `int`/`in`/`out` imm8, `ret imm16`.
//! Such an instruction is either read from memory at run time or checked as an SMC site, with
//! the interpreter behind the check; never silently translated as the image has it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::tests_smc::state;
use crate::ir::{self, Op};

const REAL_SEG: u16 = 0x823;
const REAL_BASE: u32 = (REAL_SEG as u32) << 4;

/// A real-mode COM program at 823:0 (linear 8230h) with each (offset, bytes) of `blocks` as a
/// block of its own, SMC detection run.
fn real_mode(blocks: &[(u16, &[u8])]) -> crate::State {
    use crate::{Block, BlockType, Instr, Module, State};
    let mut state = State {
        module: Module::DOS(crate::DOSModule {
            is_com: true,
            psp_segment: 0x813,
            load_segment: REAL_SEG,
            stack_segment: REAL_SEG,
            stack_pointer: 0xfffe,
            entry_point: 0x100,
            code_memory: REAL_BASE..REAL_BASE + 0x10000,
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), REAL_BASE, 0x10000);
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

/// Lower the partitioned flat function starting at `entry` to IR.
fn lower_func(s: &crate::State, entry: u32) -> (super::func::Func, ir::Region) {
    let part = super::func::partition(&s.blocks, &s.jump_targets, entry, &[]);
    let f = part.funcs.iter().find(|f| f.entry == entry).unwrap();
    let cg = super::CodeGen::new(s, false, true, false);
    let r = cg
        .try_ir(f, &part, &s.blocks)
        .unwrap_or_else(|e| panic!("try_ir({entry:#x}) failed: {e:x?}"));
    (
        super::func::Func {
            entry: f.entry,
            blocks: f.blocks.clone(),
        },
        r,
    )
}

/// Lower the real-mode block at `entry_ofs` (in segment `REAL_SEG`) to IR.
fn lower_real_block(s: &crate::State, entry_ofs: u16) -> ir::Region {
    let entry = REAL_BASE + entry_ofs as u32;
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
        .try_ir_real(&part.funcs[0], REAL_SEG, &part, &s.blocks)
        .unwrap_or_else(|e| panic!("try_ir_real({entry:#x}) failed: {e:x?}"))
}

/// Constant-address guest loads `(addr, size)` emitted in `r`, sorted.
fn const_loads(r: &ir::Region) -> Vec<(u32, u8)> {
    let mut v = Vec::new();
    for b in &r.blocks {
        for op in &b.ops {
            if let Op::Load { size, addr, .. } = op
                && let Some(Op::Const(a)) = b.ops.get(*addr as usize)
            {
                v.push((*a, *size));
            }
        }
    }
    v.sort();
    v
}

/// Issue 1765: a store into a jcc's displacement retargets it. That byte decides where the
/// branch goes (codegen bakes the target), so the jcc is a site, guarded in IR mode.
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
    assert_eq!((s.smc_sites[0].start, s.smc_sites[0].end), (0x1800, 0x1802));
    let (_, r) = lower_func(&s, 0x1800);
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1800), "{guards:x?}");
}

/// Issue 1765: `mov [1801h], eax` retargets a call rel32 (a register store: no variant). The
/// call is a site, guarded in IR mode so modified bytes leave for the interpreter.
#[test]
fn patched_call_target_is_a_site() {
    let s = state(
        &[0xa3, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], eax; ret
        &[(0x1800, &[0xe8, 0xfb, 0x07, 0x00, 0x00, 0xc3])], // call 2000h; ret
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!((s.smc_sites[0].start, s.smc_sites[0].end), (0x1800, 0x1805));
    assert_eq!(s.smc_sites[0].variants.len(), 1, "{:x?}", s.smc_sites);
    let (_, r) = lower_func(&s, 0x1800);
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1800), "{guards:x?}");
}

/// Issue 1765, real mode: `mov byte cs:[0109h], 20h` retargets `jmp short`. The jmp isn't taken
/// as a patched immediate (it would bake the old target silently); `detect_smc16` records it as
/// a baked branch and a guarded real-mode SMC site.
#[test]
fn real_mode_patched_jmp_is_not_an_immediate() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xc6, 0x06, 0x09, 0x01, 0x20]), // mov byte cs:[0109h], 20h
        (0x108, &[0xeb, 0x00]),                         // jmp short 010Ah
    ]);
    assert!(s.smc_writable16.is_empty(), "{:x?}", s.smc_writable16);
    assert_eq!(s.smc_baked_branches, vec![REAL_BASE + 0x108]);
    assert_eq!(s.smc_real_sites.len(), 1, "{:x?}", s.smc_real_sites);
    assert_eq!(
        (s.smc_real_sites[0].start, s.smc_real_sites[0].end),
        (REAL_BASE + 0x108, REAL_BASE + 0x10a)
    );
    let r = lower_real_block(&s, 0x108);
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&(REAL_BASE + 0x108)), "{guards:x?}");
}

/// Issue 1766, the DOS pattern `mov cs:[intn+1], al; intn: int 0`: the vector is read from
/// memory at run time in real-mode IR.
#[test]
fn real_mode_patched_int_vector_is_read() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xa2, 0x07, 0x01]), // mov cs:[0107h], al
        (0x106, &[0xcd, 0x00]),             // int 0
    ]);
    assert_eq!(s.smc_writable16, vec![REAL_BASE + 0x106..REAL_BASE + 0x108]);
    assert!(s.smc_real_sites.is_empty(), "{:x?}", s.smc_real_sites);
    let r = lower_real_block(&s, 0x106);
    assert_eq!(const_loads(&r), vec![(REAL_BASE + 0x107, 1)]);
}

/// Issue 1766: a patched port of `out imm8, al` and count of `ret imm16` are read from memory
/// at run time in real-mode IR.
#[test]
fn real_mode_patched_port_and_ret_count_are_read() {
    let s = real_mode(&[
        (0x100, &[0x2e, 0xa2, 0x0b, 0x01, 0x2e, 0xa2, 0x0d, 0x01]), // mov cs:[10Bh],al; mov cs:[10Dh],al
        (0x10a, &[0xe6, 0x40]),                                     // out 40h, al
        (0x10c, &[0xc2, 0x04, 0x00]),                               // ret 4
    ]);
    assert_eq!(
        s.smc_writable16,
        vec![
            REAL_BASE + 0x10a..REAL_BASE + 0x10c,
            REAL_BASE + 0x10c..REAL_BASE + 0x10f,
        ]
    );
    assert!(s.smc_real_sites.is_empty(), "{:x?}", s.smc_real_sites);
    let out = lower_real_block(&s, 0x10a);
    assert_eq!(const_loads(&out), vec![(REAL_BASE + 0x10b, 1)]);
    let ret = lower_real_block(&s, 0x10c);
    assert_eq!(const_loads(&ret), vec![(REAL_BASE + 0x10d, 2)]);
}

/// Issue 1766, flat DOS: a patched `int` vector is read from memory; a patched `ret imm16`
/// (function mode's stack analyses use its count) is a guarded site instead.
#[test]
fn flat_patched_int_is_read_and_ret_count_is_a_site() {
    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], al; ret
        &[(0x1800, &[0xcd, 0x21, 0xc3])],      // int 21h; ret
    );
    assert!(s.smc_sites.is_empty(), "{:x?}", s.smc_sites);
    let (_, r) = lower_func(&s, 0x1800);
    assert_eq!(const_loads(&r), vec![(0x1801, 1)]);

    let s = state(
        &[0xa2, 0x01, 0x18, 0x00, 0x00, 0xc3], // mov [1801h], al; ret
        &[(0x1800, &[0xc2, 0x04, 0x00])],      // ret 4
    );
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    assert_eq!((s.smc_sites[0].start, s.smc_sites[0].end), (0x1800, 0x1803));
    let (_, r) = lower_func(&s, 0x1800);
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1800), "{guards:x?}");
}

/// Thief II's span loop (f_569da9): `mov al, 0B0h; mov ds:[569ECFh], al` retargets the `jg`
/// closing the loop at 569ece, for good. `smc_missing_targets` discovers the patched target
/// when it was not yet decoded, `add_smc_retarget_edges` joins it into the function, and IR
/// lowers the variant to branch to it directly inside the region while guarding unknown bytes.
#[test]
fn patched_branch_displacement_is_a_variant() {
    // Before 0x1810 is decoded, smc_missing_targets surfaces it for the second gather pass.
    let mut missing = state(
        &[0xb0, 0x0d, 0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3], // mov al, 0Dh; mov [1802h], al; ret
        &[
            (0x1800, &[0x49, 0x7f, 0xfd]), // dec ecx; jg 1800h
            (0x1803, &[0xc3]),             // ret
        ],
    );
    assert_eq!(missing.smc_missing_targets(), vec![0x1810]);

    let mut s = state(
        &[0xb0, 0x0d, 0xa2, 0x02, 0x18, 0x00, 0x00, 0xc3], // mov al, 0Dh; mov [1802h], al; ret
        &[
            (0x1800, &[0x49, 0x7f, 0xfd]), // dec ecx; jg 1800h
            (0x1803, &[0xc3]),             // ret
            (0x1810, &[0x42, 0xeb, 0xed]), // inc edx; jmp 1800h
        ],
    );
    assert!(s.smc_missing_targets().is_empty());
    assert_eq!(s.smc_sites.len(), 1, "{:x?}", s.smc_sites);
    let site = &s.smc_sites[0];
    assert_eq!((site.start, site.end), (0x1801, 0x1803));
    assert_eq!(site.variants, vec![vec![0x7f, 0xfd], vec![0x7f, 0x0d]]);
    s.add_smc_retarget_edges();
    assert_eq!(s.jump_targets.get(&0x1801), Some(&vec![0x1810]));

    let (f, r) = lower_func(&s, 0x1800);
    assert!(f.blocks.contains(&0x1810), "{:x?}", f.blocks);
    let cg = super::CodeGen::new(&s, false, true, false);
    let jg = &super::func::instrs(&s.blocks[&0x1800]).unwrap()[1];
    let versions = cg
        .smc_versions(&s.smc_sites[0], jg, 0, |a| f.blocks.contains(&a))
        .expect("retarget variant inside function");
    assert_eq!(versions.other.len(), 1);
    assert_eq!(versions.other[0].checks.len(), 1);
    assert_eq!(versions.other[0].checks[0].val, 0x0d7f);
    let target_blk =
        r.blocks
            .iter()
            .position(|b| b.pc == 0x1810)
            .expect("retarget target 0x1810 must be lowered inside the region") as u32;
    let branches_to_target = r.blocks.iter().any(|b| {
        b.ops.iter().any(|op| {
            matches!(
                op,
                Op::Br(ir::Target::Block(e)) | Op::BrIf(_, ir::Target::Block(e))
                    if e.to == target_blk
            )
        })
    });
    assert!(
        branches_to_target,
        "N6: retargeted variant must emit an in-region branch to 0x1810 (block {target_blk})"
    );
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1801), "{guards:x?}");
}

/// A variant whose target isn't one of the function's blocks (here no retarget edge joined it)
/// is not emitted as an in-region version and leaves through the SMC guard to the interpreter.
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
    let (f, r) = lower_func(&s, 0x1800);
    assert!(!f.blocks.contains(&0x1810), "{:x?}", f.blocks);
    let cg = super::CodeGen::new(&s, false, true, false);
    let jg = &super::func::instrs(&s.blocks[&0x1800]).unwrap()[1];
    assert!(
        cg.smc_versions(&s.smc_sites[0], jg, 0, |a| f.blocks.contains(&a))
            .is_none(),
        "out-of-function retarget target must not be emitted as an in-region variant"
    );
    assert!(
        !r.blocks.iter().any(|b| b.pc == 0x1810),
        "out-of-function target must not appear in region"
    );
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1801), "{guards:x?}");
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
    assert_eq!(s.smc_sites[0].variants, vec![vec![0x40], vec![0x48]]);
    let (_, r) = lower_func(&s, 0x1800);
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&0x1800), "{guards:x?}");
    assert!(
        r.blocks.len() >= 3,
        "original + variant + continuation blocks expected, got {}",
        r.blocks.len()
    );
}

/// N7: a shift with placeholder count >= 0x20 (`shl eax, 0x20`, patched at run time in Build's
/// and System Shock's mappers) is detected by `detect_smc` and lowered in IR to read the shift
/// count byte from memory rather than baking the constant.
#[test]
fn placeholder_shift_count_is_read() {
    // shl eax, 0x20; ret (count byte at 0x1802)
    let s = state(&[0xc3], &[(0x1800, &[0xc1, 0xe0, 0x20, 0xc3])]);
    let (_, r) = lower_func(&s, 0x1800);
    let loads = const_loads(&r);
    assert!(
        loads.contains(&(0x1802, 1)),
        "placeholder shift count >= 0x20 must be loaded from 0x1802 in IR: {loads:x?}"
    );

    // Control: normal `shl eax, 8; ret` bakes the immediate with no guest memory load.
    let s_norm = state(&[0xc3], &[(0x1800, &[0xc1, 0xe0, 0x08, 0xc3])]);
    let (_, r_norm) = lower_func(&s_norm, 0x1800);
    assert!(
        const_loads(&r_norm).is_empty(),
        "ordinary shift count must not emit a memory load: {:x?}",
        const_loads(&r_norm)
    );
}
