//! Point 3B merge audit test: functions whose entry reads AF (`aaa`, `aas`, `daa`, `das`,
//! `lahf`, `pushf`, `pushfd`) are marked as entry flag readers by `func::flag_modes` and
//! `callflags::marks`, so `IrBodies` uses `IR_FLAGS_CLEAR_DF` instead of `IR_FLAGS_CLEAR`
//! (which would otherwise wipe AF on entry via `enter_body`).

use super::func::{Func, Partition};
use super::tcir::Ir;
use super::{CodeGen, callflags};
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[test]
fn af_reading_entry_functions_get_read_mark() {
    // 32-bit x86 encodings for every AF reader + an ordinary non-reading function.
    let funcs_code: &[(u32, &str, &[u8])] = &[
        (0x1000, "add_only", &[0x83, 0xc0, 0x01, 0xc3]), // add eax, 1; ret
        (0x1010, "aaa", &[0x37, 0xc3]),                  // aaa; ret
        (0x1020, "aas", &[0x3f, 0xc3]),                  // aas; ret
        (0x1030, "daa", &[0x27, 0xc3]),                  // daa; ret
        (0x1040, "das", &[0x2f, 0xc3]),                  // das; ret
        (0x1050, "lahf", &[0x9f, 0xc3]),                 // lahf; ret
        (0x1060, "pushfd", &[0x9c, 0x58, 0xc3]),         // pushfd; pop eax; ret
        (0x1070, "pushf", &[0x66, 0x9c, 0x66, 0x58, 0xc3]), // pushfw; pop ax; ret
        (0x1080, "clc_daa", &[0xf8, 0x27, 0xc3]),        // clc; daa; ret
        (0x1090, "stc_das", &[0xf9, 0x2f, 0xc3]),        // stc; das; ret
        (0x10a0, "bt_aaa", &[0x0f, 0xba, 0xe0, 0x00, 0x37, 0xc3]), // bt eax, 0; aaa; ret
        (0x10b0, "inc_aaa", &[0x40, 0x37, 0xc3]),        // inc eax; aaa; ret (inc kills AF)
        (0x10c0, "inc_daa", &[0x40, 0x27, 0xc3]),        // inc eax; daa; ret (reads CF, not AF)
    ];

    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    let mut blocks = HashMap::new();
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for &(pc, _, bytes) in funcs_code {
        state.mem.write_bytes(pc, bytes);
        let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        blocks.insert(
            pc,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
        owner.insert(pc, pc);
        funcs.push(Func {
            entry: pc,
            blocks: BTreeSet::from([pc]),
        });
    }
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: blocks.len(),
        funcs,
        owner,
        split: HashMap::new(),
    };

    let super::flaglive::CallFlags::Readers { entry, ret } =
        super::func::flag_modes(&part, &blocks, &Default::default())
    else {
        unreachable!("expected CallFlags::Readers");
    };
    let (af_entry, _af_ret) =
        super::func::af_modes(&part, &blocks, &Default::default(), &Default::default());

    assert!(
        !entry.contains(&0x1000),
        "ordinary `add eax, 1; ret` must NOT be marked as reading entry flags"
    );
    assert!(!af_entry.contains(&0x1000));
    // `inc eax; aaa; ret`: `inc` defines AF (leaves CF alone) and `aaa` reads AF only -> neither
    // AF nor CF is live at entry.
    assert!(
        !entry.contains(&0x10b0) && !af_entry.contains(&0x10b0),
        "`inc eax; aaa; ret` kills AF before reading it and must NOT be in entry or af_entry"
    );
    // `inc eax; daa; ret`: `inc` kills AF, `daa` still reads CF -> in `entry`, NOT in `af_entry`.
    assert!(
        entry.contains(&0x10c0),
        "`inc eax; daa; ret` reads CF at entry"
    );
    assert!(
        !af_entry.contains(&0x10c0),
        "`inc eax; daa; ret` kills AF before `daa` and must NOT be in af_entry"
    );
    for &(pc, name, _) in &funcs_code[1..10] {
        assert!(
            entry.contains(&pc),
            "{name} ({pc:#x}) must be in flag_modes `entry` so enter_body preserves AF"
        );
        assert!(
            af_entry.contains(&pc),
            "{name} ({pc:#x}) must be in af_modes `af_entry`"
        );
    }

    // Also verify `callflags::marks` propagates `entry` into `marks.read`.
    let mut cg = CodeGen::new(&state, false, false, false);
    cg.ir_call_flags = Some((entry, ret));
    let mut ir = Ir::default();
    for f in &part.funcs {
        ir.regions
            .push(cg.try_ir(f, &part, &blocks).expect("lowered"));
    }
    let image: Vec<u8> = funcs_code.iter().flat_map(|f| f.0.to_le_bytes()).collect();
    let exports: Vec<u32> = funcs_code.iter().map(|f| f.0).collect();
    let marks = callflags::marks(
        &ir,
        &part,
        &blocks,
        &image,
        &exports,
        &HashMap::new(),
        cg.ir_call_flags.as_ref(),
        &Default::default(),
    )
    .expect("callflags::marks");
    assert!(!marks.read.contains(&0x1000));
    assert!(!marks.read.contains(&0x10b0));
    assert!(marks.read.contains(&0x10c0));
    for &(pc, name, _) in &funcs_code[1..10] {
        assert!(
            marks.read.contains(&pc),
            "{name} ({pc:#x}) must be in marks.read (IR_FLAGS_CLEAR_DF)"
        );
    }
}

