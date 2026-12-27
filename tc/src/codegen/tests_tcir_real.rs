//! Real-mode 16-bit DOS IR mode tests (`tcir_real.rs`, `front_real.rs`, `llvm_real.rs`):
//! partitioning, instruction lowering, `loope` (#3074), `aam`/`aad` & real-mode SMC guards
//! (#2982, #3095), `INT 0` divide errors (#3157), all-or-nothing refusal reporting (#2852),
//! and generated crate layout (`enter_real`, `FUNCS`, `ir_mode_check!(real ...)`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use runtime::SegOfs;

use super::CodeGen;
use super::func::{Func, Partition};
use super::tcir_dos::Refused;
use crate::{Block, BlockType, DOSModule, IP, Instr, Module, State, ir};

const SEG: u16 = 0x1000;
const BASE: u32 = (SEG as u32) << 4;

fn real_state(blocks_bytes: &[(u16, &[u8])]) -> State {
    let mut state = State {
        module: Module::DOS(DOSModule {
            load_segment: SEG,
            psp_segment: SEG - 0x10,
            stack_segment: SEG + 0x100,
            stack_pointer: 0x0400,
            entry_point: blocks_bytes.first().map_or(0x100, |b| b.0),
            code_memory: BASE..BASE + 0x2000,
            is_com: false,
        }),
        ..Default::default()
    };
    state.mem.reserve("real".into(), BASE, 0x2000);
    for &(ofs, bytes) in blocks_bytes {
        let lin = SegOfs::new(SEG, ofs).abs();
        state.mem.write_bytes(lin, bytes);
        let instrs: Vec<Instr> = Decoder::with_ip(16, bytes, ofs as u64, DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: IP::Seg(SegOfs::new(SEG, iced.ip16())),
                iced,
                hint: None,
            })
            .collect();
        state.blocks.insert(
            lin,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state.detect_smc();
    state
}

fn lower_real(blocks_bytes: &[(u16, &[u8])]) -> ir::Region {
    let state = real_state(blocks_bytes);
    let entry = SegOfs::new(SEG, blocks_bytes[0].0).abs();
    let addrs: BTreeSet<u32> = blocks_bytes
        .iter()
        .map(|&(o, _)| SegOfs::new(SEG, o).abs())
        .collect();
    let owner: BTreeMap<u32, u32> = addrs.iter().map(|&a| (a, entry)).collect();
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![Func {
            entry,
            blocks: addrs,
        }],
        owner,
        emitted_blocks: blocks_bytes.len(),
        split: HashMap::new(),
    };
    CodeGen::new(&state, false, false, false)
        .try_ir_real(&part.funcs[0], SEG, &part, &state.blocks)
        .unwrap_or_else(|e| panic!("try_ir_real failed: {e:x?}"))
}

