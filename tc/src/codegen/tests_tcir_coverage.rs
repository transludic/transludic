//! F3 (ticket 2854): `TC_COVERAGE=1` and `TC_COVERAGE=counts` in tc IR mode.
//!
//! Proves:
//! 1. `coverage.map` generated under IR mode matches the exact hand-checked map for every
//!    module kind (32-bit Windows, flat 32-bit DOS, real-mode 16-bit DOS, and 64-bit Windows)
//!    in both `TC_COVERAGE=1` (`Mode::Flags`) and `TC_COVERAGE=counts` (`Mode::Counts`),
//!    including blocks LLVM merges/folds, thunks, switches, `icall`, `ijmp`, API hints, `gap`
//!    blocks, and per-block `@tcir_cov_tick` instruction counts.
//! 2. Generated Rust exports the module coverage array under `#[unsafe(export_name = "tcir_cov_...")]`
//!    and calls `cov_register()` from `init`, and emitted `.ll`, `.ll-x86_64`, `.ll-aarch64`,
//!    and `.ll-wasm32` reference the exact same symbol (and `@tcir_cov_tick` in `Counts` mode).
//! 3. When `TC_COVERAGE` is off (`Mode::Off`), emitted `.ll` / `.ll-x86_64` / `.ll-aarch64` /
//!    `.ll-wasm32` contain zero coverage declarations or instructions.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use runtime::SegOfs;

use super::coverage::{self, Mode};
use super::tcir;
use super::{CodeGen, Target};
use crate::{Block, BlockType, DOSModule, IP, Instr, Module, State, WindowsModule};

fn temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tc-cov-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    dir
}

fn decode_block(bits: u32, addr: u32, bytes: &[u8], call_hint: Option<&str>) -> Block {
    let instrs: Vec<Instr> = Decoder::with_ip(bits, bytes, addr as u64, DecoderOptions::NONE)
        .into_iter()
        .map(|iced| Instr {
            ip: IP::Flat(iced.ip32()),
            hint: call_hint
                .filter(|_| iced.mnemonic() == Mnemonic::Call)
                .map(|h| h.to_string()),
            iced,
        })
        .collect();
    Block {
        name: None,
        ty: BlockType::Instrs(instrs),
    }
}

/// A 32-bit Windows module covering branches, straight-line fallthrough blocks LLVM folds,
/// a loop, a direct call, an API-hinted call, `icall`, `switch`, `ijmp`, `thunk`, and a `gap`.
fn rich_win32_state() -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x40_0000,
            image_size: 0x4000,
            entry_point: 0x40_1000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x40_1000, 0x2000);

    // Entry function at 0x401000:
    //   0x401000: test eax, eax; jz 0x401010       (2 instrs)
    //   0x401004: add eax, 1; nop                  (2 instrs; falls through to 0x401008)
    //   0x401008: add eax, 2; jmp 0x401020         (2 instrs; LLVM merges 0x401004+0x401008)
    //   0x401010: call 0x401060                    (1 instr; falls through to 0x401015)
    //   0x401015: mov ecx, 3                       (1 instr; falls through to loop 0x40101a)
    //   0x40101a: dec ecx; jnz 0x40101a            (2 instrs; self-loop, falls through to 0x401020)
    //   0x401020: call [0x402000] (api hint)       (1 instr; api=..., falls through to 0x401026)
    //   0x401026: ret                              (1 instr)
    //
    // Secondary function at 0x401060 (helper):
    //   0x401060: add eax, 5; ret
    //
    // Thunk function at 0x401070:
    //   0x401070: jmp 0x401060                     (thunk tag)
    //
    // Function at 0x401080 with icall, switch, ijmp, and gap:
    //   0x401080: call eax                         (icall tag; falls through to 0x401082)
    //   0x401082: test ecx, ecx; jz 0x401090
    //   0x401086: jmp dword ptr [eax*4 + 0x402100] (switch tag via jump_targets)
    //   0x401090: test edx, edx; jz 0x4010a0
    //   0x401094: jmp edx                          (ijmp tag)
    //   0x4010a0: ud2                              (gap tag)
    //   0x4010b0: mov eax, 1; ret                  (switch arm 0)
    //   0x4010b8: mov eax, 2; ret                  (switch arm 1)
    let blocks: &[(u32, &[u8], Option<&str>)] = &[
        (0x40_1000, &[0x85, 0xc0, 0x74, 0x0c], None),
        (0x40_1004, &[0x83, 0xc0, 0x01, 0x90], None),
        (0x40_1008, &[0x83, 0xc0, 0x02, 0xeb, 0x13], None),
        (0x40_1010, &[0xe8, 0x4b, 0x00, 0x00, 0x00], None),
        (0x40_1015, &[0xb9, 0x03, 0x00, 0x00, 0x00], None),
        (0x40_101a, &[0x49, 0x75, 0xfd], None),
        (0x40_101d, &[0xeb, 0x01], None),
        (
            0x40_1020,
            &[0xff, 0x15, 0x00, 0x20, 0x40, 0x00],
            Some("kernel32::GetTickCount_stdcall"),
        ),
        (0x40_1026, &[0xc3], None),
        (0x40_1060, &[0x83, 0xc0, 0x05, 0xc3], None),
        (0x40_1070, &[0xe9, 0xeb, 0xff, 0xff, 0xff], None),
        (0x40_1080, &[0xff, 0xd0], None),
        (0x40_1082, &[0x85, 0xc9, 0x74, 0x0a], None),
        (0x40_1086, &[0xff, 0x24, 0x85, 0x00, 0x21, 0x40, 0x00], None),
        (0x40_1090, &[0x85, 0xd2, 0x74, 0x0c], None),
        (0x40_1094, &[0xff, 0xe2], None),
        (0x40_10a0, &[0x0f, 0x0b], None),
        (0x40_10b0, &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3], None),
        (0x40_10b8, &[0xb8, 0x02, 0x00, 0x00, 0x00, 0xc3], None),
    ];
    for &(addr, bytes, hint) in blocks {
        state.mem.write_bytes(addr, bytes);
        state
            .blocks
            .insert(addr, decode_block(32, addr, bytes, hint));
    }
    state
        .jump_targets
        .insert(0x40_1086, vec![0x40_10b0, 0x40_10b8]);
    state.entries.extend([0x40_1060, 0x40_1070, 0x40_1080]);
    state
}

