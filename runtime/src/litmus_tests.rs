//! x86-TSO on weak-memory hosts (issue 2460; runtime/litmus/README.md).
//!
//! runtime/litmus holds the x86 litmus suite (SB, MP, LB, IRIW, 2+2W, with and without mfence
//! and locked operations) lowered through each of our mappings of guest memory operations to
//! AArch64 and to C11. Two checks here:
//! - `litmus_mapping_matches_the_code`: each mapping row gen.py encodes is still what the code
//!   does (the text it cites is still there), so a changed lowering can't leave the litmus
//!   files checking an old one. Always runs.
//! - `litmus_suite_under_herd7`: runtime/litmus/run.sh through herd7: every verdict as in
//!   expected.tsv, and no outcome x86 forbids allowed on a target unless an issue tracks it.
//!   Skipped without herd7 ($HERD7 or PATH), unless HERD7 is set or THESEUS_REQUIRE_HERD7=1:
//!   then a missing herd7 fails (herd7_required).

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// (file under the workspace root, text it must contain, the mapping row it backs).
const ROWS: &[(&str, &str, &str)] = &[
    (
        "runtime/src/memory.rs",
        "unsafe { std::ptr::read_unaligned(p as *const T) }",
        "plain load: ldr / i32.load",
    ),
    (
        "runtime/src/memory.rs",
        "unsafe { std::ptr::write_unaligned(p as *mut T, val) }",
        "plain store: str / i32.store",
    ),
    (
        "runtime/src/memory.rs",
        "if cfg!(feature = \"tso-atomic\") {",
        "tso-atomic: plain load acquire",
    ),
    (
        "runtime/src/memory.rs",
        "4 => std::mem::transmute_copy(&(*(p as *const AtomicU32)).load(Acquire)),",
        "tso-atomic load: ldapr",
    ),
    (
        "runtime/src/memory.rs",
        "4 => (*(p as *const AtomicU32)).store(std::mem::transmute_copy(val), Release),",
        "tso-atomic store: stlr",
    ),
    (
        "runtime/src/memory.rs",
        "unsafe { (*(p as *const $a)).load(std::sync::atomic::Ordering::SeqCst) }",
        "atomic_load: ldar",
    ),
    (
        "runtime/src/memory.rs",
        "unsafe { (*(p as *const $a)).compare_exchange(old, new, SeqCst, SeqCst) }",
        "atomic_cas: casal",
    ),
    (
        "runtime/src/memory.rs",
        "unsafe { (*(p as *const $a)).swap(v, std::sync::atomic::Ordering::SeqCst) }",
        "atomic_swap: swpal",
    ),
    (
        "runtime/src/memory.rs",
        "unsafe { (*(p as *const $a)).fetch_add(v, std::sync::atomic::Ordering::SeqCst) }",
        "atomic_fetch_add: ldaddal",
    ),
    (
        "runtime/src/memory.rs",
        "Err(cur) => (want, put) = (cur, cur),",
        "atomic_cmpxchg: failed compare writes back",
    ),
    (
        "runtime/src/interp_isa.rs",
        "Mfence if crate::interrupt::atomic_locked() => {\n            host_fence(std::sync::atomic::Ordering::SeqCst)",
        "interp mfence: dmb ish",
    ),
    (
        "runtime/src/interp_isa.rs",
        "let mut old = load(ctx);",
        "interp locked op: atomic_load",
    ),
    (
        "runtime/src/interp_isa.rs",
        "let new = new.unwrap_or(old);",
        "interp locked op: CAS(old, new or old)",
    ),
    (
        "tc/src/codegen/misc.rs",
        "Mfence if self.atomics_on() => {\n                self.line(\"std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);\")",
        "tc mfence: dmb ish",
    ),
    (
        "tc/src/codegen/mod.rs",
        "let __t = ctx.memory.atomic_swap::<{t}>({addr}, {}); {} }}",
        "tc xchg: atomic_swap",
    ),
    (
        "tc/src/codegen/mod.rs",
        "let __old = ctx.memory.atomic_fetch_add::<{t}>({addr}, __s);",
        "tc lock xadd: atomic_fetch_add",
    ),
    (
        "tc/src/codegen/mod.rs",
        "let __old = ctx.memory.atomic_cmpxchg::<{t}>({addr}, __a, __s);",
        "tc lock cmpxchg: atomic_cmpxchg",
    ),
    (
        "tc/src/codegen/mod.rs",
        "let mut __old: {t} = ctx.memory.atomic_load::<{t}>(__a); loop {{",
        "tc other locked ops: atomic_load",
    ),
    (
        "tc/src/codegen/mod.rs",
        "match ctx.memory.atomic_cas::<{t}>(__a, __old, __new) {{ Ok(_) => break,",
        "tc other locked ops: CAS loop",
    ),
    // The JIT's refusals (front.rs jit_supported; tests_xchg_lock.rs checks what it answers):
    // these run in the interpreter's arms above.
    (
        "win32/pe-interp/jit/src/front.rs",
        "\n        && !i.has_lock_prefix()\n",
        "JIT: locked ops to the interpreter",
    ),
    (
        "win32/pe-interp/jit/src/front.rs",
        "\n        && !(i.mnemonic() == Mnemonic::Xchg\n            && (i.op0_kind() == OpKind::Memory || i.op1_kind() == OpKind::Memory))\n",
        "JIT: xchg with memory to the interpreter",
    ),
    (
        "win32/pe-interp/jit/src/front.rs",
        "\n                | Mnemonic::Mfence\n",
        "JIT: mfence to the interpreter",
    ),
    (
        "win32/pe-interp/jit/src/wasm.rs",
        "_ => I::I32Load(a),",
        "JIT plain load: i32.load",
    ),
    (
        "win32/pe-interp/jit/src/wasm.rs",
        "_ => I::I32Store(a),",
        "JIT plain store: i32.store",
    ),
    // tc's IR mode (jit front.rs and llvm.rs, runtime tcir.rs): the same mapping as Rust mode,
    // by calls to helpers that run the same primitives of memory.rs.
    (
        "win32/pe-interp/jit/src/front.rs",
        "self.mem.clear();\n                    self.emit(Op::Fence);",
        "tc IR mfence: a fence, with no store forwarded past it",
    ),
    (
        "win32/pe-interp/jit/src/llvm.rs",
        "Op::Fence => {\n                        let _ = writeln!(self.body, \"  fence seq_cst\");",
        "tc IR mfence: dmb ish",
    ),
    (
        "win32/pe-interp/jit/src/llvm.rs",
        "{me} = call i32 @tcir_xchg(ptr %st,",
        "tc IR xchg: tcir_xchg",
    ),
    (
        "runtime/src/tcir.rs",
        "_ => m.atomic_swap::<u32>(addr, val),",
        "tc IR xchg: atomic_swap",
    ),
    (
        "win32/pe-interp/jit/src/llvm.rs",
        "{me} = call i32 @tcir_cmpxchg(ptr %st,",
        "tc IR lock cmpxchg: tcir_cmpxchg",
    ),
    (
        "runtime/src/tcir.rs",
        "_ => m.atomic_cmpxchg::<u32>(addr, expect, new),",
        "tc IR lock cmpxchg: atomic_cmpxchg",
    ),
    (
        "win32/pe-interp/jit/src/llvm.rs",
        "{me}t = call i64 @tcir_cmpxchg8b(ptr %st,",
        "tc IR lock cmpxchg8b: tcir_cmpxchg8b",
    ),
    (
        "runtime/src/tcir.rs",
        ".atomic_cmpxchg::<u64>(addr, expect, new)",
        "tc IR lock cmpxchg8b: atomic_cmpxchg",
    ),
    (
        "win32/pe-interp/jit/src/llvm.rs",
        "{me} = call i32 @tcir_locked(ptr %st,",
        "tc IR other locked ops and lock xadd: tcir_locked",
    ),
    (
        "runtime/src/tcir.rs",
        "_ => locked_rmw::<u32>(m, addr, f),",
        "tc IR other locked ops: locked_rmw",
    ),
    (
        "runtime/src/tcir.rs",
        "let mut old = m.atomic_load::<T>(addr);",
        "tc IR other locked ops: atomic_load",
    ),
    (
        "runtime/src/memory.rs",
        "fn wasm_rmw_fence() {\n    #[cfg(target_arch = \"wasm32\")]\n    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);\n}",
        "wasm32 LL/SC RMW fence: atomic.fence (dmb ish) around atomic RMWs (#2848)",
    ),
    (
        "runtime/src/tcir.rs",
        "match m.atomic_cas::<T>(addr, old, f(old)) {\n            Ok(_) => return old,",
        "tc IR other locked ops: CAS loop",
    ),
];