#[test]
fn real_mode_core_instructions_lower() {
    for (name, bytes) in [
        ("arith + ret", &[0x01, 0xd8, 0xc3][..]), // add ax, bx; ret
        ("66h 32-bit add", &[0x66, 0x01, 0xd8, 0xc3]), // add eax, ebx; ret
        ("67h addr32 mov", &[0x67, 0x8b, 0x44, 0x98, 0x04, 0xc3]), // mov ax, [eax+ebx*4+4]; ret
        ("es override", &[0x26, 0x8b, 0x07, 0xc3]), // mov ax, es:[bx]; ret
        ("push/pop sreg", &[0x1e, 0x07, 0xc3]),   // push ds; pop es; ret
        ("pusha/popa", &[0x60, 0x61, 0xc3]),      // pusha; popa; ret
        ("pushad/popad", &[0x66, 0x60, 0x66, 0x61, 0xc3]), // pushad; popad; ret
        ("pushf/popf", &[0x9c, 0x9d, 0xc3]),      // pushf; popf; ret
        ("enter/leave 16", &[0xc8, 0x08, 0x00, 0x00, 0xc9, 0xc3]),
        (
            "enter/leave 32",
            &[0x66, 0xc8, 0x08, 0x00, 0x00, 0x66, 0xc9, 0xc3],
        ),
        ("callf", &[0x9a, 0x00, 0x02, 0x00, 0x20]), // call far 2000:0200
        ("jmpf", &[0xea, 0x00, 0x02, 0x00, 0x20]),  // jmp far 2000:0200
        ("retf", &[0xcb]),
        ("retf 4", &[0xca, 0x04, 0x00]),
        ("iret", &[0xcf]),
        ("iretd", &[0x66, 0xcf]),
        ("int 21h", &[0xcd, 0x21]),
        ("int3", &[0xcc]),
        ("into", &[0xce]),
        ("loope (#3074)", &[0xe1, 0xfe]), // loope $
        ("loopne", &[0xe0, 0xfe]),
        ("loop", &[0xe2, 0xfe]),
        ("jcxz", &[0xe3, 0x00]),
        ("aam 10 (#2982)", &[0xd4, 0x0a, 0xc3]),
        ("aam 0 (#3157)", &[0xd4, 0x00, 0xc3]),
        ("aad 10 (#2982)", &[0xd5, 0x0a, 0xc3]),
        ("div bl (#3157)", &[0xf6, 0xf3, 0xc3]),
        ("idiv cx (#3157)", &[0xf7, 0xf9, 0xc3]),
        ("in/out/str_io", &[0xe4, 0x60, 0xe6, 0x61, 0xf3, 0x6e, 0xc3]),
        ("cli/sti/hlt", &[0xfa, 0xfb, 0xf4, 0xc3]),
        ("rep movsb", &[0xf3, 0xa4, 0xc3]),
        ("rep stosw", &[0xf3, 0xab, 0xc3]),
        ("repe cmpsb", &[0xf3, 0xa6, 0xc3]),
        ("repne scasb", &[0xf2, 0xae, 0xc3]),
        (
            "xlatb/lds/les/smsw/salc",
            &[0xd7, 0xc5, 0x07, 0xc4, 0x1f, 0x0f, 0x01, 0xe0, 0xd6, 0xc3],
        ),
    ] {
        let r = lower_real(&[(0x100, bytes)]);
        assert!(r.real, "{name}");
        let ll = crate::llvm::module_tc(&[&r], &|_| None);
        assert!(ll.contains("define dso_local i64 @t_10100"), "{name}: {ll}");
    }
}

/// Real-mode busy-wait loop head gets `Op::DosDue` so interrupts are served.
#[test]
fn real_mode_loop_head_polls() {
    // 0100: dec cx; jnz 0100; 0103: ret
    let r = lower_real(&[(0x100, &[0x49, 0x75, 0xfd]), (0x103, &[0xc3])]);
    assert!(r.real);
    assert!(
        r.blocks[0]
            .ops
            .iter()
            .any(|op| matches!(op, ir::Op::DosDue)),
        "expected Op::DosDue at loop head"
    );
}

/// Real-mode SMC (#2982, #3095): a store into `aam`'s baked immediate or an opcode populates
/// `smc_real_sites`, and real-mode IR emits `EXIT_GUARD` byte checks on it; a store into a
/// normal immediate (`add ax, imm16`) goes into `smc_writable16` and reads from memory.
#[test]
fn real_mode_smc_aam_and_immediate() {
    let s = real_state(&[
        // 0100: mov byte cs:[0111h], 16  (patches aam's base)
        //       mov byte cs:[0113h], 5   (patches add al, imm8's immediate)
        //       ret
        (
            0x100,
            &[
                0x2e, 0xc6, 0x06, 0x11, 0x01, 0x10, 0x2e, 0xc6, 0x06, 0x13, 0x01, 0x05, 0xc3,
            ],
        ),
        // 0110: aam 10; add al, 1; ret
        (0x110, &[0xd4, 0x0a, 0x04, 0x01, 0xc3]),
    ]);
    // add al, 1 at 0x10112..0x10114 is in smc_writable16.
    assert_eq!(s.smc_writable16, vec![BASE + 0x112..BASE + 0x114]);
    // aam 10 at 0x10110..0x10112 is a guarded real-mode SMC site.
    assert_eq!(s.smc_real_sites.len(), 1, "{:x?}", s.smc_real_sites);
    assert_eq!(s.smc_real_sites[0].start, BASE + 0x110);
    assert_eq!(s.smc_real_sites[0].end, BASE + 0x112);

    let entry = BASE + 0x110;
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![Func {
            entry,
            blocks: [entry].into_iter().collect(),
        }],
        owner: [(entry, entry)].into_iter().collect(),
        emitted_blocks: 1,
        split: HashMap::new(),
    };
    let r = CodeGen::new(&s, false, false, false)
        .try_ir_real(&part.funcs[0], SEG, &part, &s.blocks)
        .expect("guarded real-mode function lowers");
    let guards = super::tcir::guard_addrs(&r);
    assert!(guards.contains(&(BASE + 0x110)), "{guards:x?}");
}

