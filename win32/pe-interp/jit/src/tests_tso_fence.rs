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

/// H74: WebAssembly `i32.atomic.rmw.*` instructions are already sequentially consistent under the
/// Wasm Threads spec, so Wasm IR (`plan.wasm = true`) emits no redundant `fence seq_cst` brackets
/// around RMW helper calls (`@tcir_xchg`, `@tcir_locked`, `@tcir_cmpxchg`, `@tcir_cmpxchg8b`).
#[test]
fn wasm_rmw_helpers_omit_redundant_seq_cst_fences() {
    use std::collections::HashMap;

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

        for (label, wasm) in [("native", false), ("wasm", true)] {
            let mut plan = llvm::Indirect::default();
            plan.wasm = wasm;
            let (ll, _) = llvm::module_tc_linked(&r, &by_pc, &|_| None, &plan);
            assert!(ll.contains(helper), "{name} {label}: {ll}");
            assert!(
                !ll.contains("fence seq_cst"),
                "{name} {label} should not emit redundant fence seq_cst around RMW helper:\n{ll}"
            );
        }
    }
}
