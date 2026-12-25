//! x86-TSO in the lowered IR (runtime/litmus/README.md): under TC_ATOMICS a load after mfence or
//! a locked operation reads guest memory. The front end's store-to-load forwarding must not
//! answer it with a store from before: another thread's store to the same address may be ordered
//! between that store and the fence, and x86 forbids the load to miss it. A load before the
//! fence doesn't stand for one after it either.

use crate::ir::{Op, Region, V};
use crate::{front, llvm, tests_ir::tc_blocks};

const EBX: u32 = 3;
const ESI: u32 = 4;

/// A fencing instruction: its text, its bytes, and whether an op is what it lowers to.
type Fence = (&'static str, &'static [u8], fn(&Op) -> bool);

const FENCES: &[Fence] = &[
    ("mfence", &[0x0f, 0xae, 0xf0], |o| matches!(o, Op::Fence)),
    ("xchg [esi], edx", &[0x87, 0x16], |o| {
        matches!(o, Op::Swap { .. })
    }),
    ("lock xchg [esi], edx", &[0xf0, 0x87, 0x16], |o| {
        matches!(o, Op::Swap { .. })
    }),
    ("lock add dword [esi], 0", &[0xf0, 0x83, 0x06, 0], |o| {
        matches!(o, Op::Locked { .. })
    }),
    (
        "lock or dword [esp], 0",
        &[0xf0, 0x83, 0x0c, 0x24, 0],
        |o| matches!(o, Op::Locked { .. }),
    ),
    ("lock inc dword [esi]", &[0xf0, 0xff, 0x06], |o| {
        matches!(o, Op::Locked { .. })
    }),
    ("lock xadd [esi], edx", &[0xf0, 0x0f, 0xc1, 0x16], |o| {
        matches!(o, Op::Locked { .. })
    }),
    ("lock cmpxchg [esi], edx", &[0xf0, 0x0f, 0xb1, 0x16], |o| {
        matches!(o, Op::CmpXchg { locked: true, .. })
    }),
    ("lock cmpxchg8b [esi]", &[0xf0, 0x0f, 0xc7, 0x0e], |o| {
        matches!(o, Op::CmpXchg8 { locked: true, .. })
    }),
];

fn lower(code: &[u8]) -> Region {
    let code = tc_blocks(&[(0x1000, code)]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        code.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs)
        .expect("formed")
        .with_cpuid(true)
        .with_atomics(true);
    let (r, st) = front::tcfn::lower(&f);
    crate::ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0);
    r
}

/// In the block that holds the `fence` op: [ebx]'s dword loads before it and after it.
fn loads_of_ebx(r: &Region, name: &str, fence: fn(&Op) -> bool) -> [usize; 2] {
    let mut blocks = r.blocks.iter().map(|b| &b.ops);
    let ops = blocks
        .find(|ops| ops.iter().any(fence))
        .unwrap_or_else(|| panic!("{name}: not lowered to its op"));
    let at = ops.iter().position(fence).unwrap();
    let ebx = |a: V| matches!(ops[a as usize], Op::Param(EBX));
    let loads = |part: &[Op]| {
        part.iter()
            .filter(|o| matches!(o, Op::Load { size: 4, addr, .. } if ebx(*addr)))
            .count()
    };
    [loads(&ops[..at]), loads(&ops[at..])]
}

/// mov dword [ebx], 1 / mov dword [ebx+4], 1 / F / mov eax, [ebx] / ret
#[test]
fn a_store_is_not_forwarded_past_a_fence() {
    for (name, bytes, fence) in FENCES {
        let mut code = vec![0xc7, 0x03, 1, 0, 0, 0, 0xc7, 0x43, 4, 1, 0, 0, 0];
        code.extend_from_slice(bytes);
        code.extend_from_slice(&[0x8b, 0x03, 0xc3]);
        let r = lower(&code);
        assert_eq!(
            loads_of_ebx(&r, name, *fence),
            [0, 1],
            "{name}: [ebx]'s loads before and after it"
        );
    }
}

/// mov ecx, [ebx] / F / mov eax, [ebx] / ret
#[test]
fn a_load_is_not_reused_past_a_fence() {
    for (name, bytes, fence) in FENCES {
        let mut code = vec![0x8b, 0x0b];
        code.extend_from_slice(bytes);
        code.extend_from_slice(&[0x8b, 0x03, 0xc3]);
        let r = lower(&code);
        assert_eq!(
            loads_of_ebx(&r, name, *fence),
            [1, 1],
            "{name}: [ebx]'s loads before and after it"
        );
    }
}

/// cpuid serialises too, but lowers to no op of its own and overwrites ebx, so [esi] and the whole
/// function: mov dword [esi], 1 / cpuid / mov eax, [esi] / ret, then with a load first instead.
#[test]
fn cpuid_ends_forwarding() {
    for (name, first, want) in [
        ("after a store", &[0xc7, 0x06, 1, 0, 0, 0][..], 1),
        ("after a load", &[0x8b, 0x3e], 2),
    ] {
        let code = [first, &[0x0f, 0xa2, 0x8b, 0x06, 0xc3]].concat();
        let r = lower(&code);
        let esi = |ops: &[Op], a: V| matches!(ops[a as usize], Op::Param(ESI));
        let loads: usize = r
            .blocks
            .iter()
            .map(|b| {
                b.ops
                    .iter()
                    .filter(|o| matches!(o, Op::Load { size: 4, addr, .. } if esi(&b.ops, *addr)))
                    .count()
            })
            .sum();
        assert_eq!(loads, want, "{name}: loads of [esi]");
    }
}

