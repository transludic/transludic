//! `TC_HOOK` in IR mode (32-bit and 64-bit).

use super::CodeGen;
use super::func::with_hooked_for_test;
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule};
use std::collections::HashMap;

fn make_state(bits: u32, code: &[(u32, &[u8])]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits,
            entry_point: code[0].0,
            code_memory: 0x1000..0x3000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    let mut entries = Vec::new();
    for &(addr, bytes) in code {
        state.mem.write_bytes(addr, bytes);
        entries.push(EntryPoint::Single(IP::Flat(addr)));
    }
    state.gather(Gather {
        entry_points: entries,
        ..Default::default()
    });
    state
}

#[test]
fn hooked_32bit_lowers_to_ir() {
    // 0x1000: call 0x1020; add eax, 1; ret
    // 0x1020: mov eax, 42; ret
    let caller: &[u8] = &[0xe8, 0x1b, 0x00, 0x00, 0x00, 0x83, 0xc0, 0x01, 0xc3];
    let callee: &[u8] = &[0xb8, 42, 0, 0, 0, 0xc3];
    let state = make_state(32, &[(0x1000, caller), (0x1020, callee)]);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f_caller = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let f_callee = part.funcs.iter().find(|f| f.entry == 0x1020).unwrap();

    with_hooked_for_test(&[0x1000], || {
        let cg = CodeGen::new(&state, false, false, false);
        let r_caller = cg
            .try_ir(f_caller, &part, &state.blocks)
            .expect("hooked 32-bit function must lower to IR");
        let r_callee = cg
            .try_ir(f_callee, &part, &state.blocks)
            .expect("unhooked callee must lower to IR");
        assert!(r_caller.hooked);
        assert!(!r_callee.hooked);

        let regions = vec![r_caller, r_callee];
        let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let resolve = |pc: u32| part.owner.get(&pc).map(|o| format!("tcc_{o:x}"));
        let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&crate::calls::X86_64);

        // Portable and x86-64 register-body IR for the hooked function call tcir_entry_hook.
        let (portable, native) =
            crate::llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
        let native = native.expect("x86-64 body");
        assert!(
            portable.contains("@tcir_entry_hook("),
            "portable IR missing entry hook:\n{portable}"
        );
        assert!(
            portable.contains("declare i64 @tcir_entry_hook(ptr, i32)"),
            "portable IR missing declaration:\n{portable}"
        );
        assert!(
            native.contains("@tcir_entry_hook("),
            "x86-64 IR missing entry hook:\n{native}"
        );
        // Middle-entry body (@tm_1000) must NOT invoke tcir_entry_hook.
        if let Some(pos) = native.find("@tm_1000(") {
            let end = native[pos..].find("\n}").map_or(native.len(), |i| pos + i);
            let tm_body = &native[pos..end];
            assert!(
                !tm_body.contains("@tcir_entry_hook("),
                "mid-entry body must not call entry hook:\n{tm_body}"
            );
        }

        // aarch64 and wasm32 register bodies also emit the entry hook.
        let arm64_row = crate::calls::Row::of("aarch64").expect("aarch64 row");
        let arm64 = crate::llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, arm64_row);
        assert!(arm64.contains("@tcir_entry_hook("), "{arm64}");
        let wasm = crate::llvm::module_tc_body(
            &regions[0],
            &by_pc,
            &resolve,
            &plan,
            &crate::calls::WASM32,
        );
        assert!(wasm.contains("@tcir_entry_hook("), "{wasm}");
        assert!(
            wasm.contains("%at_start = icmp eq i32 %pc_in, 4096"),
            "{wasm}"
        );

        // Non-hooked function emits zero mention of tcir_entry_hook.
        let (callee_p, callee_n) =
            crate::llvm::module_tc_linked(&regions[1], &by_pc, &resolve, &plan);
        assert!(!callee_p.contains("tcir_entry_hook"), "{callee_p}");
        assert!(!callee_n.unwrap().contains("tcir_entry_hook"));
    });
}

