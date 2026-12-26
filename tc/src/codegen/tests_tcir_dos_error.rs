//! What IR mode doesn't lower in a DOS module is an error naming every place (tcir_dos.rs;
//! deusex-web issue 2852).

use std::collections::{BTreeSet, HashMap};

use super::CodeGen;
use super::func::{Func, Partition};
use super::tcir_dos::Refused;
use crate::{Module, State, WindowsModule};

/// Two functions with three instructions no DOS module's IR takes (the second function's block
/// goes on after one of them), and one that is lowered: all three are listed, by function and
/// address, each with its text; nothing of the third function is.
#[test]
fn every_place_is_listed() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let code: [(u32, &[u8]); 4] = [
        // verr ax; ret
        (0x1000, &[0x0f, 0x00, 0xe0, 0xc3]),
        // inc eax; verw bx; je +0
        (0x1100, &[0x40, 0x0f, 0x00, 0xeb, 0x74, 0x00]),
        // a 16-bit ret
        (0x1106, &[0x66, 0xc3]),
        (0x1200, &[0xc3]),
    ];
    let blocks = super::tests::blocks32(&code);
    let func = |entry: u32, b: &[u32]| Func {
        entry,
        blocks: b.iter().copied().collect::<BTreeSet<_>>(),
    };
    let funcs = vec![
        func(0x1000, &[0x1000]),
        func(0x1100, &[0x1100, 0x1106]),
        func(0x1200, &[0x1200]),
    ];
    let owner = funcs
        .iter()
        .flat_map(|f| f.blocks.iter().map(|&b| (b, f.entry)))
        .collect();
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs,
        owner,
        emitted_blocks: 4,
        split: Default::default(),
    };
    let cg = CodeGen::new(&state, false, false, false);
    let mut refused = Refused::default();
    assert_eq!(refused.error(), None);
    let no_steps = std::collections::HashSet::new();
    for f in &part.funcs {
        if let Err(why) = cg.try_ir(f, &part, &blocks) {
            refused.add(f, &blocks, why, true, &no_steps);
        }
    }
    let e = refused.error().expect("an error");
    let places: Vec<&str> = e.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        places,
        [
            "verr ax at 1000 in function 1000: unsupported",
            "verw bx at 1101 in function 1100: unsupported",
            "retw at 1106 in function 1100: control flow",
        ],
        "{e}"
    );
    // A whole function's reason has no instruction.
    refused.add(&part.funcs[2], &blocks, ("verify", None), true, &no_steps);
    let e = refused.error().unwrap();
    assert!(e.ends_with("\n  verify: functions 1200"), "{e}");
    // Stepped instructions are not listed as refusal errors when a function is refused for
    // another instruction (tcir_dos.rs:46 nit).
    let mut refused_stepped = Refused::default();
    let stepped = std::collections::HashSet::from([0x1101]);
    refused_stepped.add(
        &part.funcs[1],
        &blocks,
        ("control flow", Some((0x1106, iced_x86::Mnemonic::Ret))),
        true,
        &stepped,
    );
    let e = refused_stepped.error().unwrap();
    assert!(e.contains("retw at 1106"), "{e}");
    assert!(
        !e.contains("verw bx at 1101"),
        "stepped instruction must not be named as refusal error: {e}"
    );
}

