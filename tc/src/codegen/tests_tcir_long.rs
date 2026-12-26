//! tc's driver for the long pipeline (tcir_long.rs; ticket 2853): what it lowers, what it
//! doesn't and why, and the text and files it writes. What the lowered code
//! computes is the jit crate's tests_long_*.rs, against the processor.

use super::super::CodeGen;
use super::super::func::{self, Partition};
use super::*;
use crate::{Block, BlockType, Instr, Module, State, WindowsModule};

/// A 64-bit module with these blocks (address, code, the hint of its call instruction).
fn state(blocks: &[(u32, &[u8], Option<&str>)]) -> State {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 64,
            ..Default::default()
        }),
        ..Default::default()
    };
    for &(at, code, hint) in blocks {
        let instrs: Vec<Instr> =
            iced_x86::Decoder::with_ip(64, code, at as u64, iced_x86::DecoderOptions::NONE)
                .into_iter()
                .map(|iced| Instr {
                    ip: crate::IP::Flat(iced.ip32()),
                    hint: hint
                        .filter(|_| iced.mnemonic() == Mnemonic::Call)
                        .map(|h| h.to_string()),
                    iced,
                })
                .collect();
        state.blocks.insert(
            at,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
    }
    state
}

/// Every function (`TC_IR=all`).
fn everything() -> Long<'static> {
    Long::new(Box::new(|_, _| None))
}

/// The module's functions run through the driver: the run, and the text written.
fn run(state: &State, long: &mut Long) -> (Partition, String, Vec<(u32, bool)>) {
    let part = func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    long.prepare_flags(&part, &state.blocks);
    let mut cg = CodeGen::new(state, false, true, false);
    let mut took = Vec::new();
    for f in &part.funcs {
        took.push((f.entry, cg.try_ir_long(long, f, &part, &state.blocks)));
    }
    let text = cg.buf.clone();
    (part, text, took)
}

const MOV_RET: &[u8] = &[0xb8, 5, 0, 0, 0, 0xc3]; // mov eax, 5; ret

#[test]
fn the_convention_text() {
    let w = wrapper(0x1020, 0x1000, false);
    assert!(
        w.contains("fn t_1020(st: *mut u8, mem: *mut u8, entry: u32) -> u64;"),
        "{w}"
    );
    assert!(
        w.contains("pub fn f_1020(ctx: &mut Context, entry: u32) -> u32 {"),
        "{w}"
    );
    // Rust mode's depth check (func.rs gen_wrapper), and the whole function's entry.
    assert!(
        w.contains("if ctx.depth >= runtime::max_depth() { return entry; } ctx.depth += 1;"),
        "{w}"
    );
    assert!(
        w.contains("runtime::tcir::enter(ctx, entry, 0x1000, t_1020); ctx.depth -= 1; r"),
        "{w}"
    );
    let wf = wrapper(0x1020, 0x1000, true);
    assert!(
        wf.contains(
            "runtime::tcir::enter_with_flags(ctx, entry, 0x1000, t_1020); ctx.depth -= 1; r"
        ),
        "{wf}"
    );
    let c = c_entry(0x1040);
    assert!(
        c.contains("extern \"C-unwind\" fn tcc_1040(st: *mut u8, entry: u32) -> u32"),
        "{c}"
    );
    assert!(c.contains("runtime::tcir::shim(st, entry, f_1040)"), "{c}");
    let b = builtin_entry("tcb_x", "kernel32::Sleep_stdcall");
    assert!(
        b.contains("extern \"C-unwind\" fn tcb_x(st: *mut u8, next: u32) -> u32"),
        "{b}"
    );
    assert!(
        b.contains("runtime::tcir_long::builtin_shim(st, next, kernel32::Sleep_stdcall)"),
        "{b}"
    );
    let m = mode_check();
    let check = format!("runtime::ir_mode_check!({});", runtime::exit_kind::ABI);
    assert!(m.contains(&check), "{m}");
    assert!(
        m.contains("const _: () = assert!(runtime::tcir_long::ABI == 1);"),
        "{m}"
    );
    assert_eq!(
        builtin_symbol("kernel32::Sleep_stdcall"),
        "tcb_kernel32__Sleep_stdcall"
    );
}

