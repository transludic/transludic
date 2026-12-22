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
//!   Skipped, loudly, without herd7 ($HERD7 or PATH).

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
    (
        "win32/pe-interp/jit/src/front.rs",
        "if i.has_lock_prefix() || i.has_rep_prefix() || i.has_repne_prefix() {\n        return false;",
        "JIT: locked ops to the interpreter",
    ),
    (
        "win32/pe-interp/jit/src/front.rs",
        "Xchg => i.op0_kind() == OpKind::Register && i.op1_kind() == OpKind::Register,",
        "JIT: xchg with memory to the interpreter",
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
    // The JIT lowers mfence nowhere: it is not in front.rs's supported list, so the
    // interpreter's arm (above) runs it.
    let front = std::fs::read_to_string(root().join("win32/pe-interp/jit/src/front.rs"))
        .unwrap_or_default();
    if front.contains("Mfence") {
        gone.push("win32/pe-interp/jit/src/front.rs: JIT mfence: now lowered by the JIT".into());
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
        eprintln!(
            "litmus_suite_under_herd7: SKIPPED (no herd7): {}",
            text.trim()
        );
        return;
    }
    assert!(out.status.success(), "runtime/litmus/run.sh:\n{text}");
}