#[test]
fn litmus_mapping_matches_the_code() {
    let mut gone = vec![];
    for (file, text, row) in ROWS {
        let src = std::fs::read_to_string(root().join(file)).unwrap_or_default();
        if !src.contains(text) {
            gone.push(format!("{file}: {row}: {text:?}"));
        }
    }
    assert!(
        gone.is_empty(),
        "a lowering the litmus suite encodes changed; update runtime/litmus/gen.py, README.md's \
         table and expected.tsv (run.sh) to match, then this list:\n{}",
        gone.join("\n")
    );
}

#[test]
fn litmus_suite_under_herd7() {
    let out = std::process::Command::new("bash")
        .arg(root().join("runtime/litmus/run.sh"))
        .output()
        .expect("bash");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.code() == Some(77) {
        let herd7 = std::env::var("HERD7").ok();
        let require = std::env::var("THESEUS_REQUIRE_HERD7").ok();
        if let Some(why) = herd7_required(herd7.as_deref(), require.as_deref()) {
            panic!(
                "litmus_suite_under_herd7: herd7 is required ({why}) but run.sh skipped: {text}"
            );
        }
        eprintln!(
            "litmus_suite_under_herd7: SKIPPED (no herd7): {}",
            text.trim()
        );
        return;
    }
    assert!(out.status.success(), "runtime/litmus/run.sh:\n{text}");
}

/// Why herd7 must run, if it must (issue 2887): HERD7 names it (tools/branch_gates.sh exports
/// it when it finds herd7), or THESEUS_REQUIRE_HERD7=1. Then run.sh's skip (exit 77: HERD7 not
/// executable, or no herd7 at all) is a failure: `cargo test -q` hides the SKIPPED line, so a
/// skip there would pass unseen. Otherwise (a dev machine without herd7) it stays a skip.
/// An empty HERD7 counts as unset, as in run.sh.
fn herd7_required(herd7: Option<&str>, require: Option<&str>) -> Option<String> {
    match (herd7, require) {
        (_, Some("1")) => Some("THESEUS_REQUIRE_HERD7=1".into()),
        (Some(h), _) if !h.is_empty() => Some(format!("HERD7={h}")),
        _ => None,
    }
}

#[test]
fn herd7_required_when_named() {
    assert_eq!(herd7_required(None, None), None);
    assert_eq!(herd7_required(Some(""), None), None);
    assert_eq!(herd7_required(None, Some("0")), None);
    assert_eq!(herd7_required(Some(""), Some("")), None);
    assert!(herd7_required(Some("/nonexistent/herd7"), None).is_some());
    assert!(herd7_required(None, Some("1")).is_some());
    assert!(herd7_required(Some(""), Some("1")).is_some());
}