#[test]
fn hooked_64bit_lowers_to_ir() {
    // 0x1000: mov eax, 42; ret
    // 0x1020: mov eax, 7; ret
    let state = make_state(
        64,
        &[
            (0x1000, &[0xb8, 42, 0, 0, 0, 0xc3]),
            (0x1020, &[0xb8, 7, 0, 0, 0, 0xc3]),
        ],
    );
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f0 = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let f1 = part.funcs.iter().find(|f| f.entry == 0x1020).unwrap();

    with_hooked_for_test(&[0x1000], || {
        let mut cg = CodeGen::new(&state, false, false, false);
        let mut long = super::tcir_long::Long::all();
        assert!(
            cg.try_ir_long(&mut long, f0, &part, &state.blocks),
            "hooked 64-bit function must lower to IR, refused: {:?}",
            long.refused_reasons()
        );
        assert!(cg.try_ir_long(&mut long, f1, &part, &state.blocks));
        assert_eq!(long.funcs().len(), 2);
        assert!(long.funcs()[0].hooked);
        assert!(!long.funcs()[1].hooked);

        let (ll_hooked, _) = crate::llvm_long::module(&long.funcs()[0..1], true);
        let (ll_plain, _) = crate::llvm_long::module(&long.funcs()[1..2], true);
        assert!(ll_hooked.contains("@tcir_entry_hook("), "{ll_hooked}");
        assert!(
            ll_hooked.contains("declare i64 @tcir_entry_hook(ptr, i32)"),
            "{ll_hooked}"
        );
        assert!(!ll_plain.contains("tcir_entry_hook"), "{ll_plain}");
    });
}

#[test]
fn unhooked_ir_is_byte_for_byte_unchanged() {
    let code = &[
        (0x1000, &[0xb8, 10, 0, 0, 0, 0x83, 0xc0, 0x05, 0xc3][..]),
        (0x1020, &[0xb8, 20, 0, 0, 0, 0xc3][..]),
    ];
    let state = make_state(32, code);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f0 = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let f1 = part.funcs.iter().find(|f| f.entry == 0x1020).unwrap();

    let emit = |hooked: &[u32]| {
        with_hooked_for_test(hooked, || {
            let cg = CodeGen::new(&state, false, false, false);
            let r0 = cg.try_ir(f0, &part, &state.blocks).unwrap();
            let r1 = cg.try_ir(f1, &part, &state.blocks).unwrap();
            let regions = vec![r0, r1];
            let by_pc: HashMap<u32, &crate::ir::Region> =
                regions.iter().map(|r| (r.pc, r)).collect();
            let resolve = |pc: u32| part.owner.get(&pc).map(|o| format!("tcc_{o:x}"));
            let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
            plan.registers = Some(&crate::calls::X86_64);
            let (p, n) = crate::llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
            let w = crate::llvm::module_tc_body(
                &regions[0],
                &by_pc,
                &resolve,
                &plan,
                &crate::calls::WASM32,
            );
            (p, n.unwrap(), w)
        })
    };

    let baseline = emit(&[]);
    let with_other_hooked = emit(&[0x1020]);
    assert_eq!(baseline, with_other_hooked);
    assert!(!baseline.0.contains("tcir_entry_hook"));
    assert!(!baseline.1.contains("tcir_entry_hook"));
    assert!(!baseline.2.contains("tcir_entry_hook"));
}

