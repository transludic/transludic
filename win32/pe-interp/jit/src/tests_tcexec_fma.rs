//! The hardware vectors with the FMA instruction (deusex-web issue 2444, codexrev11). A crate
//! built for avx and fma gets `+fma` for each module that takes an fma residual
//! (tcir_build.rs `for_module`), and the residual is then the processor's vfmadd rather than the
//! C library's fma. The execution tests otherwise only run the latter.

use std::cell::Cell;
use std::path::Path;

use crate::tests_tcexec_opt::build::Config;

thread_local! {
    /// Compile this thread's modules for avx and fma: how many call the fma.
    static FUSED: Cell<Option<usize>> = const { Cell::new(None) };
}

/// opt's and llc's flags for the module `ll`: `tests_tcexec_opt`'s, or inside `with_fma` the ones
/// a crate built for this processor gets.
pub(crate) fn tool_args(ll: &str) -> (Vec<String>, Vec<String>) {
    if FUSED.get().is_none() {
        let llc = crate::tests_tcexec_opt::llc_args(ll);
        let llc = llc.chain(["-filetype=obj", "-relocation-model=pic"]);
        return (
            crate::tests_tcexec_opt::opt_args(ll)
                .map(str::to_owned)
                .collect(),
            llc.map(str::to_owned).collect(),
        );
    }
    let base = Config::for_target("x86_64-unknown-linux-gnu", "avx,fma", String::new());
    let cfg = base.for_module(ll.as_bytes(), true).unwrap_or(base);
    (cfg.opt_args, cfg.llc_args)
}

/// Inside `with_fma`, the object of a module that calls the fma has no reference to the C
/// library's.
pub(crate) fn check_object(ll: &str, object: &Path) {
    let Some(n) = FUSED.get() else { return };
    if !ll.contains("call double @llvm.fma.f64(") {
        return;
    }
    let bytes = std::fs::read(object).unwrap();
    assert!(
        !bytes.windows(5).any(|w| w == b"\0fma\0"),
        "the object calls the C library's fma"
    );
    FUSED.set(Some(n + 1));
}

/// Says that `name` ran nothing, past the capture of a passing test's output.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn skip(name: &str, why: &str) {
    use std::io::Write;
    let line = format!("{name}: {why}; skipped\n");
    std::io::stderr().write_all(line.as_bytes()).unwrap();
}

/// Runs `test` with its modules compiled for avx and fma.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn with_fma(name: &str, test: fn()) {
    if !(is_x86_feature_detected!("avx") && is_x86_feature_detected!("fma")) {
        return skip(name, "no avx and fma here");
    }
    if crate::tests_ir::tool("llc").is_none() {
        return skip(name, "no llvm-tools in the toolchain");
    }
    let cc = std::process::Command::new("cc").arg("--version").output();
    if cc.is_err() {
        return skip(name, "no cc");
    }
    FUSED.set(Some(0));
    test();
    let n = FUSED.replace(None);
    assert!(n.is_some_and(|n| n > 0), "{name}: no module calls the fma");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn fma_windows_match_the_hardware() {
    with_fma(
        "fma_windows_match_the_hardware",
        crate::tests_tcexec_x87pcvec::tc_x87_windows_match_the_hardware,
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn fma_wide_product() {
    with_fma(
        "fma_wide_product",
        crate::tests_tcexec_x87win::tc_x87_window_wide_product,
    );
}