#[test]
fn a_function_lowers_and_gets_its_wrapper() {
    let state = state(&[(0x1000, MOV_RET, None)]);
    let mut long = everything();
    let (_, text, took) = run(&state, &mut long);
    assert_eq!(took, [(0x1000, true)]);
    assert_eq!(long.lowered, [(0x1000, 1, 2)]);
    assert!(long.refused.is_empty() && long.gaps.is_empty());
    assert_eq!(text, wrapper(0x1000, 0x1000, false) + "\n");
    let (ll, called) = llvm_long::module(&long.funcs, true);
    assert!(
        ll.contains("define i64 @t_1000(ptr %st, ptr %mem, i32 %entry)"),
        "{ll}"
    );
    assert!(called.is_empty());
}

#[test]
fn a_function_not_picked_is_an_error() {
    let state = state(&[(0x1000, MOV_RET, None)]);
    let mut long = Long::new(Box::new(|pc, _| {
        (pc == 0x1000).then_some("not selected (TC_IR)")
    }));
    let (_, text, took) = run(&state, &mut long);
    assert_eq!(took, [(0x1000, false)]);
    assert!(text.is_empty() && long.lowered.is_empty());
    let why: Vec<(u32, &str)> = long.refused.iter().map(|(f, r)| (*f, r.why)).collect();
    assert_eq!(why, [(0x1000, "not selected (TC_IR)")]);
}

/// A function TC_IR_SKIP lists is an error with the list as its reason, and so is each chunk of
/// a listed function that was split.
#[test]
fn a_function_in_the_skip_list_is_an_error_that_says_so() {
    let sel = tcir::Selection {
        all: false,
        list: HashSet::from([0x1000, 0x1010, 0x1020]),
        skip: HashSet::from([0x1000]),
    };
    let state = state(&[
        (0x1000, MOV_RET, None),
        (0x1010, MOV_RET, None),
        (0x1020, MOV_RET, None),
        (0x1030, MOV_RET, None),
    ]);
    let entries = [0x1010, 0x1020, 0x1030];
    let mut part = func::partition(&state.blocks, &state.jump_targets, 0x1000, &entries);
    part.split = HashMap::from([(0x1000, 0x1000), (0x1010, 0x1000)]);
    let mut long = Long::picked_by(&sel);
    let mut cg = CodeGen::new(&state, false, true, false);
    let took: Vec<(u32, bool)> = (part.funcs.iter())
        .map(|f| (f.entry, cg.try_ir_long(&mut long, f, &part, &state.blocks)))
        .collect();
    assert_eq!(
        took,
        [
            (0x1000, false),
            (0x1010, false),
            (0x1020, true),
            (0x1030, false)
        ]
    );
    let why: Vec<(u32, &str)> = long.refused.iter().map(|(f, r)| (*f, r.why)).collect();
    assert_eq!(
        why,
        [
            (0x1000, "excluded (TC_IR_SKIP)"),
            (0x1010, "excluded (TC_IR_SKIP)"),
            (0x1030, "not selected (TC_IR)")
        ]
    );
}

/// The total tools/verify_ir.py reads (`tc IR: wrote (\d+) IR files`).
#[test]
fn the_log_names_the_files_written() {
    let names = [
        "t_1000.ll",
        "t_1000.ll-x86_64",
        "t_1000.ll-aarch64",
        "t_1000.ll-wasm32",
        "t_1010.ll",
        "t_1010.ll-wasm32",
        "t_1020.ll",
    ];
    assert_eq!(
        tcir::wrote(&HashSet::from(names.map(String::from))),
        "tc IR: wrote 7 IR files (3 .ll, 1 .ll-x86_64, 1 .ll-aarch64, 2 .ll-wasm32)"
    );
}

/// rdtsc; ret, and nop; lock inc dword [rax]; rdtsc; ret.
fn two_refused() -> State {
    state(&[
        (0x1000, &[0x0f, 0x31, 0xc3], None),
        (0x1010, &[0x90, 0xf0, 0xff, 0x00, 0x0f, 0x31, 0xc3], None),
    ])
}

