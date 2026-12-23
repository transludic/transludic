//! Use the generated crate's x86-64 passes in the execution tests too.

#[path = "../../../../tc/src/codegen/tcir_build.rs"]
pub(crate) mod build;

pub(crate) fn opt_args(ll: &str) -> impl Iterator<Item = &'static str> {
    let (pipeline, extra) = if cfg!(target_arch = "x86_64") {
        (
            build::product_pipeline(ll).unwrap_or(build::X86_64_PASSES),
            [
                build::frame_pass(ll),
                build::dot_pass(ll),
                build::quotient_pass(ll),
            ],
        )
    } else {
        ("-O2", [None, None, None])
    };
    std::iter::once(pipeline).chain(extra.into_iter().flatten())
}

pub(crate) fn llc_args(ll: &str) -> impl Iterator<Item = &'static str> {
    let extra = if cfg!(target_arch = "x86_64") {
        [build::placement_pass(ll), build::reduction_pass(ll)]
    } else {
        [None, None]
    };
    std::iter::once("-O2").chain(extra.into_iter().flatten())
}

#[test]
fn the_execution_tests_run_the_shipped_passes() {
    let ll = "br i1 %serial, label %b2_scoped, label %b2_ordered, !tc.nested.dot !{}\nbr label %b2, !tc.move.reduction !{}\n!tc.load.branch.chain = !{}";
    let base = build::Config::for_target("x86_64-unknown-linux-gnu", "", String::new());
    assert!(base.opt_args[0].starts_with("-passes=default<O2>,"));
    if cfg!(target_arch = "x86_64") {
        let cfg = base.for_module(ll.as_bytes(), false).unwrap();
        let flags = cfg.opt_args.iter().filter(|s| !s.starts_with("-mtriple="));
        assert!(opt_args(ll).eq(flags.map(String::as_str)));
        assert!(opt_args("").eq([build::X86_64_PASSES]));
        let dense = "  %z = mul i32 %x, %y\n".repeat(16);
        let cfg = base.for_module(dense.as_bytes(), false).unwrap();
        assert_eq!(opt_args(&dense).next(), Some(cfg.opt_args[0].as_str()));
        let chain = (0..8)
            .map(|i| {
                format!(
                    "  %q{i} = fdiv double %x, %y\n  %a{} = fsub double %a{i}, %q{i}\n",
                    i + 1
                )
            })
            .collect::<String>();
        assert!(opt_args(&chain).eq([build::X86_64_PASSES, "-slp-min-tree-size=8"]));
        assert!(llc_args(ll).eq([
            "-O2",
            build::placement_pass(ll).unwrap(),
            build::reduction_pass(ll).unwrap()
        ]));
        assert!(llc_args("").eq(["-O2"]));
    } else {
        assert!(opt_args(ll).eq(["-O2"]));
        assert!(llc_args(ll).eq(["-O2"]));
    }
}