#[test]
fn hooked_leaf_is_never_inlined() {
    // 0x1000: call 0x1020; call 0x1020; ret  (calls a tiny leaf twice, which would inline!)
    // 0x1020: add eax, 1; ret
    let caller: &[u8] = &[
        0xe8, 0x1b, 0x00, 0x00, 0x00, 0xe8, 0x16, 0x00, 0x00, 0x00, 0xc3,
    ];
    let leaf: &[u8] = &[0x83, 0xc0, 0x01, 0xc3];
    let state = make_state(32, &[(0x1000, caller), (0x1020, leaf)]);
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f_caller = part.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let f_leaf = part.funcs.iter().find(|f| f.entry == 0x1020).unwrap();

    // Control: when not hooked, the tiny leaf IS eligible as a return leaf and inlined.
    let unhooked_inline = with_hooked_for_test(&[], || {
        let cg = CodeGen::new(&state, false, false, false);
        let r_caller = cg.try_ir(f_caller, &part, &state.blocks).unwrap();
        let r_leaf = cg.try_ir(f_leaf, &part, &state.blocks).unwrap();
        assert!(crate::llvm::tc_return_leaf(&r_leaf));
        let regions = vec![r_caller, r_leaf];
        let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let resolve = |pc: u32| part.owner.get(&pc).map(|o| format!("tcc_{o:x}"));
        let plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
        let (p, _) = crate::llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
        p.contains("define internal i64 @t_1020(")
    });
    assert!(unhooked_inline, "control must inline unhooked leaf");

    // Hooked: NOT a return leaf, NOT inlined, NOT normal_ret/closed, caller calls @tcc_1020 / @tr_1020.
    with_hooked_for_test(&[0x1020], || {
        let cg = CodeGen::new(&state, false, false, false);
        let r_caller = cg.try_ir(f_caller, &part, &state.blocks).unwrap();
        let r_leaf = cg.try_ir(f_leaf, &part, &state.blocks).unwrap();
        assert!(!crate::llvm::tc_return_leaf(&r_leaf));
        let regions = vec![r_caller, r_leaf];
        let normal = crate::llvm::prove_normal_returns(regions.iter());
        assert!(!normal.contains(&0x1020));
        let closed = crate::llvm::prove_closed_callees(
            regions.iter(),
            &normal,
            &Default::default(),
            None,
            &crate::calls::X86_64,
            &|_| true,
        );
        assert!(!closed.contains(&0x1020));

        let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let resolve = |pc: u32| part.owner.get(&pc).map(|o| format!("tcc_{o:x}"));
        let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&crate::calls::X86_64);
        let (p, n) = crate::llvm::module_tc_linked(&regions[0], &by_pc, &resolve, &plan);
        let n = n.unwrap();
        assert!(
            !p.contains("define internal i64 @t_1020("),
            "hooked leaf was inlined in portable IR:\n{p}"
        );
        assert!(
            p.contains("call i64 @t_1020("),
            "portable caller must call external @t_1020:\n{p}"
        );
        assert!(
            n.contains("@tr_1020("),
            "register-body caller must call @tr_1020:\n{n}"
        );
    });
}