/// Cross-function and split-chunk AF propagation in `func::af_modes` and `func::flag_modes`.
#[test]
fn af_modes_cross_function_and_split_chunks() {
    // 0x2000: caller -> call 0x2020 (aaa_callee); ret
    // 0x2010: tail_caller -> add al, 9; jmp 0x2020 (aaa_callee)
    // 0x2020: aaa_callee -> aaa; ret
    // 0x2030: ret_caller -> call 0x2040 (ret_callee); clc; daa; ret
    // 0x2040: ret_callee -> add al, 9; ret
    // 0x2050: split chunk 1 (whole=0x2050) -> add al, 9; jmp 0x2060
    // 0x2060: split chunk 2 (whole=0x2050) -> clc; daa; ret
    // 0x2070: ordinary -> add eax, ecx; ret
    let funcs_code: &[(u32, &[u8])] = &[
        (0x2000, &[0x04, 0x09, 0xe8, 0x19, 0x00, 0x00, 0x00, 0xc3]), // add al, 9; call 0x2020; ret
        (0x2010, &[0x04, 0x09, 0xe9, 0x09, 0x00, 0x00, 0x00]),       // add al, 9; jmp 0x2020
        (0x2020, &[0x37, 0xc3]),                                     // aaa; ret
        (0x2030, &[0xe8, 0x0b, 0x00, 0x00, 0x00, 0xf8, 0x27, 0xc3]), // call 0x2040; clc; daa; ret
        (0x2040, &[0x04, 0x09, 0xc3]),                               // add al, 9; ret
        (0x2050, &[0x04, 0x09, 0xe9, 0x09, 0x00, 0x00, 0x00]),       // add al, 9; jmp 0x2060
        (0x2060, &[0xf8, 0x27, 0xc3]),                               // clc; daa; ret
        (0x2070, &[0x01, 0xc8, 0xc3]),                               // add eax, ecx; ret
    ];

    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x2000, 0x1000);
    let mut blocks = HashMap::new();
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for &(pc, bytes) in funcs_code {
        state.mem.write_bytes(pc, bytes);
        let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        blocks.insert(
            pc,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
        owner.insert(pc, pc);
        funcs.push(Func {
            entry: pc,
            blocks: BTreeSet::from([pc]),
        });
    }
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: blocks.len(),
        funcs,
        owner,
        split: HashMap::from([(0x2050, 0x2050), (0x2060, 0x2050)]),
    };

    let (af_entry, af_ret) =
        super::func::af_modes(&part, &blocks, &Default::default(), &Default::default());
    assert!(af_entry.contains(&0x2020), "aaa_callee reads AF at entry");
    assert!(
        !af_entry.contains(&0x2000),
        "caller kills AF via `add al, 9` before call"
    );
    assert!(
        !af_entry.contains(&0x2010),
        "tail_caller kills AF via `add al, 9` before jmp"
    );
    assert!(
        af_ret.contains(&0x2040),
        "ret_callee must return AF to `call; clc; daa` caller"
    );
    assert!(
        !af_entry.contains(&0x2040),
        "ret_callee does not read AF at entry"
    );
    assert!(
        af_entry.contains(&0x2060),
        "split chunk 2 reads AF at entry"
    );
    assert!(
        !af_entry.contains(&0x2070) && !af_ret.contains(&0x2070),
        "ordinary fn has no AF"
    );

    // Also verify `flag_modes` marks `ret_callee` as returning flags because `clc; daa` reads AF.
    let super::flaglive::CallFlags::Readers { entry, ret } =
        super::func::flag_modes(&part, &blocks, &Default::default())
    else {
        unreachable!("expected CallFlags::Readers");
    };
    assert!(entry.contains(&0x2020));
    assert!(entry.contains(&0x2060));
    assert!(ret.contains(&0x2040));
    assert!(!entry.contains(&0x2070) && !ret.contains(&0x2070));
}