/// All-or-nothing refusal reporting for real-mode DOS (`Refused::add_real`, #2852).
#[test]
fn real_mode_refused_reports_every_instruction() {
    // 0100: verr ax; verw bx; ret
    let s = real_state(&[(0x100, &[0x0f, 0x00, 0xe0, 0x0f, 0x00, 0xeb, 0xc3])]);
    let entry = BASE + 0x100;
    let f = Func {
        entry,
        blocks: [entry].into_iter().collect(),
    };
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![Func {
            entry,
            blocks: [entry].into_iter().collect(),
        }],
        owner: [(entry, entry)].into_iter().collect(),
        emitted_blocks: 1,
        split: HashMap::new(),
    };
    let err = CodeGen::new(&s, false, false, false)
        .try_ir_real(&f, SEG, &part, &s.blocks)
        .unwrap_err();
    assert_eq!(err.1, Some((entry, Mnemonic::Verr)));
    let mut refused = Refused::default();
    refused.add_real(&f, SEG, &s.blocks, err);
    let msg = refused
        .error("16-bit real-mode IR requires every function to lower")
        .expect("error text");
    assert!(
        msg.starts_with(
            "tc IR: refused functions (16-bit real-mode IR requires every function to lower):\n"
        ),
        "{msg}"
    );
    assert!(
        !msg.contains("strict IR mode"),
        "real-mode refusal must not blame --strict-ir: {msg}"
    );
    assert!(msg.contains("verr ax at 10100 in function 10100"), "{msg}");
    assert!(msg.contains("verw bx at 10103 in function 10100"), "{msg}");
}

