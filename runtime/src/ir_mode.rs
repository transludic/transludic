//! What tc IR mode (tcir.rs) can't be built with. IR-compiled functions add guest addresses to the
//! memory's base and load and store there themselves, so what these features put into
//! `Memory::read` and `write` would silently not happen in them: `guest-fold`'s folded addresses,
//! `null_page_check`'s reports and `tso-atomic`'s acquire loads and release stores.

/// In every generated module that has IR-compiled functions: a compile error if the runtime was
/// built with a feature they'd ignore. (The features are the runtime's, so its build picks the
/// macro; `cfg!` in one macro's body would ask about the generated crate's.)
#[cfg(not(any(
    feature = "guest-fold",
    feature = "null_page_check",
    feature = "tso-atomic"
)))]
#[macro_export]
macro_rules! ir_mode_check {
    () => {};
    // A flat DOS module's.
    (dos) => {
        $crate::ir_mode_check_dos!();
    };
}

/// `ir_mode_check!(dos)`'s part: a program that needs `vga_planar` (mode X) reads and writes
/// video memory with ordinary loads and stores, which the feature sends to the VGA's planes.
#[cfg(not(feature = "vga_planar"))]
#[macro_export]
macro_rules! ir_mode_check_dos {
    () => {};
}

#[cfg(feature = "vga_planar")]
#[macro_export]
macro_rules! ir_mode_check_dos {
    () => {
        compile_error!(
            "this DOS program has functions compiled through tc's IR (TC_IR), whose loads and \
             stores don't reach the VGA planes of the runtime feature vga_planar (mode X); the \
             runtime is built with it. Translate without TC_IR."
        );
    };
}

#[cfg(any(
    feature = "guest-fold",
    feature = "null_page_check",
    feature = "tso-atomic"
))]
#[macro_export]
macro_rules! ir_mode_check {
    ($(dos)?) => {
        compile_error!(
            "this module has functions compiled through tc's IR (TC_IR), which don't do what the \
             runtime features guest-fold, null_page_check and tso-atomic add to memory accesses; \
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
            let text = format!("#[path = {this:?}]\n#[macro_use]\nmod ir_mode;\n{check}\n");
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
        const CHECK: &str = "ir_mode_check!();";
        let (ok, err) = build(None, CHECK);
        assert!(ok, "{err}");
        // A Windows program has no VGA planes to reach; a DOS one does.
        const DOS: &str = "ir_mode_check!(dos);";
        let (ok, err) = build(Some("vga_planar"), CHECK);
        assert!(ok, "{err}");
        let (ok, err) = build(None, DOS);
        assert!(ok, "{err}");
        for f in ["vga_planar", "guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(Some(f), DOS);
            assert!(!ok && err.contains("ranslate without TC_IR"), "{f}: {err}");
            // Each refusal names its own reason.
            let planes = err.contains("VGA planes of the runtime feature vga_planar");
            assert_eq!(planes, f == "vga_planar", "{f}: {err}");
        }
        for f in ["guest-fold", "null_page_check", "tso-atomic"] {
            let (ok, err) = build(Some(f), CHECK);
            assert!(!ok && err.contains("translate without TC_IR"), "{f}: {err}");
            let (ok, err) = build(Some(f), "");
            assert!(ok, "{f}, no IR functions: {err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
