//! TCIR_EXTRA_LLC, the generated build.rs's option for measurement builds (tcir_build.rs): the
//! options reach llc, they are part of the object cache key, and a build without them is the same
//! build as before.

use super::tcir_build::Config;

fn cfg() -> Config {
    Config::for_target(
        "x86_64-unknown-linux-gnu",
        "",
        "LLVM version 21.1.8-rust-1.94.1-stable\n".into(),
    )
}

#[test]
fn extra_llc_options_are_keyed_and_none_changes_nothing() {
    let plain = cfg();
    for none in ["", "  \t "] {
        let mut same = cfg();
        same.extra_llc(none);
        assert_eq!(same.llc_args, plain.llc_args);
        assert_eq!(same.opt_args, plain.opt_args);
        assert_eq!(same.key(), plain.key());
    }
    let mut aligned = cfg();
    aligned.extra_llc(" -align-all-functions=6  -align-loops=32 ");
    assert_eq!(aligned.opt_args, plain.opt_args);
    let (old, new) = aligned.llc_args.split_at(plain.llc_args.len());
    assert_eq!(old, plain.llc_args);
    assert_eq!(new, ["-align-all-functions=6", "-align-loops=32"]);
    assert_ne!(aligned.key(), plain.key());
    assert_ne!(aligned.native_sse().key(), plain.native_sse().key());
    let mut other = cfg();
    other.extra_llc("-align-all-functions=5");
    assert_ne!(other.key(), aligned.key());
    // ThinLTO has no llc run: the options are gone with the other llc arguments.
    let mut thin = cfg();
    thin.enable_thinlto();
    aligned.enable_thinlto();
    assert_eq!(aligned.key(), thin.key());
}

/// The build script itself, on one module of two functions: where llvm-nm finds the second
/// function says whether llc got the option.
#[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
#[test]
fn build_script_passes_extra_llc_options_and_keeps_the_default_build() {
    use std::{fs, path::Path, process::Command};

    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let target = "x86_64-unknown-linux-gnu";
    let root = run(Command::new("rustc").args(["--print", "sysroot"]));
    let bin = Path::new(root.trim())
        .join("lib/rustlib")
        .join(target)
        .join("bin");
    if !bin.join("opt").is_file() || !bin.join("llvm-nm").is_file() {
        eprintln!("the TCIR_EXTRA_LLC build test requires rustup llvm-tools");
        return;
    }
    let d = std::env::temp_dir().join(format!("tc-tcir-extra-llc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let out = d.join("out");
    let ir = d.join("ir");
    fs::create_dir_all(&out).unwrap();
    fs::create_dir(&ir).unwrap();
    fs::write(
        ir.join("t_1000.ll"),
        "define i32 @one() {\n  ret i32 1\n}\ndefine i32 @two() {\n  ret i32 2\n}\n",
    )
    .unwrap();
    let script = d.join("build");
    run(Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--edition=2024", "src/codegen/tcir_build.rs", "-o"])
        .arg(&script));
    let object = out.join("t_1000.o");
    // (cache hits, the object's bytes, the address of each function), after one run of the script.
    let build = |extra: Option<&str>, thin: bool| {
        let mut cmd = Command::new(&script);
        cmd.env("CARGO_MANIFEST_DIR", &d)
            .env("CARGO_PKG_NAME", "extra")
            .env("TARGET", target)
            .env("OUT_DIR", &out)
            .env("TCIR_LLVM_BIN", &bin)
            .env("CARGO_CFG_TARGET_FEATURE", "sse2")
            .env("TCIR_CACHE", "1")
            .env("TCIR_CACHE_DIR", d.join("cache"))
            .env("TCIR_LLC_JOBS", "1")
            .env("TCIR_THINLTO", if thin { "1" } else { "0" })
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("TCIR_EXTRA_LLC");
        if let Some(extra) = extra {
            cmd.env("TCIR_EXTRA_LLC", extra);
        }
        let stdout = run(&mut cmd);
        assert!(stdout.contains("cargo:rerun-if-env-changed=TCIR_EXTRA_LLC"));
        let report = fs::read_to_string(out.join("tcir-cache.txt")).unwrap();
        let hits = report
            .split(", ")
            .find_map(|part| part.strip_suffix(" cache hits"))
            .and_then(|n| n.parse::<u32>().ok());
        (stdout, hits, report)
    };
    let symbols = || {
        let listing = run(Command::new(bin.join("llvm-nm")).arg(&object));
        let at = |name: &str| {
            listing.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                let addr = u64::from_str_radix(words.next()?, 16).ok()?;
                (words.next() == Some("T") && words.next() == Some(name)).then_some(addr)
            })
        };
        (at("one"), at("two"), listing)
    };
    let on_64 = |s: &(Option<u64>, Option<u64>, String)| matches!((s.0, s.1), (Some(a), Some(b)) if a % 64 == 0 && b % 64 == 0 && a != b);

    // Without the option: compiled, and the two small functions share 64 bytes.
    let (stdout, hits, report) = build(None, false);
    assert_eq!(hits, Some(0), "{report}");
    assert!(!stdout.contains("cargo:warning=TCIR_EXTRA_LLC"));
    let plain = fs::read(&object).unwrap();
    let s = symbols();
    assert!(s.0.is_some() && s.1.is_some() && !on_64(&s), "{}", s.2);

    // With it: another key, so compiled again, and each function starts on 64 bytes.
    let (_, hits, report) = build(Some("-align-all-functions=6"), false);
    assert_eq!(hits, Some(0), "{report}");
    let s = symbols();
    assert!(on_64(&s), "{}", s.2);
    let aligned = fs::read(&object).unwrap();
    assert_ne!(aligned, plain);

    // Without it again, and with it set to nothing: the first object, from the cache.
    for none in [None, Some(""), Some(" ")] {
        let (_, hits, report) = build(none, false);
        assert_eq!(hits, Some(1), "{report}");
        assert_eq!(fs::read(&object).unwrap(), plain);
    }
    // And the aligned one is cached under its own key.
    let (_, hits, report) = build(Some("-align-all-functions=6"), false);
    assert_eq!(hits, Some(1), "{report}");
    assert_eq!(fs::read(&object).unwrap(), aligned);

    // ThinLTO runs no llc: the option is refused aloud, and only then.
    let (stdout, _, _) = build(Some("-align-all-functions=6"), true);
    assert!(stdout.contains("cargo:warning=TCIR_EXTRA_LLC is ignored with TCIR_THINLTO=1"));
    let (stdout, _, _) = build(None, true);
    assert!(!stdout.contains("cargo:warning=TCIR_EXTRA_LLC"));
    fs::remove_dir_all(&d).unwrap();
}
