//! Use the generated crate's x86-64 passes in the execution tests too.

#[path = "../../../../tc/src/codegen/tcir_build.rs"]
pub(crate) mod build;

pub(crate) fn opt_args(ll: &str) -> impl Iterator<Item = &'static str> {
    let (pipeline, extra) = if cfg!(target_arch = "x86_64") {
        (
            build::X86_64_PASSES,
            [build::frame_pass(ll), build::dot_pass(ll)],
        )
    } else {
        ("-O2", [None, None])
    };
    std::iter::once(pipeline).chain(extra.into_iter().flatten())
}

#[test]
fn the_execution_tests_run_the_shipped_passes() {
    let ll = "br i1 %serial, label %b2_scoped, label %b2_ordered, !tc.nested.dot !18";
    let base = build::Config::for_target("x86_64-unknown-linux-gnu", "", String::new());
    assert!(base.opt_args[0].starts_with("-passes=default<O2>,"));
    if cfg!(target_arch = "x86_64") {
        let cfg = base.for_module(ll.as_bytes(), false).unwrap();
        let flags = cfg.opt_args.iter().filter(|s| !s.starts_with("-mtriple="));
        assert!(opt_args(ll).eq(flags.map(String::as_str)));
        assert!(opt_args("").eq([build::X86_64_PASSES]));
    } else {
        assert!(opt_args(ll).eq(["-O2"]));
    }
}
