//! What tc IR mode (tcir.rs) can't be built with. IR-compiled functions add guest addresses to the
//! memory's base and load and store there themselves, so what these features put into
//! `Memory::read` and `write` would silently not happen in them: `guest-fold`'s folded addresses,
//! `null_page_check`'s reports and `tso-atomic`'s acquire loads and release stores.

/// In every generated module that has IR-compiled functions, with the number of the IR calling
/// convention its tc had (exit_kind.rs `ABI`): a compile error if the runtime's is another (the
/// compiled code and the runtime would read each other's exit kinds and Context layout wrongly,
/// silently), or if the runtime was built with a feature they'd ignore. (The features are the
/// runtime's, so its build picks the macro; `cfg!` in one macro's body would ask about the
/// generated crate's.) Without a number: a crate translated before the convention had one.
#[cfg(not(any(
    feature = "guest-fold",
    feature = "null_page_check",
    feature = "tso-atomic"
)))]
#[macro_export]
macro_rules! ir_mode_check {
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
            "this DOS program has functions compiled through tc's IR (TC_IR) without --vga-planar, \
             whose loads and stores don't reach the VGA planes of the runtime feature vga_planar \
             (mode X); the runtime is built with it. Translate with --vga-planar (or without TC_IR)."
        );
    };
}

#[cfg(all(
    feature = "tso-atomic",
    not(any(feature = "guest-fold", feature = "null_page_check"))
))]
#[macro_export]
macro_rules! ir_mode_check {
    (tso $abi:literal) => {
        const _: () = assert!(
            $abi == $crate::exit_kind::ABI,
            "this module was translated by a tc whose IR calling convention isn't this runtime's \
             (runtime exit_kind.rs ABI): translate the program again with this tree's tc"
        );
    };
    ($(dos $(planar)?)? $($abi:literal)?) => {
        compile_error!(
            "this module has functions compiled through tc's IR (TC_IR) without TC_TSO, which \
             don't do what the runtime feature tso-atomic adds to memory accesses; translate with \
             TC_TSO=auto/on or translate without TC_IR."
        );
    };
}

#[cfg(any(feature = "guest-fold", feature = "null_page_check"))]
#[macro_export]
macro_rules! ir_mode_check {
    ($(tso)? $(dos $(planar)?)? $($abi:literal)?) => {
        compile_error!(
            "this module has functions compiled through tc's IR (TC_IR), which don't do what the \
             runtime features guest-fold and null_page_check add to memory accesses; \
             the runtime is built with one of them. Turn it off, or translate without TC_IR."
        );
    };
}

#[cfg(test)]
mod tests {
    /// A module with the check compiles with none of the features and is refused with each; one
    /// without it (tc writes it only where there are IR functions) compiles with each. rustc
    /// on this file with the feature set as cargo sets it.
    #[test]
    fn refused_with_each_feature() {
        let dir = std::env::temp_dir().join(format!("ir-mode-check-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("m.rs");
        let this = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ir_mode.rs");
        // The features the runtime has (a renamed one would leave the check asking about nothing).
        let toml = include_str!("../Cargo.toml");
        let build = |feature: Option<&str>, check: &str| {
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
            if let Some(f) = feature {
                assert!(toml.contains(&format!("\n{f} = [")), "no feature {f}");
                c.arg("--cfg").arg(format!("feature={f:?}"));
            }
            let out = c.output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr).into_owned();
            (out.status.success(), err)
        };
        let check = &format!("ir_mode_check!({});", crate::exit_kind::ABI);
        let (ok, err) = build(None, check);
        assert!(ok, "{err}");
        // A crate from a tc with another calling convention, or from before it had a number
        // (its compiled code would return EXIT_RET as 4): refused, saying what to do.
        for old in [
            format!("ir_mode_check!(dos {});", crate::exit_kind::ABI - 1),
            "ir_mode_check!();".to_string(),
            format!("ir_mode_check!({});", crate::exit_kind::ABI - 1),
            format!("ir_mode_check!({});", crate::exit_kind::ABI + 1),
        ] {
            let (ok, err) = build(None, &old);
            assert!(
                !ok && err.contains("translate the program again"),
                "{old}: {err}"
            );
        }
        // A Windows program has no VGA planes to reach; a DOS one does unless compiled with
        // `--vga-planar` (`dos planar`).
        let dos = &format!("ir_mode_check!(dos {});", crate::exit_kind::ABI);
        let dos_planar = &format!("ir_mode_check!(dos planar {});", crate::exit_kind::ABI);
        let (ok, err) = build(Some("vga_planar"), check);
        assert!(ok, "{err}");
        let (ok, err) = build(None, dos);
        assert!(ok, "{err}");
        let (ok, err) = build(None, dos_planar);
        assert!(ok, "{err}");
        let (ok, err) = build(Some("vga_planar"), dos_planar);
        assert!(ok, "dos planar with vga_planar: {err}");
        let bad_planar = format!("ir_mode_check!(dos planar {});", crate::exit_kind::ABI - 1);
        let (ok, err) = build(Some("vga_planar"), &bad_planar);
        assert!(
            !ok && err.contains("translate the program again"),
            "mismatched ABI for dos planar: {err}"
        );
        for f in ["vga_planar", "guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(Some(f), dos);
            assert!(!ok && err.contains("without TC_IR"), "{f}: {err}");
            // Each refusal names its own reason.
            let planes = err.contains("VGA planes of the runtime feature vga_planar");
            assert_eq!(planes, f == "vga_planar", "{f}: {err}");
        }
        for f in ["guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(Some(f), dos_planar);
            assert!(
                !ok && err.contains("without TC_IR"),
                "dos planar with {f}: {err}"
            );
            let (ok, err) = build(Some(f), check);
            assert!(!ok && err.contains("without TC_IR"), "{f}: {err}");
            let (ok, err) = build(Some(f), "");
            assert!(ok, "{f}, no IR functions: {err}");
        }
        // A Windows IR module compiled with TC_TSO is allowed under tso-atomic (still refused
        // under guest-fold, null_page_check, and mismatched ABI).
        let tso_check = &format!("ir_mode_check!(tso {});", crate::exit_kind::ABI);
        let (ok, err) = build(None, tso_check);
        assert!(ok, "{err}");
        let (ok, err) = build(Some("tso-atomic"), tso_check);
        assert!(ok, "tso IR must compile under tso-atomic: {err}");
        let (ok, err) = build(
            Some("tso-atomic"),
            &format!("ir_mode_check!(tso {});", crate::exit_kind::ABI - 1),
        );
        assert!(!ok && err.contains("translate the program again"), "{err}");
        for f in ["guest-fold", "null_page_check"] {
            let (ok, err) = build(Some(f), tso_check);
            assert!(!ok && err.contains("translate without TC_IR"), "{f}: {err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