/// G2: `callflags::marks` leaves AF out of undefined-flag refusals so programs with an AF-only
/// read after an indirect call (`call eax; aaa` or `call eax; clc; daa`) still build cleanly.
#[test]
fn callflags_allows_undefined_af_after_indirect_call() {
    for (name, bytes) in [
        ("call_eax_aaa", &[0xffu8, 0xd0, 0x37, 0xc3][..]),
        ("call_eax_clc_daa", &[0xffu8, 0xd0, 0xf8, 0x27, 0xc3][..]),
    ] {
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x3000, 0x1000);
        state.mem.write_bytes(0x3000, bytes);
        let instrs = iced_x86::Decoder::with_ip(32, bytes, 0x3000, 0)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        let blocks = HashMap::from([(
            0x3000,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        )]);
        let part = Partition {
            jump_targets: HashMap::new(),
            incomplete_jumps: Default::default(),
            emitted_blocks: 1,
            funcs: vec![Func {
                entry: 0x3000,
                blocks: BTreeSet::from([0x3000]),
            }],
            owner: BTreeMap::from([(0x3000, 0x3000)]),
            split: HashMap::new(),
        };
        let cg = CodeGen::new(&state, false, false, false);
        let mut ir = Ir::default();
        ir.regions
            .push(cg.try_ir(&part.funcs[0], &part, &blocks).expect("lowered"));
        let marks = callflags::marks(
            &ir,
            &part,
            &blocks,
            &[],
            &[],
            &HashMap::new(),
            None,
            &Default::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: expected build to succeed, got error: {e}"));
        assert!(
            marks.warnings.is_empty(),
            "{name}: expected no undefined-AF warning, got: {:?}",
            marks.warnings
        );
    }
}

/// G11, G12: `AfLive` ignores `int` without an AF reader, and `kills_af` covers `xadd`,
/// `cmpxchg`, non-rep `cmps`/`scas`, nonzero-const shifts, `mul`/`div` while leaving out `rep`,
/// variable/zero counts, and `bt`/`bts`/`btr`/`btc`.
#[test]
fn g11_g12_af_kills_af() {
    use super::flaglive::{af_live_in_calls, kills_af};

    // G12: kills_af accepts xadd, cmpxchg, non-rep cmps/scas, nonzero-const shifts, mul/div,
    // and rejects rep forms, variable/zero shift counts, and bt/bts/btr/btc.
    let decode1 = |bytes: &[u8]| -> iced_x86::Instruction {
        iced_x86::Decoder::with_ip(32, bytes, 0x4000, 0).decode()
    };
    for (name, bytes) in [
        ("xadd eax, ebx", &[0x0fu8, 0xc1, 0xd8][..]),
        ("cmpxchg eax, ebx", &[0x0f, 0xb1, 0xd8]),
        ("cmpsb", &[0xa6]),
        ("scasd", &[0xaf]),
        ("shl eax, 1", &[0xd1, 0xe0]),
        ("shr eax, 3", &[0xc1, 0xe8, 0x03]),
        ("shld eax, ebx, 4", &[0x0f, 0xa4, 0xd8, 0x04]),
        ("mul ebx", &[0xf7, 0xe3]),
        ("imul eax, ebx", &[0x0f, 0xaf, 0xc3]),
        ("div ebx", &[0xf7, 0xf3]),
        ("idiv ebx", &[0xf7, 0xfb]),
    ] {
        assert!(kills_af(&decode1(bytes)), "{name} must kill AF");
    }
    for (name, bytes) in [
        ("repe cmpsb", &[0xf3u8, 0xa6][..]),
        ("repne scasb", &[0xf2, 0xae]),
        ("shl eax, cl", &[0xd3, 0xe0]),
        ("shl eax, 0", &[0xc1, 0xe0, 0x00]),
        ("shl eax, 32", &[0xc1, 0xe0, 0x20]),
        ("shld eax, ebx, cl", &[0x0f, 0xa5, 0xd8]),
        ("bt eax, 1", &[0x0f, 0xba, 0xe0, 0x01]),
        ("bts eax, ebx", &[0x0f, 0xab, 0xd8]),
        ("btr eax, ebx", &[0x0f, 0xb3, 0xd8]),
        ("btc eax, ebx", &[0x0f, 0xbb, 0xd8]),
    ] {
        assert!(!kills_af(&decode1(bytes)), "{name} must NOT kill AF");
    }

    // G11: `int 21h; ret` does NOT mark AF live at entry when no `reads_af` follows.
    let m = Module::Windows(WindowsModule {
        bits: 32,
        ..Default::default()
    });
    let bytes = &[0xcd, 0x21, 0xc3]; // int 21h; ret
    let instrs = iced_x86::Decoder::with_ip(32, bytes, 0x5000, 0)
        .into_iter()
        .map(|iced| Instr {
            ip: m.local_addr(iced.ip32()),
            iced,
            hint: None,
        })
        .collect();
    let blocks = HashMap::from([(
        0x5000u32,
        Block {
            name: None,
            ty: BlockType::Instrs(instrs),
        },
    )]);
    let f = Func {
        entry: 0x5000,
        blocks: BTreeSet::from([0x5000]),
    };
    let jt = HashMap::new();
    let cfg = super::dataflow::Cfg::new(&f, &blocks, &jt);
    let (af_live, _, _) = af_live_in_calls(&cfg, &Default::default(), &Default::default(), false);
    assert_eq!(
        af_live.get(&0x5000).copied(),
        Some(false),
        "int 21h without an AF reader must not mark AF live"
    );
}

