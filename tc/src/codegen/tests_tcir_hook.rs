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

/// H226: if IR mode refuses a `TC_HOOK` function for any reason, `gen_blocks` must fail with a
/// build error naming the function and refusal reason rather than routing it to
/// `runtime::interp_api::refused` (where `entry_hook` would never run).
#[test]
fn hooked_and_refused_function_is_build_error() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    // 0x1000: inc eax; ret (normal lowered function)
    // 0x1100: ffree st(0); ffree st(1); fincstp; fincstp; ret (refused by H216 even with steps)
    let code: [(u32, &[u8]); 2] = [
        (0x1000, &[0x40, 0xc3]),
        (
            0x1100,
            &[0xdd, 0xc0, 0xdd, 0xc1, 0xd9, 0xf7, 0xd9, 0xf7, 0xc3],
        ),
    ];
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x1000,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        ir_steps: Some(super::Steps::default()),
        strict_ir: false,
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x200);
    for (a, b) in &code {
        state.mem.write_bytes(*a, b);
    }
    state.gather(Gather {
        entry_points: vec![
            EntryPoint::Single(IP::Flat(0x1000)),
            EntryPoint::Single(IP::Flat(0x1100)),
        ],
        ..Default::default()
    });
    let sel_all = super::tcir::Selection {
        all: true,
        list: Default::default(),
        skip: Default::default(),
    };
    let dir = std::env::temp_dir().join(format!("tc-h226-hook-refused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let err = with_hooked_for_test(&[0x1100], || {
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.ir_select = Some(&sel_all);
        cg.gen_blocks(dir.to_str().unwrap())
            .expect_err("refused TC_HOOK function must fail the build")
    });
    let msg = format!("{err:#}");
    assert!(
        msg.contains("TC_HOOK") && msg.contains("1100") && msg.contains("unpaired fincstp"),
        "error must name the hooked function and refusal reason: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