/// H226 + X4: when IR mode refuses a `TC_HOOK` function (even without `--strict-ir`), `gen_blocks`
/// must write `ir/unlowered.txt` first and fail with a build error naming the hooked function and
/// refusal reason instead of silently routing it to `runtime::interp_api::refused` where the entry
/// hook would never run.
#[test]
fn hooked_and_refused_function_is_build_error() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    // 0x1000: mov eax, 1; ret
    // 0x1020: arpl ax, ax; ret (unsupported by IR mode)
    let state = make_state(
        32,
        &[
            (0x1000, &[0xb8, 1, 0, 0, 0, 0xc3]),
            (0x1020, &[0x63, 0xc0, 0xc3]),
        ],
    );
    let dir = std::env::temp_dir().join(format!("tc-hook-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    // Seed a stale ir/unlowered.txt to verify write_lists overwrites it before stopping.
    std::fs::create_dir_all(dir.join("ir")).unwrap();
    std::fs::write(dir.join("ir/unlowered.txt"), "stale\n").unwrap();

    with_hooked_for_test(&[0x1020], || {
        let mut cg = CodeGen::new(&state, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("refused TC_HOOK function must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("1020") && err.contains("Arpl"),
            "unexpected error: {err}"
        );
    });
    let unlowered = std::fs::read_to_string(dir.join("ir/unlowered.txt"))
        .expect("ir/unlowered.txt must be written before stopping on refused hook");
    assert!(
        !unlowered.contains("stale") && unlowered.contains("1020") && unlowered.contains("Arpl"),
        "ir/unlowered.txt must list the refused hooked function: {unlowered}"
    );

    // Also cover H216 unpaired fincstp refusal with `ir_steps` active during gather (86dc7f142).
    let mut state_fincstp = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x1000,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        ir_steps: Some(super::Steps::default()),
        ..Default::default()
    };
    state_fincstp.mem.reserve("code".into(), 0x1000, 0x200);
    state_fincstp.mem.write_bytes(0x1000, &[0x40, 0xc3]);
    state_fincstp.mem.write_bytes(
        0x1100,
        &[0xdd, 0xc0, 0xdd, 0xc1, 0xd9, 0xf7, 0xd9, 0xf7, 0xc3],
    );
    state_fincstp.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(0x1000)),
            EntryPoint::Single(IP::Flat(0x1100)),
        ],
        ..Default::default()
    });
    std::fs::write(dir.join("ir/unlowered.txt"), "stale\n").unwrap();
    with_hooked_for_test(&[0x1100], || {
        let mut cg = CodeGen::new(&state_fincstp, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("refused TC_HOOK fincstp function must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("1100") && err.contains("unpaired fincstp"),
            "unexpected error: {err}"
        );
    });
    let unlowered = std::fs::read_to_string(dir.join("ir/unlowered.txt"))
        .expect("ir/unlowered.txt must be written before stopping on fincstp refused hook");
    assert!(
        !unlowered.contains("stale")
            && unlowered.contains("1100")
            && unlowered.contains("unpaired fincstp"),
        "ir/unlowered.txt must list the refused hooked fincstp function: {unlowered}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// X3: malformed `TC_HOOK` addresses must be a hard error rather than silently dropped.
#[test]
fn malformed_tc_hook_is_error() {
    let state = make_state(32, &[(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3])]);
    let dir = std::env::temp_dir().join(format!("tc-hook-malformed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();

    for bad in [
        "0x1000,nothex",
        "nothex",
        "0x1000,",
        ",0x1000",
        "0x100000000",
    ] {
        super::func::with_hook_env_for_test(bad, || {
            let mut cg = CodeGen::new(&state, false, true, false);
            let err = cg
                .gen_blocks(dir.to_str().unwrap())
                .expect_err(&format!("malformed TC_HOOK={bad:?} must stop tc"))
                .to_string();
            assert!(err.contains("TC_HOOK"), "{bad:?}: {err}");
        });
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// X3 + N2: any `TC_HOOK` address that does not match a function entry (typo, mid-function offset,
/// or out-of-range in a multi-module layout) stops `tc` aloud naming it; in a multi-module layout
/// an address belonging to another module is left for that module's run; in 64-bit mode, IR lists
/// are updated before stopping (N2).
#[test]
fn unmatched_tc_hook_stops_tc_named() {
    let state = make_state(
        32,
        &[
            (0x1000, &[0xb8, 1, 0, 0, 0, 0x83, 0xc0, 0x01, 0xc3]),
            (0x1020, &[0xb8, 2, 0, 0, 0, 0xc3]),
        ],
    );
    let dir = std::env::temp_dir().join(format!("tc-hook-unmatched-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();

    // Typo address outside all functions and mid-function address 0x1005 both fail aloud.
    with_hooked_for_test(&[0x1000, 0xdead_beef, 0x1005], || {
        let mut cg = CodeGen::new(&state, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("unmatched TC_HOOK address must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("0xdeadbeef") && err.contains("0x1005"),
            "unexpected error: {err}"
        );
        assert!(
            !err.contains("0x1000"),
            "matched entry must not be named as unmatched: {err}"
        );
    });

    // 64-bit module also stops aloud on an unmatched TC_HOOK address, writing fresh IR reports
    // first so any stale ir/unlowered.txt is overwritten (N2).
    let state64 = make_state(64, &[(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3])]);
    std::fs::create_dir_all(dir.join("ir")).unwrap();
    std::fs::write(dir.join("ir/unlowered.txt"), "stale64\n").unwrap();
    with_hooked_for_test(&[0x2000], || {
        let mut cg = CodeGen::new(&state64, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("unmatched 64-bit TC_HOOK address must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("0x2000"),
            "unexpected error: {err}"
        );
    });
    let unl64 = std::fs::read_to_string(dir.join("ir/unlowered.txt"))
        .expect("64-bit ir/unlowered.txt must be written before stopping on unmatched hook");
    assert!(
        !unl64.contains("stale64") && unl64.contains("(not lowered)"),
        "64-bit ir/unlowered.txt must be refreshed: {unl64}"
    );
    let low64 = std::fs::read_to_string(dir.join("ir/lowered.txt"))
        .expect("64-bit ir/lowered.txt must be written before stopping on unmatched hook");
    assert!(
        low64.contains("1000 "),
        "64-bit ir/lowered.txt must list lowered functions: {low64}"
    );

    // Multi-module layout: a hook in another module (0x2000_0010) is ignored by this module's run,
    // while a hook outside every module (0x9999_0000) still stops tc.
    let mut layout_state = make_state(32, &[(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3])]);
    if let Module::Windows(m) = &mut layout_state.module {
        m.image_base = 0x1000;
        m.image_size = 0x2000;
    }
    let layout = crate::layout::Layout {
        modules: vec![
            crate::layout::LayoutModule {
                file: "app.exe".into(),
                win_path: "C:\\app.exe".into(),
                stem: "app".into(),
                base: 0x1000,
                size: 0x2000,
                exports: Default::default(),
                ordinals: Default::default(),
                imports: Vec::new(),
                smc: false,
            },
            crate::layout::LayoutModule {
                file: "other.dll".into(),
                win_path: "C:\\other.dll".into(),
                stem: "other".into(),
                base: 0x2000_0000,
                size: 0x10000,
                exports: Default::default(),
                ordinals: Default::default(),
                imports: Vec::new(),
                smc: false,
            },
        ],
        bits: 32,
        builtins: Default::default(),
        layer: Default::default(),
    };
    layout_state.layout = Some((layout, 0));
    with_hooked_for_test(&[0x1000, 0x2000_0010], || {
        let mut cg = CodeGen::new(&layout_state, false, true, false);
        cg.gen_blocks(dir.to_str().unwrap())
            .expect("hook belonging to another layout module must not fail this module");
    });
    with_hooked_for_test(&[0x1000, 0x9999_0000], || {
        let mut cg = CodeGen::new(&layout_state, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("hook outside all layout modules must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("0x99990000"),
            "unexpected error: {err}"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// N1: a `TC_HOOK` targeting a secondary chunk of a split function (a block in the middle of the
/// original function) is not a function entry and must stop `tc` aloud, while hooking the primary
/// entry of the split function succeeds.
#[test]
fn hook_on_split_function_secondary_chunk_is_rejected() {
    // Build a chain of MAX_FUNC_BLOCKS + 10 conditional branches (510 blocks total) so
    // `partition` splits the function at 0x1000 into chunks.
    const COUNT: usize = super::func::MAX_FUNC_BLOCKS + 10;
    const STRIDE: u32 = 8;
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x1000 + (COUNT as u32 + 2) * STRIDE,
            ..Default::default()
        }),
        ..Default::default()
    };
    state
        .mem
        .reserve("code".into(), 0x1000, (COUNT as u32 + 2) * STRIDE);
    for i in 0..COUNT {
        let pc = 0x1000 + (i as u32) * STRIDE;
        let bytes: Vec<u8> = if i + 1 < COUNT {
            // inc eax; je next; jmp next (3-byte block -> next block at pc + STRIDE)
            let next = pc + STRIDE;
            let rel = next.wrapping_sub(pc + 3) as i8 as u8;
            vec![0x40, 0x74, rel, 0xeb, rel.wrapping_sub(2)]
        } else {
            vec![0xc3]
        };
        state.mem.write_bytes(pc, &bytes);
    }
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(0x1000))],
        ..Default::default()
    });
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let second_chunk = *part
        .split
        .iter()
        .find(|&(&chunk, &orig)| orig == 0x1000 && chunk != orig)
        .expect("510-block function must split into multiple chunks")
        .0;

    let dir = std::env::temp_dir().join(format!("tc-hook-split-chunk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();

    // Primary entry is accepted by check_unmatched_hooks; secondary chunk is rejected both
    // directly and end-to-end through gen_blocks.
    let cg = CodeGen::new(&state, false, true, false);
    cg.check_unmatched_hooks(&[0x1000], &part)
        .expect("primary entry of split function must be accepted");

    with_hooked_for_test(&[second_chunk], || {
        let mut cg = CodeGen::new(&state, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("TC_HOOK on secondary split chunk must stop tc")
            .to_string();
        let needle = format!("{second_chunk:#x}");
        assert!(
            err.contains("TC_HOOK") && err.contains(&needle),
            "unexpected error for secondary chunk {needle}: {err}"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// X3: real-mode DOS has no hook dispatch, so any non-empty `TC_HOOK` stops `tc` aloud.
#[test]
fn real_mode_tc_hook_stops_tc() {
    use crate::{Block, BlockType, DOSModule, Instr};
    use runtime::SegOfs;

    let seg = 0x1000u16;
    let base = (seg as u32) << 4;
    let mut state = State {
        module: Module::DOS(DOSModule {
            load_segment: seg,
            psp_segment: seg - 0x10,
            stack_segment: seg + 0x100,
            stack_pointer: 0x0400,
            entry_point: 0x100,
            code_memory: base..base + 0x1000,
            is_com: false,
        }),
        ..Default::default()
    };
    state.mem.reserve("real".into(), base, 0x1000);
    let bytes: &[u8] = &[0x40, 0xc3]; // inc ax; ret
    let lin = SegOfs::new(seg, 0x100).abs();
    state.mem.write_bytes(lin, bytes);
    let instrs: Vec<Instr> =
        iced_x86::Decoder::with_ip(16, bytes, 0x100, iced_x86::DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: IP::Seg(SegOfs::new(seg, iced.ip16())),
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

    let dir = std::env::temp_dir().join(format!("tc-hook-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    with_hooked_for_test(&[lin], || {
        let mut cg = CodeGen::new(&state, false, false, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("TC_HOOK in real-mode DOS must stop tc")
            .to_string();
        assert!(
            err.contains("TC_HOOK") && err.contains("real-mode") && err.contains("0x10100"),
            "unexpected error: {err}"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// X2: stale `<out>/cold.funcs` (and `cold_NN.rs`) is always deleted in normal mode.
#[test]
fn stale_cold_funcs_is_removed_in_normal_mode() {
    let state = make_state(32, &[(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3])]);
    let dir = std::env::temp_dir().join(format!("tc-cold-funcs-normal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src/generated")).unwrap();
    std::fs::write(dir.join("cold.funcs"), "1000\n").unwrap();
    std::fs::write(dir.join("src/generated/cold_00.rs"), "// stale\n").unwrap();

    let mut cg = CodeGen::new(&state, false, true, false);
    cg.gen_file(dir.to_str().unwrap()).expect("gen_file");
    assert!(
        !dir.join("cold.funcs").exists(),
        "stale cold.funcs must be deleted"
    );
    assert!(
        !dir.join("src/generated/cold_00.rs").exists(),
        "stale cold_00.rs must be deleted"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// N8 + N2 addendum: refused and unmatched `TC_HOOK` addresses are reported in a single stop,
/// and a refused 64-bit function refreshes `ir/lowered.txt` (not only `ir/unlowered.txt`) before
/// stopping so stale lists never stay on disk.
#[test]
fn refused_and_unmatched_hooks_combined_and_long_refusal_refreshes_lowered() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tc-hook-n8-n2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();

    // N8: both a refused hooked function (0x1020: arpl) and an unmatched address (0xdead_beef)
    // must be named in one build error.
    let state32 = make_state(
        32,
        &[
            (0x1000, &[0xb8, 1, 0, 0, 0, 0xc3]),
            (0x1020, &[0x63, 0xc0, 0xc3]),
        ],
    );
    with_hooked_for_test(&[0x1020, 0xdead_beef], || {
        let mut cg = CodeGen::new(&state32, false, true, false);
        let err = cg
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("refused + unmatched TC_HOOK must stop tc")
            .to_string();
        assert!(
            err.contains("1020") && err.contains("Arpl") && err.contains("0xdeadbeef"),
            "N8: single error must report both refused and unmatched hooks: {err}"
        );
    });

    // N2 addendum + H324: 64-bit module with one lowered (0x1000), one refused (0x1020: iret),
    // and an unmatched TC_HOOK (0xdead_beef) must overwrite stale ir/lowered.txt and report
    // BOTH the refused function and the unmatched hook in a single stop.
    let state64 = make_state(
        64,
        &[(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3]), (0x1020, &[0xcf])],
    );
    std::fs::create_dir_all(dir.join("ir")).unwrap();
    std::fs::write(dir.join("ir/lowered.txt"), "stale_lowered64\n").unwrap();
    std::fs::write(dir.join("ir/unlowered.txt"), "stale_unlowered64\n").unwrap();
    with_hooked_for_test(&[0xdead_beef], || {
        let mut cg64 = CodeGen::new(&state64, false, true, false);
        let err = cg64
            .gen_blocks(dir.to_str().unwrap())
            .expect_err("64-bit refused function + unmatched TC_HOOK must stop tc")
            .to_string();
        assert!(
            err.contains("1020") && err.contains("0xdeadbeef"),
            "H324: single 64-bit error must report both refused function and unmatched hook: {err}"
        );
    });
    let low64 = std::fs::read_to_string(dir.join("ir/lowered.txt"))
        .expect("64-bit ir/lowered.txt must be refreshed on refusal");
    assert!(
        !low64.contains("stale_lowered64") && low64.contains("1000 "),
        "N2 addendum: stale ir/lowered.txt must be overwritten: {low64}"
    );
    let unl64 = std::fs::read_to_string(dir.join("ir/unlowered.txt"))
        .expect("64-bit ir/unlowered.txt must be refreshed on refusal");
    assert!(
        !unl64.contains("stale_unlowered64") && unl64.contains("1020"),
        "ir/unlowered.txt must list refused 64-bit function: {unl64}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