/// Functions called through a table: a caller that reads AF after the call makes each of them
/// return it, a target that begins with `aaa` (AF undefined there) doesn't fail the build, and
/// AF alone doesn't make the call one that stops when its target returns no flags.
#[test]
fn af_and_calls_through_a_table() {
    let caller = |last: u8| vec![0xffu8, 0x14, 0x85, 0x00, 0x70, 0x00, 0x00, last, 0xc3];
    // (what follows the call, the targets' first instruction, af_modes `ret` has the targets)
    for (name, last, first, returns_af) in [
        ("call [t+eax*4]; lahf", 0x9fu8, &[0x00u8, 0xd8][..], true),
        ("call [t+eax*4]; aaa", 0x37, &[0x00, 0xd8], true),
        ("call [t+eax*4]; nop, targets aaa", 0x90, &[0x37], false),
    ] {
        let target = [first, &[0xc3]].concat();
        let funcs_code = [
            (0x6000u32, caller(last)),
            (0x6010, target.clone()),
            (0x6020, target),
        ];
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                ..Default::default()
            }),
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x6000, 0x1000);
        let mut blocks = HashMap::new();
        let mut funcs = Vec::new();
        let mut owner = BTreeMap::new();
        for (pc, bytes) in &funcs_code {
            let pc = *pc;
            state.mem.write_bytes(pc, bytes);
            let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: state.module.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            blocks.insert(
                pc,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            );
            owner.insert(pc, pc);
            funcs.push(Func {
                entry: pc,
                blocks: BTreeSet::from([pc]),
            });
        }
        let part = Partition {
            jump_targets: HashMap::from([(0x6000, vec![0x6010, 0x6020])]),
            incomplete_jumps: Default::default(),
            emitted_blocks: blocks.len(),
            funcs,
            owner,
            split: HashMap::new(),
        };
        let (_, af_ret) =
            super::func::af_modes(&part, &blocks, &Default::default(), &Default::default());
        for t in [0x6010, 0x6020] {
            assert_eq!(af_ret.contains(&t), returns_af, "{name}: {t:#x}");
        }
        // `lahf` reads the other flags too: only the AF-only cases say anything here.
        if last == 0x9f {
            continue;
        }
        let super::flaglive::CallFlags::Readers { entry, ret } =
            super::func::flag_modes(&part, &blocks, &Default::default())
        else {
            unreachable!("expected CallFlags::Readers");
        };
        let mut cg = CodeGen::new(&state, false, false, false);
        cg.ir_call_flags = Some((entry, ret));
        let mut ir = Ir::default();
        for f in &part.funcs {
            ir.regions
                .push(cg.try_ir(f, &part, &blocks).expect("lowered"));
        }
        let marks = callflags::marks(
            &ir,
            &part,
            &blocks,
            &[],
            &[],
            &HashMap::new(),
            cg.ir_call_flags.as_ref(),
            &Default::default(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(marks.pointer_flag_calls.is_empty(), "{name}");
    }
}
