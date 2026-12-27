//! What tc IR mode (tcir.rs) can and can't be built with. IR-compiled functions add guest
//! addresses to the memory's base and load and store there themselves, so runtime features that
//! change guest memory semantics must match how the IR was compiled:
//! - `null_page_check`: never allowed with IR mode (raw loads/stores skip null-page reports).
//! - `guest-fold`: allowed ONLY when the IR crate was compiled with `TC_FOLD_LOW=1` (`fold`),
//!   and a `fold` IR crate is refused when linked against a runtime without `guest-fold`.
//! - `tso-atomic`: allowed ONLY when the IR crate was compiled with `TC_TSO` (`tso`).

/// In every generated module that has IR-compiled functions, with the number of the IR calling
/// convention its tc had (exit_kind.rs `ABI`): a compile error if the runtime's is another (the
/// compiled code and the runtime would read each other's exit kinds and Context layout wrongly,
/// silently), or if the runtime was built with a feature mismatch. (The features are the
/// runtime's, so its build picks the macro; `cfg!` in one macro's body would ask about the
/// generated crate's.) Without a number: a crate translated before the convention had one.
#[cfg(not(any(
    feature = "guest-fold",
    feature = "null_page_check",
    feature = "tso-atomic"
)))]
#[macro_export]
macro_rules! ir_mode_check {
    // A folded IR module requires runtime feature `guest-fold`.
    (fold $($rest:tt)*) => {
        compile_error!(
            "this module was compiled through tc's IR with TC_FOLD_LOW=1 (guest-fold, folding \
             guest addresses into 512 MiB), but the runtime was built without feature guest-fold; \
             enable runtime/guest-fold or translate without TC_FOLD_LOW."
        );
    };
    // A Windows module whose non-x86 IR was compiled with software TSO ordering (TC_TSO).
    (tso $abi:literal) => {
        $crate::ir_mode_check!($abi);
    };
    // A flat DOS module compiled with Mode X (`--vga-planar`) guards.
    (dos planar $abi:literal) => {
        $crate::ir_mode_check!($abi);
        $crate::ir_mode_check_dos!(planar);
    };
    // A flat DOS module's (without VGA planar guards).
    (dos $abi:literal) => {
        $crate::ir_mode_check!($abi);
        $crate::ir_mode_check_dos!();
    };
    // A real-mode DOS module's (includes inline VGA planar guards, so vga_planar is supported).
    (real $abi:literal) => {
        $crate::ir_mode_check!($abi);
    };
    // A 64-bit module's (H324: no 32-bit TC_TSO / TC_FOLD_LOW advice on feature mismatch).
    (long $abi:literal) => {
        $crate::ir_mode_check!($abi);
    };
    ($abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    () => {
        compile_error!(
            "this module was translated by a tc older than this runtime's IR calling convention \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
}

/// `ir_mode_check!(dos ..)`'s part: a program that needs `vga_planar` (mode X) reads and writes
/// video memory with ordinary loads and stores, which the feature sends to the VGA's planes.
/// Modules translated with `tc --vga-planar` emit `ir_mode_check!(dos planar ABI)` and guard
/// accesses to `0xA0000..0xB0000` at runtime; unguarded DOS IR modules are still refused.
#[cfg(not(feature = "vga_planar"))]
#[macro_export]
macro_rules! ir_mode_check_dos {
    () => {};
    (planar) => {};
}

#[cfg(feature = "vga_planar")]
#[macro_export]
macro_rules! ir_mode_check_dos {
    (planar) => {};
    () => {
        compile_error!(
            "this DOS program was compiled without --vga-planar, whose loads and stores don't \
             reach the VGA planes of the runtime feature vga_planar (mode X); the runtime is \
             built with it. Translate with --vga-planar."
        );
    };
}

#[cfg(all(
    feature = "tso-atomic",
    not(any(feature = "guest-fold", feature = "null_page_check"))
))]
#[macro_export]
macro_rules! ir_mode_check {
    (fold $($rest:tt)*) => {
        compile_error!(
            "this module was compiled through tc's IR with TC_FOLD_LOW=1 (guest-fold, folding \
             guest addresses into 512 MiB), but the runtime was built without feature guest-fold; \
             enable runtime/guest-fold or translate without TC_FOLD_LOW."
        );
    };
    (tso $abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    (dos $(planar)? $($abi:literal)?) => {
        compile_error!(
            "this DOS module's compiled IR doesn't do what the runtime feature tso-atomic adds \
             to memory accesses; turn off tso-atomic."
        );
    };
    (real $($abi:literal)?) => {
        compile_error!(
            "this real-mode module's compiled IR doesn't do what the runtime feature tso-atomic \
             adds to memory accesses; turn off tso-atomic."
        );
    };
    (long $($abi:literal)?) => {
        compile_error!(
            "this 64-bit module's compiled IR doesn't do what the runtime feature tso-atomic \
             adds to memory accesses; turn off tso-atomic."
        );
    };
    ($($abi:literal)?) => {
        compile_error!(
            "this module was compiled without TC_TSO, which doesn't do what the runtime feature \
             tso-atomic adds to memory accesses; translate with TC_TSO=on or turn off tso-atomic."
        );
    };
}

#[cfg(all(
    feature = "guest-fold",
    not(any(feature = "null_page_check", feature = "tso-atomic"))
))]
#[macro_export]
macro_rules! ir_mode_check {
    (fold tso $abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    (fold $abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    (dos $(planar)? $($abi:literal)?) => {
        compile_error!(
            "this DOS module's compiled IR doesn't fold guest addresses for the runtime feature \
             guest-fold; turn off guest-fold."
        );
    };
    (real $($abi:literal)?) => {
        compile_error!(
            "this real-mode module's compiled IR doesn't fold guest addresses for the runtime \
             feature guest-fold; turn off guest-fold."
        );
    };
    (long $($abi:literal)?) => {
        compile_error!(
            "this 64-bit module's compiled IR doesn't fold guest addresses for the runtime \
             feature guest-fold; turn off guest-fold."
        );
    };
    ($(tso)? $($abi:literal)?) => {
        compile_error!(
            "this module was compiled without TC_FOLD_LOW=1, which doesn't fold guest addresses \
             for the runtime feature guest-fold; translate with TC_FOLD_LOW=1 or turn off \
             guest-fold."
        );
    };
}

#[cfg(all(
    feature = "guest-fold",
    feature = "tso-atomic",
    not(feature = "null_page_check")
))]
#[macro_export]
macro_rules! ir_mode_check {
    (fold tso $abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    (fold $($abi:literal)?) => {
        compile_error!(
            "this module was compiled without TC_TSO, which doesn't do what the runtime feature \
             tso-atomic adds to memory accesses; translate with TC_TSO=on or turn off tso-atomic."
        );
    };
    (dos $(planar)? $($abi:literal)?) => {
        compile_error!(
            "this DOS module's compiled IR doesn't support the runtime features guest-fold and \
             tso-atomic; turn off guest-fold and tso-atomic."
        );
    };
    (real $($abi:literal)?) => {
        compile_error!(
            "this real-mode module's compiled IR doesn't support the runtime features guest-fold \
             and tso-atomic; turn off guest-fold and tso-atomic."
        );
    };
    (long $($abi:literal)?) => {
        compile_error!(
            "this 64-bit module's compiled IR doesn't support the runtime features guest-fold \
             and tso-atomic; turn off guest-fold and tso-atomic."
        );
    };
    ($(tso)? $($abi:literal)?) => {
        compile_error!(
            "this module was compiled without TC_FOLD_LOW=1, which doesn't fold guest addresses \
             for the runtime feature guest-fold; translate with TC_FOLD_LOW=1 or turn off \
             guest-fold."
        );
    };
}

#[cfg(feature = "null_page_check")]
#[macro_export]
macro_rules! ir_mode_check {
    ($(fold)? $(tso)? $(dos $(planar)?)? $(real)? $(long)? $($abi:literal)?) => {
        compile_error!(
            "this module's compiled IR doesn't do what the runtime feature null_page_check adds \
             to memory accesses; the runtime is built with it. Turn off null_page_check."
        );
    };
}

#[cfg(test)]
mod tests {
    /// A module with the check compiles only when its flags match the runtime's features
    /// (`guest-fold`, `tso-atomic`, `vga_planar`, `null_page_check`); one without it (tc writes
    /// it only where there are IR functions) compiles with each. rustc on this file with the
    /// feature set as cargo sets it.
    #[test]
    fn refused_with_each_feature() {
        let dir = std::env::temp_dir().join(format!("ir-mode-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("m.rs");
        let this = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ir_mode.rs");
        // The features the runtime has (a renamed one would leave the check asking about nothing).
        let toml = include_str!("../Cargo.toml");
        let build = |features: &[&str], check: &str| {
            let kinds = concat!(env!("CARGO_MANIFEST_DIR"), "/src/exit_kind.rs");
            let text = format!(
                "#[path = {kinds:?}]\npub mod exit_kind;\n#[path = {this:?}]\n#[macro_use]\nmod ir_mode;\n{check}\n"
            );
            std::fs::write(&src, text).unwrap();
            let mut c = std::process::Command::new("rustc");
            c.args([
                "--edition",
                "2024",
                "--crate-type",
                "lib",
                "--emit",
                "metadata",
            ])
            .arg("--out-dir")
            .arg(&dir)
            .arg(&src);
            for &f in features {
                assert!(toml.contains(&format!("\n{f} = [")), "no feature {f}");
                c.arg("--cfg").arg(format!("feature={f:?}"));
            }
            let out = c.output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            (out.status.success(), err)
        };
        let abi = crate::exit_kind::ABI;
        let check = &format!("ir_mode_check!({abi});");
        let dos = &format!("ir_mode_check!(dos {abi});");
        let tso_check = &format!("ir_mode_check!(tso {abi});");
        let fold_check = &format!("ir_mode_check!(fold {abi});");
        let fold_tso_check = &format!("ir_mode_check!(fold tso {abi});");

        let (ok, err) = build(&[], check);
        assert!(ok, "{err}");
        // A crate from a tc with another calling convention, or from before it had a number
        // (its compiled code would return EXIT_RET as 4): refused, saying what to do.
        for old in [
            format!("ir_mode_check!(dos {});", abi - 1),
            "ir_mode_check!();".to_string(),
            format!("ir_mode_check!({});", abi - 1),
            format!("ir_mode_check!({});", abi + 1),
        ] {
            let (ok, err) = build(&[], &old);
            assert!(
                !ok && err.contains("translate the program again"),
                "{old}: {err}"
            );
        }
        // A Windows program has no VGA planes to reach; a DOS one does unless compiled with
        // `--vga-planar` (`dos planar`).
        let dos_planar = &format!("ir_mode_check!(dos planar {abi});");
        let (ok, err) = build(&["vga_planar"], check);
        assert!(ok, "{err}");
        let (ok, err) = build(&[], dos);
        assert!(ok, "{err}");
        let (ok, err) = build(&[], dos_planar);
        assert!(ok, "{err}");
        let (ok, err) = build(&["vga_planar"], dos_planar);
        assert!(ok, "dos planar with vga_planar: {err}");
        let bad_planar = format!("ir_mode_check!(dos planar {});", abi - 1);
        let (ok, err) = build(&["vga_planar"], &bad_planar);
        assert!(
            !ok && err.contains("translate the program again"),
            "mismatched ABI for dos planar: {err}"
        );
        for f in ["vga_planar", "guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(&[f], dos);
            assert!(
                !ok && err.contains(f) && !err.contains("without TC_IR"),
                "{f}: {err}"
            );
            // Each refusal names its own reason.
            let planes = err.contains("VGA planes of the runtime feature vga_planar");
            assert_eq!(planes, f == "vga_planar", "{f}: {err}");
        }
        for f in ["guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(&[f], dos_planar);
            assert!(
                !ok && err.contains(f) && !err.contains("without TC_IR"),
                "dos planar with {f}: {err}"
            );
            let (ok, err) = build(&[f], check);
            assert!(
                !ok && err.contains(f) && !err.contains("without TC_IR"),
                "{f}: {err}"
            );
            let (ok, err) = build(&[f], "");
            assert!(ok, "{f}, no IR functions: {err}");
        }
        // A Windows IR module compiled with TC_TSO is allowed under tso-atomic (still refused
        // under guest-fold, null_page_check, and mismatched ABI).
        let (ok, err) = build(&[], tso_check);
        assert!(ok, "{err}");
        let (ok, err) = build(&["tso-atomic"], tso_check);
        assert!(ok, "tso IR must compile under tso-atomic: {err}");
        let (ok, err) = build(
            &["tso-atomic"],
            &format!("ir_mode_check!(tso {});", abi - 1),
        );
        assert!(!ok && err.contains("translate the program again"), "{err}");
        for f in ["guest-fold", "null_page_check"] {
            let (ok, err) = build(&[f], tso_check);
            assert!(
                !ok && err.contains(f) && !err.contains("without TC_IR"),
                "{f}: {err}"
            );
        }
        // Folded IR (`fold`) compiles ONLY under `guest-fold` (and is refused without it,
        // under `tso-atomic` alone, under `guest-fold + tso-atomic`, or under `null_page_check`).
        let (ok, err) = build(&["guest-fold"], fold_check);
        assert!(ok, "fold IR must compile under guest-fold: {err}");
        let (ok, err) = build(
            &["guest-fold"],
            &format!("ir_mode_check!(fold {});", abi - 1),
        );
        assert!(!ok && err.contains("translate the program again"), "{err}");
        for fs in [
            &[][..],
            &["tso-atomic"][..],
            &["guest-fold", "tso-atomic"][..],
            &["null_page_check"][..],
            &["guest-fold", "null_page_check"][..],
        ] {
            let (ok, err) = build(fs, fold_check);
            assert!(!ok, "fold IR must be refused under {fs:?}: {err}");
        }
        // Folded + TSO IR (`fold tso`) compiles under `guest-fold` and `guest-fold + tso-atomic`,
        // and is refused without `guest-fold` or under `null_page_check`.
        for fs in [&["guest-fold"][..], &["guest-fold", "tso-atomic"][..]] {
            let (ok, err) = build(fs, fold_tso_check);
            assert!(ok, "fold tso IR must compile under {fs:?}: {err}");
            let (ok, err) = build(fs, &format!("ir_mode_check!(fold tso {});", abi - 1));
            assert!(!ok && err.contains("translate the program again"), "{err}");
        }
        for fs in [
            &[][..],
            &["tso-atomic"][..],
            &["null_page_check"][..],
            &["guest-fold", "null_page_check"][..],
            &["guest-fold", "tso-atomic", "null_page_check"][..],
        ] {
            let (ok, err) = build(fs, fold_tso_check);
            assert!(!ok, "fold tso IR must be refused under {fs:?}: {err}");
        }
        // Unfolded IR is refused under `guest-fold + tso-atomic`.
        for c in [check, tso_check, dos] {
            let (ok, err) = build(&["guest-fold", "tso-atomic"], c);
            assert!(
                !ok && err.contains("guest-fold"),
                "{c} under guest-fold+tso-atomic: {err}"
            );
        }
        // N5 + H324: DOS, real-mode, and 64-bit modules must not advise TC_TSO=on or TC_FOLD_LOW=1.
        let real = &format!("ir_mode_check!(real {abi});");
        let long = &format!("ir_mode_check!(long {abi});");
        let (ok, err) = build(&[], real);
        assert!(ok, "real without features: {err}");
        let (ok, err) = build(&[], long);
        assert!(ok, "long without features: {err}");
        let (ok, err) = build(&["null_page_check"], long);
        assert!(
            !ok && err.contains("null_page_check"),
            "long null_page_check: {err}"
        );
        for m in [dos, dos_planar, real, long] {
            for fs in [
                &["tso-atomic"][..],
                &["guest-fold"][..],
                &["guest-fold", "tso-atomic"][..],
            ] {
                let (ok, err) = build(fs, m);
                assert!(
                    !ok && !err.contains("TC_TSO") && !err.contains("TC_FOLD_LOW"),
                    "N5/H324: {m} under {fs:?} must not suggest TC_TSO or TC_FOLD_LOW: {err}"
                );
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
