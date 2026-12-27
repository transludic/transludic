//! Use the generated crate's x86-64 passes in the execution tests too.

#[path = "../../../../tc/src/codegen/tcir_build.rs"]
pub(crate) mod build;

use std::path::Path;

pub(crate) fn opt_args(ll: &str) -> impl Iterator<Item = &'static str> {
    let (pipeline, extra) = if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
        (
            build::module_pipeline(ll).unwrap_or(build::X86_64_PASSES),
            build::exchange_pass(ll),
        )
    } else {
        ("-O2", None)
    };
    std::iter::once(pipeline).chain(extra)
}

pub(crate) fn llc_args(ll: &str) -> impl Iterator<Item = &'static str> {
    let extra = if cfg!(target_arch = "x86_64") {
        [build::placement_pass(ll), build::reduction_pass(ll)]
    } else if cfg!(target_arch = "aarch64") {
        [build::placement_pass(ll), None]
    } else {
        [None, None]
    };
    std::iter::once("-O2").chain(extra.into_iter().flatten())
}

/// Optimize the module `ll`, in the file `src`, as the build does: with a second run if it has
/// loops for `separate_loops`. `extra` goes to the last run.
pub(crate) fn optimize(opt: &Path, ll: &str, src: &Path, to: &Path, extra: &[&str]) {
    let args: Vec<&str> = opt_args(ll).collect();
    let run = |pipeline: &str, from: &Path| {
        let mut cmd = std::process::Command::new(opt);
        cmd.arg(pipeline).args(&args[1..]).args(extra);
        let out = cmd.arg("-o").arg(to).arg(from).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "opt {pipeline}: {err}\n{ll}");
        err
    };
    let Some(first) = build::printing(ll, args[0]) else {
        run(args[0], src);
        return;
    };
    if let Some((text, passes)) = build::second_run(&run(&first, src), args[0]) {
        let from = to.with_extension("o2.ll");
        std::fs::write(&from, text).unwrap();
        run(&passes, &from);
    }
}

#[test]
fn the_execution_tests_run_the_shipped_passes() {
    let ll = "select i1 %serial, i32 %x, i32 %y, !tc.exchange !{}\nbr label %b2, !tc.move.reduction !{}\n!tc.load.branch.chain = !{}";
    let base = build::Config::for_target("x86_64-unknown-linux-gnu", "", String::new());
    assert!(base.opt_args[0].starts_with("-passes=default<O2>,"));
    if cfg!(target_arch = "x86_64") {
        let cfg = base.for_module(ll.as_bytes()).unwrap();
        let flags = cfg.opt_args.iter().filter(|s| !s.starts_with("-mtriple="));
        assert!(opt_args(ll).eq(flags.map(String::as_str)));
        assert!(opt_args("").eq([build::X86_64_PASSES]));
        let dense = "  %z = mul i32 %x, %y\n".repeat(16);
        let cfg = base.for_module(dense.as_bytes()).unwrap();
        assert_eq!(opt_args(&dense).next(), Some(cfg.opt_args[0].as_str()));
        assert!(llc_args(ll).eq([
            "-O2",
            build::placement_pass(ll).unwrap(),
            build::reduction_pass(ll).unwrap()
        ]));
        assert!(llc_args("").eq(["-O2"]));
    } else if cfg!(target_arch = "aarch64") {
        assert!(opt_args(ll).eq([build::X86_64_PASSES, build::exchange_pass(ll).unwrap()]));
        assert!(opt_args("").eq([build::X86_64_PASSES]));
        assert!(llc_args(ll).eq(["-O2", build::placement_pass(ll).unwrap()]));
        assert!(llc_args("").eq(["-O2"]));
    } else {
        assert!(opt_args(ll).eq(["-O2"]));
        assert!(llc_args(ll).eq(["-O2"]));
    }
}