/// Full `gen_file` on a real-mode DOS module emits `enter_real`, `FUNCS`,
/// `ir_mode_check!(real ...)`, `ir/t_*.ll`, `ir/lowered.txt`, `ir/unlowered.txt`, and `build.rs`.
#[test]
fn real_mode_gen_file_emits_ir_crate() {
    let s = real_state(&[
        (0x100, &[0xb8, 0x01, 0x00, 0xe8, 0x02, 0x00]), // mov ax, 1; call 0108
        (0x106, &[0xcd, 0x20]),                         // int 20h
        (0x108, &[0x40, 0xc3]),                         // inc ax; ret
    ]);
    let dir = std::env::temp_dir().join(format!("tc-real-ir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // X2: stale cold.funcs and cold_NN.rs from a prior run must be deleted in real mode too.
    std::fs::create_dir_all(dir.join("src/generated")).unwrap();
    std::fs::write(dir.join("cold.funcs"), "10100\n").unwrap();
    std::fs::write(dir.join("src/generated/cold_00.rs"), "// stale\n").unwrap();
    let mut cg = CodeGen::new(&s, false, false, false);
    cg.gen_file(dir.to_str().unwrap()).expect("gen_file");
    assert!(
        !dir.join("cold.funcs").exists(),
        "stale cold.funcs must be deleted in real mode"
    );
    assert!(
        !dir.join("src/generated/cold_00.rs").exists(),
        "stale cold_00.rs must be deleted in real mode"
    );

    let generated = std::fs::read_to_string(dir.join("src/generated.rs")).unwrap();
    assert!(
        generated.contains("Cont(Context::enter_real, 0x10100)"),
        "{generated}"
    );
    assert!(
        generated.contains("runtime::tcir_real::enter("),
        "{generated}"
    );
    assert!(
        generated.contains("runtime::ir_mode_check!(real "),
        "{generated}"
    );
    assert!(
        generated.contains("pub const BLOCKS: runtime::CodeMap<ContFn> = runtime::CodeMap::EMPTY"),
        "{generated}"
    );
    assert!(generated.contains("const FUNCS:"), "{generated}");
    assert!(dir.join("build.rs").exists());
    assert!(dir.join("ir/t_10100.ll").exists());
    assert!(dir.join("ir/t_10108.ll").exists());
    let unl = std::fs::read_to_string(dir.join("ir/unlowered.txt")).unwrap();
    assert_eq!(unl.lines().count(), 1, "expected 0 unlowered: {unl}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// H530: a .COM program registered through `init_system_hooks` translates cleanly in real-mode IR
/// whether it ends via `int 20h` or via a plain `ret` to PSP:0000 (`segofs(DOSBOX_SEG, 0)`), and
/// registers `(psp0, ::dos::exit)` in `BLOCKS` without falsely complaining about `--extern`.
#[test]
fn com_program_through_init_system_hooks_int20_and_ret() {
    let psp_zero = runtime::segofs(dos::DOSBOX_SEG, 0);
    let entry_addr = runtime::segofs(dos::DOSBOX_SEG, 0x100);
    let cases: [(&str, &[u8]); 2] = [
        // mov ax, 1; int 20h
        ("int20", &[0xb8, 0x01, 0x00, 0xcd, 0x20]),
        // mov ax, 2; ret (returns to PSP:0000 via the 0x0000 word at SS:FFFE)
        ("ret0", &[0xb8, 0x02, 0x00, 0xc3]),
    ];
    for (tag, bytes) in cases {
        let mut state = State::default();
        let module = crate::com::load_com(&mut state.mem, bytes.to_vec());
        state.module = Module::DOS(module);
        state.init_system_hooks();
        state.gather(crate::gather::Gather::default());

        let dir = std::env::temp_dir().join(format!("tc-com-h530-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();

        let mut cg = CodeGen::new(&state, false, false, false);
        cg.gen_file(dir.to_str().unwrap())
            .unwrap_or_else(|e| panic!(".COM ({tag}) must translate in real-mode IR: {e}"));

        let generated = std::fs::read_to_string(dir.join("src/generated.rs")).unwrap();
        assert!(
            generated.contains(&format!("Cont(Context::enter_real, {entry_addr:#x})")),
            "{tag}: {generated}"
        );
        let first_granule = psp_zero >> runtime::codemap::GRANULE_BITS;
        let low_bits = psp_zero & ((1 << runtime::codemap::GRANULE_BITS) - 1);
        assert!(
            generated.contains("static FNS: [ContFn; 1] = [::dos::exit];")
                && generated.contains(&format!(
                    "first: {first_granule:#x}, starts: &[0,1], rows: &[{low_bits:#x},]"
                )),
            "{tag}: BLOCKS must map PSP:0000 ({psp_zero:#x}) to ::dos::exit:\n{generated}"
        );
        assert!(
            generated.contains("pub const BLOCKS: runtime::CodeMap<ContFn> = "),
            "{tag}: {generated}"
        );
        assert!(
            dir.join(format!("ir/t_{entry_addr:x}.ll")).exists(),
            "{tag}: entry IR module missing"
        );
        let unl = std::fs::read_to_string(dir.join("ir/unlowered.txt")).unwrap();
        assert_eq!(unl.lines().count(), 1, "{tag}: expected 0 unlowered: {unl}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // H532: a real-mode refusal during gen_file reports the real-mode reason, not "(strict IR mode)".
    let bad = real_state(&[(0x100, &[0x0f, 0x00, 0xe0, 0xc3])]); // verr ax; ret
    let dir = std::env::temp_dir().join(format!("tc-real-h532-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let mut cg = CodeGen::new(&bad, false, false, false);
    let err = cg
        .gen_file(dir.to_str().unwrap())
        .expect_err("real-mode refusal must fail without --strict-ir")
        .to_string();
    assert!(
        err.contains("16-bit real-mode IR requires every function to lower"),
        "{err}"
    );
    assert!(!err.contains("strict IR mode"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