/// Issue #2848: on wasm32, RMW helpers (`@tcir_xchg`, `@tcir_locked`, `@tcir_cmpxchg`,
/// `@tcir_cmpxchg8b`) are bracketed by `fence seq_cst` in the Wasm LLVM IR (which lowers to
/// `atomic.fence` under `+atomics`) so LL/SC ARM64 Wasm engines preserve full `SeqCst` semantics
/// (closing `SB+xchgs` and `SB+lockadds`). Native (`plan.wasm == false`) emits no extra fences.
#[test]
fn wasm_rmw_helpers_emit_seq_cst_fences() {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};

    let cases: &[(&str, &[u8], &str)] = &[
        ("xchg [esi], edx", &[0x87, 0x16], "@tcir_xchg("),
        (
            "lock add dword [esi], 0",
            &[0xf0, 0x83, 0x06, 0],
            "@tcir_locked(",
        ),
        (
            "lock xadd [esi], edx",
            &[0xf0, 0x0f, 0xc1, 0x16],
            "@tcir_locked(",
        ),
        (
            "lock cmpxchg [esi], edx",
            &[0xf0, 0x0f, 0xb1, 0x16],
            "@tcir_cmpxchg(",
        ),
        (
            "lock cmpxchg8b [esi]",
            &[0xf0, 0x0f, 0xc7, 0x0e],
            "@tcir_cmpxchg8b(",
        ),
    ];

    for (name, bytes, helper) in cases {
        let mut code = vec![0xc7, 0x03, 1, 0, 0, 0]; // mov dword [ebx], 1
        code.extend_from_slice(bytes);
        code.extend_from_slice(&[0x8b, 0x03, 0xc3]); // mov eax, [ebx]; ret
        let r = lower(&code);
        let by_pc = HashMap::from([(r.pc, &r)]);

        // Native IR (`plan.wasm = false`): no extra `fence seq_cst` around the helper call.
        let native_plan = llvm::Indirect::default();
        let (native_ll, _) = llvm::module_tc_linked(&r, &by_pc, &|_| None, &native_plan);
        assert!(native_ll.contains(helper), "{name} native: {native_ll}");
        assert!(
            !native_ll.contains("fence seq_cst"),
            "{name} native should not emit extra wasm fences:\n{native_ll}"
        );

        // Wasm IR (`plan.wasm = true`): `fence seq_cst` immediately before and after the call.
        let mut wasm_plan = llvm::Indirect::default();
        wasm_plan.wasm = true;
        let (wasm_ll, _) = llvm::module_tc_linked(&r, &by_pc, &|_| None, &wasm_plan);
        let lines: Vec<&str> = wasm_ll.lines().map(str::trim).collect();
        let call_idx = lines
            .iter()
            .position(|l| l.contains("call ") && l.contains(helper))
            .unwrap_or_else(|| panic!("{name} wasm: missing call to {helper}:\n{wasm_ll}"));
        assert!(
            call_idx > 0 && lines[call_idx - 1] == "fence seq_cst",
            "{name} wasm: expected `fence seq_cst` before {helper}:\n{wasm_ll}"
        );
        assert!(
            call_idx + 1 < lines.len() && lines[call_idx + 1] == "fence seq_cst",
            "{name} wasm: expected `fence seq_cst` after {helper}:\n{wasm_ll}"
        );

        // When `llc` is available, verify lowering to wasm32 (+atomics) emits `atomic.fence`
        // before and after the helper call.
        if let Some(llc) = crate::tests_ir::tool("llc") {
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "theseus-wasm-rmw-fence-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let ll_path = dir.join("m.ll");
            let s_path = dir.join("m.s");
            std::fs::write(&ll_path, &wasm_ll).unwrap();
            let out = std::process::Command::new(&llc)
                .args([
                    "-mtriple=wasm32-unknown-unknown",
                    "-mattr=+atomics,+bulk-memory",
                    "-O2",
                    "-filetype=asm",
                    "-o",
                ])
                .arg(&s_path)
                .arg(&ll_path)
                .output()
                .expect("llc");
            assert!(
                out.status.success(),
                "{name}: llc wasm32 failed: {}\n{wasm_ll}",
                String::from_utf8_lossy(&out.stderr)
            );
            let asm = std::fs::read_to_string(&s_path).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            let helper_sym = helper.trim_start_matches('@').trim_end_matches('(');
            let asm_lines: Vec<&str> = asm.lines().map(str::trim).collect();
            let asm_call = asm_lines
                .iter()
                .position(|l| l.starts_with("call") && l.contains(helper_sym))
                .unwrap_or_else(|| panic!("{name}: missing wasm call to {helper_sym}:\n{asm}"));
            assert!(
                asm_lines[..asm_call]
                    .iter()
                    .any(|l| l.contains("atomic.fence")),
                "{name}: missing `atomic.fence` before {helper_sym} in wasm asm:\n{asm}"
            );
            assert!(
                asm_lines[asm_call + 1..]
                    .iter()
                    .any(|l| l.contains("atomic.fence")),
                "{name}: missing `atomic.fence` after {helper_sym} in wasm asm:\n{asm}"
            );
        }
    }
}
