//! The `opt` argument the execution tests compile with: what the generated crate's build.rs
//! (tc/src/codegen/tcir_build.rs) uses on this host, read from its source so that the two can't
//! drift apart.

const BUILD: &str = include_str!("../../../../tc/src/codegen/tcir_build.rs");

/// The string of `const X86_64_PASSES`, the passes x86-64 builds run.
fn x86_64_passes() -> &'static str {
    let (_, rest) = BUILD
        .split_once("const X86_64_PASSES: &str =")
        .expect("tcir_build.rs: X86_64_PASSES");
    let text = rest.split(';').next().unwrap().trim();
    text.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .expect("X86_64_PASSES: one string literal")
}

pub(crate) fn opt_passes() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        x86_64_passes()
    } else {
        "-O2"
    }
}

/// The shipped passes are O2's and more, and tcir_build.rs passes the constant to opt.
#[test]
fn the_execution_tests_run_the_shipped_passes() {
    let p = x86_64_passes();
    assert!(p.starts_with("-passes=default<O2>,"), "{p}");
    assert_eq!(BUILD.matches("default<O2>").count(), 1);
    assert!(BUILD.contains("{\n            X86_64_PASSES\n        } else {"));
}