/// F1 (R4 / R14): when IR mode refuses a function (e.g. `step inside a block`, which cannot be
/// handled by a single-instruction step), 32-bit Windows and flat DOS both emit an interpreter
/// fallback wrapper (`runtime::interp_api::refused`) instead of a Rust body when `strict_ir` is
/// false, and fail translation naming the refused function when `strict_ir` is true.
#[test]
fn refused_function_falls_back_to_interpreter_and_strict_ir_fails() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let sel = super::tcir::Selection {
        all: true,
        list: Default::default(),
        skip: Default::default(),
    };

    for flat_dos in [false, true] {
        // Two functions:
        // - 0x1000: lowered IR function (`inc eax; ret`)
        // - 0x1100: refused with `"step inside a block"` (`verr ax; ret` in a single unsplit
        //   block while `ir_steps` is active — mimics a whole-function refusal that a single
        //   step cannot handle).
        let code: [(u32, &[u8]); 2] =
            [(0x1000, &[0x40, 0xc3]), (0x1100, &[0x0f, 0x00, 0xe0, 0xc3])];

        // 1. Default (`strict_ir = false`): succeeds, no Rust body for 0x1100, routes to
        //    `runtime::interp_api::refused`.
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                flat_dos,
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
        state.blocks = super::tests::blocks32(&code);
        let dir = std::env::temp_dir().join(format!(
            "tc-ir-f1-fallback-{}-{}",
            std::process::id(),
            flat_dos as u8
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.ir_select = Some(&sel);
        cg.gen_blocks(dir.to_str().unwrap())
            .unwrap_or_else(|e| panic!("flat_dos={flat_dos} non-strict must succeed: {e}"));
        let gen_rs = &cg.buf;
        assert!(
            gen_rs.contains(
                "pub fn f_1100(ctx: &mut Context, entry: u32) -> u32 { runtime::interp_api::refused(ctx, entry) }"
            ),
            "flat_dos={flat_dos}: refused function must emit interpreter fallback wrapper: {gen_rs}"
        );
        assert!(
            gen_rs.contains("runtime::interp_api::refused"),
            "flat_dos={flat_dos}: FUNCS must map refused blocks to runtime::interp_api::refused: {gen_rs}"
        );
        assert!(
            !gen_rs.contains("verr"),
            "flat_dos={flat_dos}: refused function must not emit Rust-mode code: {gen_rs}"
        );
        let unlowered = std::fs::read_to_string(dir.join("ir/unlowered.txt")).unwrap();
        assert!(
            unlowered.contains("1100 step inside a block 1100 Verr"),
            "flat_dos={flat_dos}: unlowered.txt must record refused function: {unlowered}"
        );
        std::fs::remove_dir_all(&dir).unwrap();

        // 2. Strict (`strict_ir = true`): fails translation naming function 1100 and reason.
        state.strict_ir = true;
        let dir_strict = std::env::temp_dir().join(format!(
            "tc-ir-f1-strict-{}-{}",
            std::process::id(),
            flat_dos as u8
        ));
        let _ = std::fs::remove_dir_all(&dir_strict);
        std::fs::create_dir_all(dir_strict.join("src")).unwrap();
        let mut cg_strict = CodeGen::new(&state, false, true, false);
        cg_strict.ir_select = Some(&sel);
        let err = cg_strict
            .gen_blocks(dir_strict.to_str().unwrap())
            .expect_err("strict_ir must fail on refused function");
        let msg = err.to_string();
        assert!(
            msg.contains("function 1100")
                && msg.contains("verr ax at 1100")
                && msg.contains("step inside a block"),
            "flat_dos={flat_dos}: strict error must name function, instruction, and reason: {msg}"
        );
        std::fs::remove_dir_all(&dir_strict).unwrap();
    }
}

/// H191: `--strict-ir` / `TC_IR_STRICT=1` must reject EVERY non-IR body and name every non-IR
/// function in the error: `TC_IR_SKIP`, cold `TC_KEEP_FUNCS`, `TC_IR` list omission,
/// whole-module kept-out-of-IR blockers (`--trace`, `TC_FOLD_LOW` on flat DOS), and `TC_HOOK`.
#[test]
fn strict_ir_rejects_every_non_ir_body() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let code: [(u32, &[u8]); 2] = [(0x1000, &[0x40, 0xc3]), (0x1100, &[0x48, 0xc3])];
    let make_state = |flat_dos: bool| {
        let mut state = State {
            module: Module::Windows(WindowsModule {
                bits: 32,
                flat_dos,
                image_base: 0x1000,
                entry_point: 0x1000,
                code_memory: 0x1000..0x2000,
                ..Default::default()
            }),
            strict_ir: true,
            ..Default::default()
        };
        state.mem.reserve("code".into(), 0x1000, 0x200);
        for (a, b) in &code {
            state.mem.write_bytes(*a, b);
        }
        state.blocks = super::tests::blocks32(&code);
        state
    };
    let tmp = |tag: &str| {
        let dir = std::env::temp_dir().join(format!("tc-h191-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir
    };

    // 1. TC_IR_SKIP: function 0x1100 skipped must fail and name 1100.
    let state = make_state(false);
    let sel_skip = super::tcir::Selection {
        all: true,
        list: Default::default(),
        skip: [0x1100].into_iter().collect(),
    };
    let dir = tmp("skip");
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.ir_select = Some(&sel_skip);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject TC_IR_SKIP")
        .to_string();
    assert!(
        msg.contains("TC_IR_SKIP") && msg.contains("1100"),
        "TC_IR_SKIP error must name 1100: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 2. Cold TC_KEEP_FUNCS: function 0x1100 marked cold must fail and name 1100.
    let sel_all = super::tcir::Selection {
        all: true,
        list: Default::default(),
        skip: Default::default(),
    };
    let dir = tmp("cold");
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.ir_select = Some(&sel_all);
    cg.cold.insert(0x1100);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject cold functions")
        .to_string();
    assert!(
        msg.contains("TC_KEEP_FUNCS") && msg.contains("1100"),
        "cold error must name 1100: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 3. TC_IR list omission: only 0x1000 selected -> 0x1100 is non-IR, must fail and name 1100.
    let sel_list = super::tcir::Selection {
        all: false,
        list: [0x1000].into_iter().collect(),
        skip: Default::default(),
    };
    let dir = tmp("list");
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.ir_select = Some(&sel_list);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject unselected functions")
        .to_string();
    assert!(
        msg.contains("1100") && msg.contains("not selected"),
        "list error must name 1100: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 4. Whole-module kept-out-of-IR blockers: `--trace` (Win32) and `TC_FOLD_LOW` (flat DOS)
    //    must both fail and name EVERY non-IR function (1000 and 1100).
    let dir = tmp("trace");
    let mut cg = CodeGen::new(&state, true, true, false);
    cg.ir_select = Some(&sel_all);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject --trace whole-module blocker")
        .to_string();
    assert!(
        msg.contains("--trace") && msg.contains("1000") && msg.contains("1100"),
        "--trace blocker error must name blocker and all functions: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dos_state = make_state(true);
    let dir = tmp("dos-fold");
    let mut cg = CodeGen::new(&dos_state, false, true, false);
    cg.ir_select = Some(&sel_all);
    cg.fold_low = true;
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject flat-DOS TC_FOLD_LOW whole-module blocker")
        .to_string();
    assert!(
        msg.contains("TC_FOLD_LOW") && msg.contains("1000") && msg.contains("1100"),
        "flat-DOS TC_FOLD_LOW blocker error must name blocker and all functions: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 5. No TC_IR selection (`ir_select = None`) and non-function block mode (`functions = false`)
    //    must both fail and name all non-IR functions/blocks.
    let dir = tmp("no-ir");
    let mut cg = CodeGen::new(&state, false, true, false);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject running without TC_IR")
        .to_string();
    assert!(
        msg.contains("TC_IR") && msg.contains("1000") && msg.contains("1100"),
        "missing TC_IR error must name all functions: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    let dir = tmp("block-mode");
    let mut cg = CodeGen::new(&state, false, false, false);
    let msg = cg
        .gen_blocks(dir.to_str().unwrap())
        .expect_err("strict_ir must reject block mode")
        .to_string();
    assert!(
        msg.contains("block mode") && msg.contains("1000") && msg.contains("1100"),
        "block mode error must name all blocks: {msg}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// H191 + F5: with `TC_HOOK` lowered in IR mode, `--strict-ir` succeeds with zero Rust bodies
/// and emits `@tcir_entry_hook` in the hooked function's IR module.
#[test]
fn strict_ir_accepts_ir_lowered_tc_hook() {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let code: [(u32, &[u8]); 2] = [(0x1000, &[0x40, 0xc3]), (0x1100, &[0x48, 0xc3])];
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: 0x1000,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        strict_ir: true,
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x200);
    for (a, b) in &code {
        state.mem.write_bytes(*a, b);
    }
    state.blocks = super::tests::blocks32(&code);
    let sel_all = super::tcir::Selection {
        all: true,
        list: Default::default(),
        skip: Default::default(),
    };
    let dir = std::env::temp_dir().join(format!("tc-h191-hook-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    super::func::with_hooked_for_test(&[0x1100], || {
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.ir_select = Some(&sel_all);
        cg.gen_blocks(dir.to_str().unwrap())
            .expect("strict_ir accepts F5 IR-lowered TC_HOOK with zero Rust bodies");
    });
    let ll = std::fs::read_to_string(dir.join("ir/t_1100.ll")).unwrap();
    assert!(
        ll.contains("@tcir_entry_hook("),
        "hooked function 1100 must lower to IR with @tcir_entry_hook: {ll}"
    );
    let unlowered = std::fs::read_to_string(dir.join("ir/unlowered.txt")).unwrap();
    assert!(
        unlowered
            .lines()
            .all(|l| l.is_empty() || l.starts_with('#')),
        "expected zero unlowered functions under strict_ir + TC_HOOK: {unlowered}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