fn generate_win(
    state: &State,
    mode: Mode,
    tag: &str,
) -> (String, Option<String>, HashMap<String, String>) {
    let dir = temp_dir(tag);
    let mut cg = CodeGen::new(state, false, true, false);
    cg.set_coverage_mode(mode);
    cg.gen_file(dir.to_str().unwrap()).unwrap();
    let rust_src = cg.buf.clone();
    let map = std::fs::read_to_string(dir.join("coverage.map")).ok();
    let mut ir_files = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(dir.join("ir")) {
        for ent in rd.flatten() {
            if let Ok(s) = std::fs::read_to_string(ent.path()) {
                ir_files.insert(ent.file_name().to_string_lossy().into_owned(), s);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    (rust_src, map, ir_files)
}

#[test]
fn coverage_win32_map_and_ir_symbols() {
    let state = rich_win32_state();
    let expected_addrs: &[u32] = &[
        0x40_1000, 0x40_1004, 0x40_1008, 0x40_1010, 0x40_1015, 0x40_101a, 0x40_101d, 0x40_1020,
        0x40_1026, 0x40_1060, 0x40_1070, 0x40_1080, 0x40_1082, 0x40_1086, 0x40_1090, 0x40_1094,
        0x40_10a0, 0x40_10b0, 0x40_10b8,
    ];
    let expected_hash = coverage::hash("exe", expected_addrs);
    // Checked by hand against the block bytes in `rich_win32_state()`:
    // 19 blocks across 4 functions (0x401000, 0x401060, 0x401070, 0x401080),
    // including folded straight-line blocks 0x401004/0x401008, short-jmp thunk 0x40101d,
    // api-hinted call 0x401020, rel32 thunk 0x401070, icall 0x401080, switch 0x401086,
    // ijmp 0x401094, and ud2 gap 0x4010a0.
    let expected_map = format!(
        "# theseus coverage map 1\n\
         M exe 0x400000 {expected_hash:#x} 19 0x4000\n\
         B 0x401000 0x401000\n\
         B 0x401004 0x401000\n\
         B 0x401008 0x401000\n\
         B 0x401010 0x401000\n\
         B 0x401015 0x401000\n\
         B 0x40101a 0x401000\n\
         B 0x40101d 0x401000 thunk\n\
         B 0x401020 0x401000 api=0x0:kernel32::GetTickCount\n\
         B 0x401026 0x401000\n\
         B 0x401060 0x401060\n\
         B 0x401070 0x401070 thunk\n\
         B 0x401080 0x401080 icall\n\
         B 0x401082 0x401080\n\
         B 0x401086 0x401080 switch\n\
         B 0x401090 0x401080\n\
         B 0x401094 0x401080 ijmp\n\
         B 0x4010a0 0x401080 gap\n\
         B 0x4010b0 0x401080\n\
         B 0x4010b8 0x401080\n"
    );
    let sym = coverage::symbol(expected_hash);

    for mode in [Mode::Flags, Mode::Counts] {
        let (rust_ir, map_ir, ir_files) = generate_win(&state, mode, "ir");
        let map_ir = map_ir.expect("IR mode must write coverage.map");
        assert_eq!(map_ir, expected_map);

        // Verify functions were actually lowered to IR.
        let lowered = ir_files
            .get("lowered.txt")
            .expect("IR mode must emit ir/lowered.txt");
        assert!(
            lowered.contains("401000 "),
            "0x401000 not lowered:\n{lowered}"
        );
        assert!(
            lowered.contains("401060 "),
            "0x401060 not lowered:\n{lowered}"
        );
        assert!(
            lowered.contains("401080 "),
            "0x401080 not lowered:\n{lowered}"
        );

        assert!(
            rust_ir.contains("cov_register();"),
            "missing cov_register()"
        );
        assert!(
            rust_ir.contains(&format!("#[unsafe(export_name = \"{sym}\")]")),
            "missing export_name {sym}"
        );
        assert!(
            rust_ir.contains("pub(crate) static mut COV: [u8; 19] = [0; 19];"),
            "COV array size must match 19 blocks"
        );

        // Check portable, x86_64, and aarch64 IR files all reference @{sym}.
        let mut saw_ll = 0;
        let mut saw_x86 = 0;
        let mut saw_arm = 0;
        for (fname, content) in &ir_files {
            if fname.ends_with(".ll") {
                saw_ll += 1;
                assert!(
                    content.contains(&format!("@{sym} = external global [0 x i8]")),
                    "{fname} missing external global @{sym}"
                );
                if mode.is_counts() {
                    assert!(
                        content.contains("declare void @tcir_cov_tick(i64)"),
                        "{fname} missing @tcir_cov_tick decl"
                    );
                    assert!(
                        content.contains("call void @tcir_cov_tick(i64 "),
                        "{fname} missing @tcir_cov_tick call"
                    );
                } else {
                    assert!(
                        !content.contains("tcir_cov_tick"),
                        "{fname} should not reference tcir_cov_tick in Flags mode"
                    );
                    assert!(
                        content.contains("store i8 1, ptr "),
                        "{fname} missing store i8 1 in Flags mode"
                    );
                }
            } else if fname.ends_with(".ll-x86_64") {
                saw_x86 += 1;
                assert!(
                    content.contains(&format!("@{sym} = external global [0 x i8]")),
                    "{fname} missing external global @{sym}"
                );
            } else if fname.ends_with(".ll-aarch64") {
                saw_arm += 1;
                assert!(
                    content.contains(&format!("@{sym} = external global [0 x i8]")),
                    "{fname} missing external global @{sym}"
                );
            }
        }
        assert!(saw_ll > 0 && saw_x86 > 0 && saw_arm > 0);
        if mode.is_counts() {
            // H551: verify the exact `(block_idx -> tick)` instruction count emitted for every
            // one of the 19 blocks in `rich_win32_state()`, checking every `getelementptr` +
            // `tcir_cov_tick` pair across all portable `.ll` files (internal leaves may repeat
            // a callee's blocks with the same tick).
            let expected_ticks: [u32; 19] = [
                2, // 0:  0x401000 (test eax, eax; jz)
                2, // 1:  0x401004 (add eax, 1; nop)
                2, // 2:  0x401008 (add eax, 2; jmp)
                1, // 3:  0x401010 (call 0x401060)
                1, // 4:  0x401015 (mov ecx, 3)
                2, // 5:  0x40101a (dec ecx; jnz)
                1, // 6:  0x40101d (jmp 0x401020)
                1, // 7:  0x401020 (call [0x402000])
                1, // 8:  0x401026 (ret)
                2, // 9:  0x401060 (add eax, 5; ret)
                1, // 10: 0x401070 (jmp 0x401060)
                1, // 11: 0x401080 (call eax)
                2, // 12: 0x401082 (test ecx, ecx; jz)
                1, // 13: 0x401086 (jmp [table])
                2, // 14: 0x401090 (test edx, edx; jz)
                1, // 15: 0x401094 (jmp edx)
                1, // 16: 0x4010a0 (ud2)
                2, // 17: 0x4010b0 (mov eax, 1; ret)
                2, // 18: 0x4010b8 (mov eax, 2; ret)
            ];
            let gep_pat = format!(" = getelementptr i8, ptr @{sym}, i64 ");
            let mut seen: std::collections::BTreeMap<usize, u32> =
                std::collections::BTreeMap::new();
            for (fname, content) in &ir_files {
                if !fname.ends_with(".ll") {
                    continue;
                }
                let lines: Vec<&str> = content.lines().collect();
                for (i, line) in lines.iter().enumerate() {
                    if let Some((_, rest)) = line.split_once(&gep_pat) {
                        let idx: usize = rest.trim().parse().expect("cov block idx");
                        let tick_line = lines.get(i + 6).expect("cov tick line");
                        let tick: u32 = tick_line
                            .trim()
                            .strip_prefix("call void @tcir_cov_tick(i64 ")
                            .and_then(|s| s.strip_suffix(')'))
                            .expect("tcir_cov_tick call")
                            .parse()
                            .expect("cov tick count");
                        if let Some(&prev) = seen.get(&idx) {
                            assert_eq!(prev, tick, "block {idx} tick mismatch across bodies");
                        }
                        seen.insert(idx, tick);
                    }
                }
            }
            let got: Vec<u32> = (0..expected_ticks.len())
                .map(|i| {
                    *seen
                        .get(&i)
                        .unwrap_or_else(|| panic!("missing cov block {i}"))
                })
                .collect();
            assert_eq!(got, expected_ticks);
            assert_eq!(seen.len(), expected_ticks.len());
        }
    }
}

#[test]
fn coverage_off_emits_zero_coverage_ir() {
    let state = rich_win32_state();
    let (rust_src, map, ir_files) = generate_win(&state, Mode::Off, "off");
    assert!(map.is_none(), "Mode::Off must not write coverage.map");
    assert!(
        !rust_src.contains("cov_register"),
        "unexpected cov_register"
    );
    assert!(!rust_src.contains("tcir_cov_"), "unexpected tcir_cov_");
    for (fname, content) in &ir_files {
        assert!(
            !content.contains("tcir_cov"),
            "{fname} must not contain any coverage symbols when TC_COVERAGE is off"
        );
    }
}

#[test]
fn coverage_wasm_target_emits_valid_ir_and_zero_overhead_when_off() {
    let state = rich_win32_state();
    let mut cg_off = CodeGen::new(&state, false, true, false);
    cg_off.set_coverage_mode(Mode::Off);
    let part = cg_off.partition(true, Some(Target::Wasm), None);
    let f = &part.funcs[0];
    let r_off = cg_off.try_ir(f, &part, &state.blocks).unwrap();
    let resolve = |_: u32| None;
    let mut plan_off = crate::llvm::Indirect::default();
    plan_off.registers = Some(&crate::calls::X86_64);
    let regions_off = [r_off];
    let mods_off: Vec<(String, String)> =
        tcir::modules_for(&regions_off, &resolve, plan_off, Some(Target::Wasm)).collect();
    assert!(
        mods_off
            .iter()
            .any(|(name, _)| name.ends_with(".ll-wasm32")),
        "expected .ll-wasm32 output"
    );
    for (name, text) in &mods_off {
        assert!(
            !text.contains("tcir_cov"),
            "Mode::Off {name} must not contain coverage symbols"
        );
    }

    let (_, _, _, hash) = cg_off.coverage_meta(&part);
    let sym = coverage::symbol(hash);

    for mode in [Mode::Flags, Mode::Counts] {
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.set_coverage_mode(mode);
        cg.coverage = Some(coverage::Coverage::with_counts(
            part.owner.keys().copied(),
            &state.blocks,
            mode.is_counts(),
        ));
        let r = cg.try_ir(f, &part, &state.blocks).unwrap();
        let mut plan = crate::llvm::Indirect::default();
        plan.registers = Some(&crate::calls::X86_64);
        plan.cov_sym = Some(sym.clone());
        let regions = [r];
        let mods: Vec<(String, String)> =
            tcir::modules_for(&regions, &resolve, plan, Some(Target::Wasm)).collect();
        assert!(
            mods.iter().any(|(name, _)| name.ends_with(".ll-wasm32")),
            "expected .ll-wasm32 output for {mode:?}"
        );
        for (name, text) in &mods {
            assert!(
                text.contains(&format!("@{sym} = external global [0 x i8]")),
                "{mode:?} {name} missing @{sym}"
            );
            if mode.is_counts() {
                assert!(
                    text.contains("call void @tcir_cov_tick(i64 "),
                    "{mode:?} {name} missing @tcir_cov_tick"
                );
            } else {
                assert!(
                    text.contains("store i8 1, ptr "),
                    "{mode:?} {name} missing store i8 1"
                );
            }
        }
    }
}

#[test]
fn coverage_flat_dos_map_and_ir() {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x1000,
            image_size: 0x2000,
            entry_point: 0x1000,
            flat_dos: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("dos".into(), 0x1000, 0x2000);
    // 0x1000: mov ecx, 4; test eax, eax; jz 0x1010   (3 instrs)
    // 0x1009: dec ecx; jnz 0x1009                    (2 instrs)
    // 0x100c: mov eax, 1; ret                        (2 instrs)
    // 0x1010: xor eax, eax; ret                      (2 instrs)
    let blocks: &[(u32, &[u8])] = &[
        (
            0x1000,
            &[0xb9, 0x04, 0x00, 0x00, 0x00, 0x85, 0xc0, 0x74, 0x07],
        ),
        (0x1009, &[0x49, 0x75, 0xfd]),
        (0x100c, &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3]),
        (0x1010, &[0x31, 0xc0, 0xc3]),
    ];
    for &(addr, bytes) in blocks {
        state.mem.write_bytes(addr, bytes);
        state
            .blocks
            .insert(addr, decode_block(32, addr, bytes, None));
    }
    let expected_hash = coverage::hash("exe", &[0x1000, 0x1009, 0x100c, 0x1010]);
    let expected_map = format!(
        "# theseus coverage map 1\n\
         M exe 0x1000 {expected_hash:#x} 4 0x2000\n\
         B 0x1000 0x1000\n\
         B 0x1009 0x1000\n\
         B 0x100c 0x1000\n\
         B 0x1010 0x1000\n"
    );
    let sym = coverage::symbol(expected_hash);
    for mode in [Mode::Flags, Mode::Counts] {
        let (rust_ir, map_ir, ir_files) = generate_win(&state, mode, "dos-ir");
        let map_ir = map_ir.expect("flat DOS must write coverage.map");
        assert_eq!(map_ir, expected_map);
        let lowered = ir_files.get("lowered.txt").expect("lowered.txt");
        assert!(
            lowered.contains("1000 6 9"),
            "flat DOS 0x1000 expected 6 IR blocks, 9 instrs:\n{lowered}"
        );
        assert!(rust_ir.contains("cov_register();"));
        assert!(rust_ir.contains(&format!("#[unsafe(export_name = \"{sym}\")]")));
        assert!(rust_ir.contains("pub(crate) static mut COV: [u8; 4] = [0; 4];"));
        let ll = ir_files
            .iter()
            .find(|(k, _)| k.ends_with(".ll"))
            .expect("flat DOS .ll")
            .1;
        assert!(
            ll.contains(&format!("@{sym} = external global [0 x i8]")),
            "{ll}"
        );
        assert_eq!(ll.contains("tcir_cov_tick"), mode.is_counts());
        if mode.is_counts() {
            // 0x1000 has 3 instrs; 0x1009, 0x100c, 0x1010 each have 2 instrs.
            assert_eq!(ll.matches("call void @tcir_cov_tick(i64 3)").count(), 1);
            assert_eq!(ll.matches("call void @tcir_cov_tick(i64 2)").count(), 3);
        }
    }
}

#[test]
fn coverage_real_mode_dos_map_and_ir() {
    const SEG: u16 = 0x1000;
    const BASE: u32 = (SEG as u32) << 4;
    let blocks_bytes: &[(u16, &[u8])] = &[
        (0x0100, &[0x85, 0xc0, 0x74, 0x05]), // test ax, ax; jz 0x109  (2 instrs)
        (0x0104, &[0x40, 0xeb, 0x02]),       // inc ax; jmp 0x109      (2 instrs)
        (0x0109, &[0xc3]),                   // ret                    (1 instr)
    ];
    let mut state = State {
        module: Module::DOS(DOSModule {
            load_segment: SEG,
            psp_segment: SEG - 0x10,
            stack_segment: SEG + 0x100,
            stack_pointer: 0x0400,
            entry_point: 0x0100,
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
    let expected_hash = coverage::hash("exe", &[0x10100, 0x10104, 0x10109]);
    // image_base = segofs(psp_segment, 0) = segofs(0x0ff0, 0) = 0xff00.
    let expected_map = format!(
        "# theseus coverage map 1\n\
         M exe 0xff00 {expected_hash:#x} 3 0x0\n\
         B 0x10100 0x10100\n\
         B 0x10104 0x10100\n\
         B 0x10109 0x10100\n"
    );
    let sym = coverage::symbol(expected_hash);

    for mode in [Mode::Flags, Mode::Counts] {
        let dir = temp_dir("real-ir");
        let mut cg = CodeGen::new(&state, false, false, false);
        cg.set_coverage_mode(mode);
        cg.gen_file(dir.to_str().unwrap()).unwrap();
        let map = std::fs::read_to_string(dir.join("coverage.map"))
            .expect("real-mode IR must write coverage.map");
        assert_eq!(map, expected_map);
        assert!(cg.buf.contains("cov_register();"));
        assert!(
            cg.buf
                .contains(&format!("#[unsafe(export_name = \"{sym}\")]"))
        );
        assert!(
            cg.buf
                .contains("pub(crate) static mut COV: [u8; 3] = [0; 3];")
        );

        let lowered = std::fs::read_to_string(dir.join("ir/lowered.txt")).unwrap();
        assert!(
            lowered.contains("10100 3 5"),
            "real-mode 0x10100 expected 3 blocks, 5 instrs:\n{lowered}"
        );
        let ll = std::fs::read_dir(dir.join("ir"))
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().ends_with(".ll"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .expect("real-mode .ll");
        assert!(
            ll.contains(&format!("@{sym} = external global [0 x i8]")),
            "{ll}"
        );
        assert_eq!(ll.contains("tcir_cov_tick"), mode.is_counts());
        if mode.is_counts() {
            assert_eq!(ll.matches("call void @tcir_cov_tick(i64 2)").count(), 2);
            assert_eq!(ll.matches("call void @tcir_cov_tick(i64 1)").count(), 1);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn coverage_long_mode_map_and_ir() {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 64,
            image_base: 0x1000,
            image_size: 0x2000,
            entry_point: 0x1000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code64".into(), 0x1000, 0x2000);
    // 0x1000: test eax, eax; jz 0x1010   (2 instrs)
    // 0x1004: add eax, 1; ret            (2 instrs)
    // 0x1010: mov eax, 7; ret            (2 instrs)
    let blocks: &[(u32, &[u8])] = &[
        (0x1000, &[0x85, 0xc0, 0x74, 0x0c]),
        (0x1004, &[0x83, 0xc0, 0x01, 0xc3]),
        (0x1010, &[0xb8, 0x07, 0x00, 0x00, 0x00, 0xc3]),
    ];
    for &(addr, bytes) in blocks {
        state.mem.write_bytes(addr, bytes);
        state
            .blocks
            .insert(addr, decode_block(64, addr, bytes, None));
    }
    let expected_hash = coverage::hash("exe", &[0x1000, 0x1004, 0x1010]);
    let expected_map = format!(
        "# theseus coverage map 1\n\
         M exe 0x1000 {expected_hash:#x} 3 0x2000\n\
         B 0x1000 0x1000\n\
         B 0x1004 0x1000\n\
         B 0x1010 0x1000\n"
    );
    let sym = coverage::symbol(expected_hash);
    for mode in [Mode::Flags, Mode::Counts] {
        let (rust_ir, map_ir, ir_files) = generate_win(&state, mode, "long-ir");
        let map_ir = map_ir.expect("64-bit must write coverage.map");
        assert_eq!(map_ir, expected_map);
        let lowered = ir_files.get("lowered.txt").expect("64-bit lowered.txt");
        assert!(
            lowered.contains("1000 3 6"),
            "64-bit 0x1000 expected 3 blocks, 6 instrs:\n{lowered}"
        );
        assert!(rust_ir.contains("cov_register();"));
        assert!(rust_ir.contains(&format!("#[unsafe(export_name = \"{sym}\")]")));
        assert!(rust_ir.contains("pub(crate) static mut COV: [u8; 3] = [0; 3];"));
        let ll = ir_files
            .iter()
            .find(|(k, _)| k.ends_with(".ll"))
            .expect("64-bit .ll")
            .1;
        assert!(
            ll.contains(&format!("@{sym} = external global [0 x i8]")),
            "{ll}"
        );
        assert_eq!(ll.contains("tcir_cov_tick"), mode.is_counts());
        if mode.is_counts() {
            assert_eq!(ll.matches("call void @tcir_cov_tick(i64 2)").count(), 3);
        }
    }
}