#[test]
fn a_refused_function_is_noted_with_every_reason() {
    let state = two_refused();
    let mut long = everything();
    let part = func::partition(&state.blocks, &state.jump_targets, 0x1000, &[0x1010]);
    let mut cg = CodeGen::new(&state, false, true, false);
    for f in &part.funcs {
        assert!(!cg.try_ir_long(&mut long, f, &part, &state.blocks));
    }
    assert!(cg.buf.is_empty(), "{}", cg.buf);
    assert!(long.lowered.is_empty() && long.funcs.is_empty());
    // Every instruction that isn't lowered, not the first of its function only.
    let mut refused: Vec<(u32, &'static str, Option<(u32, Mnemonic)>)> = long
        .refused
        .iter()
        .map(|(f, r)| (*f, r.why, r.at))
        .collect();
    refused.sort_by_key(|r| (r.0, r.2.map(|a| a.0)));
    assert_eq!(
        refused,
        [
            (0x1000, "no test", Some((0x1000, Mnemonic::Rdtsc))),
            (0x1010, "lock prefix", Some((0x1011, Mnemonic::Inc))),
            (0x1010, "no test", Some((0x1014, Mnemonic::Rdtsc))),
        ]
    );
    // With the instruction's text.
    let text = |at: u32| {
        let r = long
            .refused
            .iter()
            .find(|(_, r)| r.at.map(|a| a.0) == Some(at));
        r.unwrap().1.text.to_lowercase()
    };
    assert!(text(0x1011).contains("inc") && text(0x1011).contains("[rax]"));
    assert!(text(0x1014).starts_with("rdtsc"));
    let (lowered, unlowered, gaps) = reports(&long);
    assert_eq!(lowered.lines().count(), 1);
    assert_eq!(gaps.lines().count(), 1);
    let lines: Vec<&str> = unlowered.lines().skip(1).collect();
    assert_eq!(
        lines,
        [
            "1000 no test 1000 Rdtsc",
            "1010 lock prefix 1011 Inc",
            "1010 no test 1014 Rdtsc"
        ],
        "{unlowered}"
    );
    let s = summary(&long);
    assert!(
        s.contains(
            "0 of 2 functions lowered (0 of them with a gap exit); not lowered 2 (3 places):"
        ),
        "{s}"
    );
    assert!(
        s.contains("\"no test Rdtsc\": 2") && s.contains("\"lock prefix Inc\": 1"),
        "{s}"
    );
}

/// There is no 64-bit interpreter, so what isn't lowered is tc's error, which names every such
/// instruction with its address and function, and the functions TC_IR doesn't pick.
#[test]
fn tc_fails_with_the_whole_list_of_what_is_not_lowered() {
    let dir = std::env::temp_dir().join(format!("tc-ir-long-strict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let two = two_refused();
    // 0x1000 is not picked (TC_IR), 0x1010 has two instructions that don't lower.
    let mut long = Long::new(Box::new(|pc, _| {
        (pc == 0x1000).then_some("not selected (TC_IR)")
    }));
    let part = func::partition(&two.blocks, &two.jump_targets, 0x1000, &[0x1010]);
    let mut cg = CodeGen::new(&two, false, true, false);
    for f in &part.funcs {
        assert!(!cg.try_ir_long(&mut long, f, &part, &two.blocks));
    }
    let e = cg
        .finish_ir_long(dir.to_str().unwrap(), long, &part, &two.blocks)
        .unwrap_err()
        .to_string();
    let lines: Vec<String> = e.lines().map(|l| l.to_lowercase()).collect();
    assert_eq!(lines.len(), 4, "{e}");
    assert!(lines[0].contains("3 places in 2 functions"), "{e}");
    assert!(lines[0].contains("no 64-bit interpreter"), "{e}");
    assert_eq!(lines[1], "  function 1000: not selected (tc_ir)", "{e}");
    assert!(
        lines[2].starts_with("  function 1010: 1011 ")
            && lines[2].contains("inc")
            && lines[2].ends_with(": lock prefix"),
        "{e}"
    );
    assert!(
        lines[3].starts_with("  function 1010: 1014 rdtsc") && lines[3].ends_with(": no test"),
        "{e}"
    );
    // The list is in the file too; nothing else is written.
    let files: Vec<String> = std::fs::read_dir(dir.join("ir"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(files, ["unlowered.txt"]);
    let _ = std::fs::remove_dir_all(&dir);

    // Everything lowered: no error.
    let state = state(&[(0x1000, MOV_RET, None)]);
    let mut long = everything();
    let (_, _, took) = run(&state, &mut long);
    assert_eq!(took, [(0x1000, true)]);
    assert!(long.refused.is_empty());
}

#[test]
fn calls_name_the_callee_s_c_entry_or_the_builtin() {
    // 0x1000: call 0x1010 / 0x1005: call [rip+0] (an import, hinted) / 0x100b: ret;
    // 0x1010: mov eax, 5; ret.
    let state = state(&[
        (0x1000, &[0xe8, 0x0b, 0, 0, 0], None),
        (
            0x1005,
            &[0xff, 0x15, 0, 0, 0, 0, 0xc3],
            Some("kernel32::Sleep_stdcall"),
        ),
        (0x1010, MOV_RET, None),
    ]);
    let mut long = everything();
    let (_, text, took) = run(&state, &mut long);
    assert!(took.iter().all(|t| t.1), "{took:?} {:?}", long.refused);
    assert_eq!(took.len(), 2);
    assert!(
        text.contains("pub fn f_1000(") && text.contains("pub fn f_1010("),
        "{text}"
    );
    let caller = long.funcs.iter().find(|f| f.entry == 0x1000).unwrap();
    let callees: Vec<&Callee> = caller
        .blocks
        .iter()
        .filter_map(|b| match &b.term {
            ir_long::Term::Call { callee, .. } => Some(callee),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            callees[..],
            [
                Callee::Func {
                    owner: 0x1010,
                    pc: 0x1010
                },
                Callee::Builtin(s)
            ] if s == "tcb_kernel32__Sleep_stdcall"
        ),
        "{callees:?}"
    );
    assert_eq!(
        long.builtins.borrow().get("tcb_kernel32__Sleep_stdcall"),
        Some(&"kernel32::Sleep_stdcall".to_string())
    );
}

#[test]
fn a_trap_instruction_is_listed_as_a_gap_exit() {
    // mov eax, 5; hlt; ret — hlt stays a gap exit.
    let state = state(&[(0x1000, &[0xb8, 5, 0, 0, 0, 0xf4, 0xc3], None)]);
    let mut long = everything();
    let (_, _, took) = run(&state, &mut long);
    assert_eq!(took, [(0x1000, true)]);
    assert_eq!(long.gaps, [(0x1000, 0x1005, Mnemonic::Hlt)]);
    let (_, _, gaps) = reports(&long);
    assert_eq!(gaps.lines().nth(1), Some("1000 1005 Hlt"));
    let s = summary(&long);
    assert!(
        s.contains("1 of 1 functions lowered (1 of them with a gap exit)"),
        "{s}"
    );
}

/// Issue 3123: int3, int1 and ud2 lower to Term::Trap raising native Windows exceptions
/// (0x80000003, 0x80000004, 0xc000001d) at their address rather than gap exits.
#[test]
fn int3_int1_and_ud2_lower_to_trap_exceptions() {
    let cases: &[(&[u8], u32, u32)] = &[
        (&[0xb8, 5, 0, 0, 0, 0xcc], 0x8000_0003, 0x1005), // int3
        (&[0xb8, 5, 0, 0, 0, 0xf1], 0x8000_0004, 0x1005), // int1
        (&[0xb8, 5, 0, 0, 0, 0x0f, 0x0b], 0xc000_001d, 0x1005), // ud2
    ];
    for &(code, want_code, want_at) in cases {
        let state = state(&[(0x1000, code, None)]);
        let mut long = everything();
        let (_, _, took) = run(&state, &mut long);
        assert_eq!(took, [(0x1000, true)], "{want_code:#x}");
        assert!(long.gaps.is_empty(), "{want_code:#x}: {:?}", long.gaps);
        assert_eq!(
            long.funcs[0].blocks[0].term,
            ir_long::Term::Trap {
                code: want_code,
                at: want_at,
            }
        );
        let (ll, _) = llvm_long::module(&long.funcs, true);
        assert!(
            ll.contains(&format!(
                "@tcir_long_trap(ptr %st, i32 {want_code}, i32 {want_at})"
            )),
            "{ll}"
        );
    }
}

/// Issue 3159: a direct callee that reads entry flags (`stc; call f` with `f: sbb eax, eax;
/// ret`) enters with `enter_with_flags` instead of zeroing the caller's flags; a flag read
/// after a pointer or Windows call, or at entry of a pointer-called function, fails tc.
#[test]
fn cross_call_flags_keep_direct_callees_and_refuse_undefined_reads() {
    let dir = std::env::temp_dir().join(format!("tc-ir-long-flags-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out = dir.to_str().unwrap();

    // Direct call: 0x1000: stc; call 0x1010 / 0x1006: ret; 0x1010: sbb eax, eax; ret.
    let direct = state(&[
        (0x1000, &[0xf9, 0xe8, 0x0a, 0, 0, 0], None),
        (0x1006, &[0xc3], None),
        (0x1010, &[0x19, 0xc0, 0xc3], None),
    ]);
    let mut long = everything();
    let (part, text, took) = run(&direct, &mut long);
    assert!(took.iter().all(|t| t.1), "{:?}", long.refused);
    assert!(
        text.contains("runtime::tcir::enter(ctx, entry, 0x1000, t_1000)"),
        "caller does not read entry flags: {text}"
    );
    assert!(
        text.contains("runtime::tcir::enter_with_flags(ctx, entry, 0x1010, t_1010)"),
        "callee reads CF at entry: {text}"
    );
    let mut cg = CodeGen::new(&direct, false, true, false);
    cg.finish_ir_long(out, long, &part, &direct.blocks).unwrap();

    // Indirect call followed by sbb eax, eax: refused with an error naming the call.
    let indirect = state(&[
        (0x1000, &[0xff, 0xd0], None),       // call rax
        (0x1002, &[0x19, 0xc0, 0xc3], None), // sbb eax, eax; ret
    ]);
    let mut long = everything();
    let (part, _, took) = run(&indirect, &mut long);
    assert!(took.iter().all(|t| t.1), "{:?}", long.refused);
    let mut cg = CodeGen::new(&indirect, false, true, false);
    let err = cg
        .finish_ir_long(out, long, &part, &indirect.blocks)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("function 0x1000") && err.contains("CF") && err.contains("0x1000"),
        "{err}"
    );

    // Windows import call followed by sbb eax, eax: refused with an error naming the call.
    let win_call = state(&[(
        0x1000,
        &[0xff, 0x15, 0, 0, 0, 0, 0x19, 0xc0, 0xc3],
        Some("kernel32::Sleep_stdcall"),
    )]);
    let mut long = everything();
    let (part, _, took) = run(&win_call, &mut long);
    assert!(took.iter().all(|t| t.1), "{:?}", long.refused);
    let mut cg = CodeGen::new(&win_call, false, true, false);
    let err = cg
        .finish_ir_long(out, long, &part, &win_call.blocks)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("function 0x1000") && err.contains("CF") && err.contains("0x1000"),
        "{err}"
    );

    // Pointer-called (address-taken) function reading CF at entry when the module has an
    // unresolved pointer call: warns instead of refusing (P6).
    let mut ptr_entry = state(&[
        (0x1000, &[0xff, 0xd0], None), // call rax
        (0x1002, &[0xc3], None),       // ret
        (0x1010, &[0x19, 0xc0, 0xc3], None),
    ]);
    ptr_entry.taken.push(0x1010);
    let part = func::partition(
        &ptr_entry.blocks,
        &ptr_entry.jump_targets,
        0x1000,
        &[0x1010],
    );
    let mut long = everything();
    long.prepare_flags(&part, &ptr_entry.blocks);
    let mut cg = CodeGen::new(&ptr_entry, false, true, false);
    for f in &part.funcs {
        assert!(cg.try_ir_long(&mut long, f, &part, &ptr_entry.blocks));
    }
    let warnings = cg
        .finish_ir_long(out, long, &part, &ptr_entry.blocks)
        .unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("function 0x1010") && w.contains("CF are read at entry")),
        "{warnings:?}"
    );

    // Cold branch target placed directly after a noreturn indirect call (as GCC emits for
    // `ri.Error(ERR_FATAL, ...)` in ioquake3's renderer): `cmp eax, 4; jle 0x1007; call rax;
    // 0x1007: je 0x100a; xor eax, eax; ret; 0x100a: mov eax, 1; ret` warns instead of failing.
    let noreturn_cold = state(&[
        (0x1000, &[0x83, 0xf8, 0x04, 0x7e, 0x02], None), // cmp eax, 4; jle 0x1007
        (0x1005, &[0xff, 0xd0], None),                   // call rax (noreturn)
        (0x1007, &[0x74, 0x03], None),                   // je 0x100c
        (0x1009, &[0x31, 0xc0, 0xc3], None),             // xor eax, eax; ret
        (0x100c, &[0xb8, 1, 0, 0, 0, 0xc3], None),       // mov eax, 1; ret
    ]);
    let mut long = everything();
    let (part, _, took) = run(&noreturn_cold, &mut long);
    assert!(took.iter().all(|t| t.1), "{:?}", long.refused);
    let mut cg = CodeGen::new(&noreturn_cold, false, true, false);
    let warnings = cg
        .finish_ir_long(out, long, &part, &noreturn_cold.blocks)
        .unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("function 0x1000") && w.contains("ZF") && w.contains("0x1005")),
        "{warnings:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_chunk_enters_as_the_whole_function_and_leaves_for_its_siblings() {
    use std::collections::{BTreeMap, BTreeSet, HashMap};
    // 0x1000: jmp 0x1010 (the other chunk's block); 0x1010: mov eax, 5; ret.
    let state = state(&[(0x1000, &[0xeb, 0x0e], None), (0x1010, MOV_RET, None)]);
    let func = |e: u32| func::Func {
        entry: e,
        blocks: BTreeSet::from([e]),
    };
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: vec![func(0x1000), func(0x1010)],
        owner: BTreeMap::from([(0x1000, 0x1000), (0x1010, 0x1010)]),
        emitted_blocks: 2,
        split: HashMap::from([(0x1000, 0x1000), (0x1010, 0x1000)]),
    };
    let mut long = everything();
    let mut cg = CodeGen::new(&state, false, true, false);
    for f in &part.funcs {
        assert!(cg.try_ir_long(&mut long, f, &part, &state.blocks));
    }
    assert!(
        cg.buf
            .contains("runtime::tcir::enter(ctx, entry, 0x1000, t_1010)"),
        "{}",
        cg.buf
    );
    let first = &long.funcs[0];
    assert_eq!(first.siblings, [0x1010]);
    assert!(
        matches!(
            first.blocks[0].term,
            ir_long::Term::Jump(ir_long::To::Out(crate::ir::EXIT_RET, 0x1010))
        ),
        "{:?}",
        first.blocks[0].term
    );
}

#[test]
fn the_files_and_entries_written_at_the_end() {
    let dir = std::env::temp_dir().join(format!("tc-ir-long-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ir")).unwrap();
    std::fs::write(dir.join("ir/t_9999.ll"), "stale").unwrap();
    let out = dir.to_str().unwrap();
    let state = state(&[
        (0x1000, &[0xe8, 0x0b, 0, 0, 0], None),
        (
            0x1005,
            &[0xff, 0x15, 0, 0, 0, 0, 0xc3],
            Some("kernel32::Sleep_stdcall"),
        ),
        (0x1010, MOV_RET, None),
    ]);
    let mut long = everything();
    let part = func::partition(&state.blocks, &state.jump_targets, 0x1000, &[]);
    let mut cg = CodeGen::new(&state, false, true, false);
    for f in &part.funcs {
        assert!(cg.try_ir_long(&mut long, f, &part, &state.blocks));
    }
    cg.buf.clear();
    cg.finish_ir_long(out, long, &part, &state.blocks).unwrap();
    let text = cg.buf.clone();
    assert!(text.contains(&mode_check()), "{text}");
    assert!(text.contains(&c_entry(0x1010)), "{text}");
    assert!(!text.contains("tcc_1000"), "nothing calls it: {text}");
    assert!(
        text.contains(&builtin_entry(
            "tcb_kernel32__Sleep_stdcall",
            "kernel32::Sleep_stdcall"
        )),
        "{text}"
    );
    let mut files: Vec<String> = std::fs::read_dir(dir.join("ir"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "gap_exits.txt",
            "lowered.txt",
            "t_1000.ll",
            "t_1010.ll",
            "unlowered.txt"
        ]
    );
    let ll = std::fs::read_to_string(dir.join("ir/t_1000.ll")).unwrap();
    assert!(
        ll.contains("@tcc_1010(") && ll.contains("@tcb_kernel32__Sleep_stdcall("),
        "{ll}"
    );
    let lowered = std::fs::read_to_string(dir.join("ir/lowered.txt")).unwrap();
    assert_eq!(
        lowered.lines().skip(1).collect::<Vec<_>>(),
        ["1000 3 3", "1010 1 2"]
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("build.rs")).unwrap(),
        BUILD_RS
    );

    // Nothing lowered: an earlier run's files go (tcir.rs clear_ir), and nothing is written.
    let mut cg = CodeGen::new(&state, false, true, false);
    cg.finish_ir_long(out, everything(), &part, &state.blocks)
        .unwrap();
    assert!(cg.buf.is_empty(), "{}", cg.buf);
    assert!(!dir.join("ir").exists() && !dir.join("build.rs").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A loop on one block that only reads (Rust mode's `runtime::spin_wait()` self-loop,
/// func.rs gen_func_block_code) starts with the spin check, every time round; other blocks
/// have none.
#[test]
fn a_spin_wait_loop_gets_rust_mode_s_spin_check() {
    let state = state(&[
        (0x1000, &[0x31, 0xc0], None),                   // xor eax, eax
        (0x1002, &[0x83, 0x3e, 0x00, 0x75, 0xfb], None), // cmp dword ptr [rsi], 0; jne 0x1002
        (0x1007, &[0xc3], None),                         // ret
    ]);
    let mut long = everything();
    let (_, _, took) = run(&state, &mut long);
    assert_eq!(took, [(0x1000, true)], "{:?}", long.refused);
    let spins: Vec<(u32, bool)> = long.funcs[0]
        .blocks
        .iter()
        .filter_map(|b| {
            b.ops.iter().find_map(|op| match op {
                ir_long::Op::Spin(every) => Some((b.label.pc, *every)),
                _ => None,
            })
        })
        .collect();
    assert_eq!(spins, [(0x1002, true)]);
    let (ll, _) = llvm_long::module(&long.funcs, true);
    assert!(ll.contains("call void @tcir_spin()"), "{ll}");
}

/// `runtime::loop_barrier()`'s counterpart heads the blocks Rust mode starts with it
/// (tests_tcir_barrier.rs, for 64-bit code), before anything else.
#[test]
fn a_loop_another_thread_ends_gets_rust_mode_s_barrier() {
    let state = state(&[
        // 0x1000: cmp dword ptr [rip+0xbf0f9], 0 (0xC0000); je 0x1000
        (
            0x1000,
            &[0x83, 0x3d, 0xf9, 0xef, 0x0b, 0x00, 0x00, 0x74, 0xf7],
            None,
        ),
        // A counted loop that stores through a pointer has none:
        // mov [rsi], ecx; add rsi, 4; dec ecx; jne 0x1009
        (
            0x1009,
            &[0x89, 0x0e, 0x48, 0x83, 0xc6, 0x04, 0xff, 0xc9, 0x75, 0xf6],
            None,
        ),
        (0x1013, &[0xc3], None),
    ]);
    for on in [true, false] {
        super::super::LOOP_BARRIER_TEST.set(Some(on));
        let mut long = everything();
        let (part, _, took) = run(&state, &mut long);
        let f = &part.funcs[0];
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.gen_function(f, &part, &state.blocks, &HashMap::new());
        let rust = cg.buf.matches("runtime::loop_barrier();").count();
        super::super::LOOP_BARRIER_TEST.set(None);
        assert_eq!(took, [(0x1000, true)], "{:?}", long.refused);
        let at: Vec<(u32, usize)> = long.funcs[0]
            .blocks
            .iter()
            .flat_map(|b| {
                let ops = b.ops.iter().enumerate();
                ops.filter(|(_, op)| matches!(op, ir_long::Op::Barrier))
                    .map(|(k, _)| (b.label.pc, k))
            })
            .collect();
        let want: &[(u32, usize)] = if on { &[(0x1000, 0)] } else { &[] };
        assert_eq!(at, want, "barriers {on}");
        assert_eq!(rust, want.len(), "barriers {on}");
        let (ll, _) = llvm_long::module(&long.funcs, true);
        assert_eq!(ll.contains("call void @tcir_safepoint()"), on, "{ll}");
    }
}
