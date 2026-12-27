//! The IR files of a program whose entry function makes an indirect call itself. Its x86-64
//! module is the first one, so it carries the definitions the program has once, `@tr_via` and
//! `@tr_via_iat` among them, which the call would otherwise only declare (jit
//! tests_first_module.rs). Every file has to load, whatever it is for: LLVM refuses a module
//! that declares and defines one function.

use super::tests_refused::tool;
use super::{CodeGen, IatBuiltin};
use crate::{Block, BlockType, IP, Instr, Module, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::process::Command;

/// `mov ebx, [0x2004]; call ebx`: the target is known at run time only.
const REGISTER: &[u8] = &[0x8b, 0x1d, 0x04, 0x20, 0, 0, 0xff, 0xd3];
/// `call [0x2000]`, a slot of the import table.
const IMPORT: &[u8] = &[0xff, 0x15, 0x00, 0x20, 0, 0];

/// Translates a program of two functions, 0x1000 with `calls` and a `ret`, and 0x1100 `ret`, and
/// returns the text of its first x86-64 module. Fails when LLVM refuses any file.
fn translated(name: &str, calls: &[&[u8]], layout: bool) -> String {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x2000);
    // A block ends after each call.
    let mut funcs = Vec::new();
    let mut owner = BTreeMap::new();
    for (entry, parts) in [
        (0x1000, [calls, &[&[0xc3]]].concat()),
        (0x1100, vec![&[0xc3][..]]),
    ] {
        let (mut pc, mut blocks) = (entry, BTreeSet::new());
        for bytes in parts {
            state.mem.write_bytes(pc, bytes);
            let insns = iced_x86::Decoder::with_ip(32, bytes, pc.into(), 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: IP::Flat(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            let block = Block {
                name: None,
                ty: BlockType::Instrs(insns),
            };
            state.blocks.insert(pc, block);
            blocks.insert(pc);
            owner.insert(pc, entry);
            pc += bytes.len() as u32;
        }
        funcs.push(super::func::Func { entry, blocks });
    }
    let part = super::func::Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: owner.len(),
        owner,
        funcs,
        split: HashMap::new(),
    };
    let dir = std::env::temp_dir().join(format!("tc-first-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut cg = CodeGen::new(&state, false, true, false);
    let slot = match layout {
        true => IatBuiltin::Layout(3),
        false => IatBuiltin::Local("kernel32::GetTickCount".into()),
    };
    cg.iat_builtins.insert(0x2000, (0x7000_0048, slot));
    let mut ir = super::tcir::Ir::default();
    for f in &part.funcs {
        let r = cg.try_ir(f, &part, &state.blocks).unwrap();
        cg.ir_lowered.insert(f.entry);
        cg.gen_ir_wrapper(f, &part, crate::llvm::tc_return_leaf(&r));
        ir.lowered.push((f.entry, r.blocks.len(), 1));
        ir.regions.push(r);
    }
    cg.finish_ir(dir.to_str().unwrap(), &ir, &part, None)
        .unwrap();

    let first = std::fs::read_to_string(dir.join("ir/t_1000.ll-x86_64")).unwrap();
    let mut files = Vec::new();
    for file in std::fs::read_dir(dir.join("ir")).unwrap() {
        let path = file.unwrap().path();
        if path.to_str().unwrap().contains(".ll") {
            files.push(path);
        }
    }
    // Two functions, each with .ll, .ll-x86_64, .ll-aarch64 and .ll-wasm32.
    assert_eq!(files.len(), 8, "{files:?}");
    if let Some(opt) = tool("opt") {
        for path in files {
            let args = ["-passes=verify", "-disable-output"];
            let out = Command::new(&opt).args(args).arg(&path).output().unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{name}: {said}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    first
}

#[test]
fn an_entry_function_may_call_through_a_register_and_the_import_table() {
    for (name, calls, layout) in [
        ("none", &[][..], false),
        ("register", &[REGISTER], false),
        ("import", &[IMPORT], false),
        ("import-layout", &[IMPORT], true),
        ("both", &[REGISTER, IMPORT], false),
    ] {
        let first = translated(name, calls, layout);
        let count = |what: &str| first.matches(what).count();
        let import = calls.contains(&IMPORT);
        // Defined once, not declared, and really called there.
        assert_eq!(count("$tr_via = comdat any"), 1, "{first}");
        assert_eq!(
            count("$tr_via_iat = comdat any"),
            import as usize,
            "{first}"
        );
        for line in first.lines().filter(|l| l.starts_with("declare ")) {
            assert!(!line.contains("@tr_via"), "{name}: {line}");
        }
        for (stub, called) in [("@tr_via(", !calls.is_empty()), ("@tr_via_iat(", import)] {
            // Its definition, and the calls.
            assert_eq!(count(stub) > 1, called, "{name}: {stub}\n{first}");
        }
    }
}
