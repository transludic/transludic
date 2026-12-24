//! What llc writes for a module's first guest function, by the flags a generated crate's build
//! compiles it with for x86-64, wasm32 and ARM64. For tests of the machine
//! code a lowering is meant to become.

use std::path::Path;
use std::process::Command;

/// Whether the toolchain has opt and llc (the callers skip without them, saying so).
pub(crate) fn tools(who: &str) -> bool {
    let found = crate::tests_ir::tool("opt").is_some() && crate::tests_ir::tool("llc").is_some();
    if !found {
        eprintln!("{who}: no llvm-tools in the toolchain; skipped");
    }
    found
}

/// `ll` through opt and llc with these arguments, as assembly text.
fn assembly(name: &str, ll: &str, opt_args: &[String], llc_args: &[String]) -> String {
    let (opt, llc) = (
        crate::tests_ir::tool("opt").unwrap(),
        crate::tests_ir::tool("llc").unwrap(),
    );
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("theseus-asm-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (src, bc) = (dir.join("m.ll"), dir.join("m.bc"));
    std::fs::write(&src, ll).unwrap();
    let run = |tool: &Path, c: &mut Command| {
        let o = c.output().unwrap();
        assert!(
            o.status.success(),
            "{name}: {}: {}\n{ll}",
            tool.display(),
            String::from_utf8_lossy(&o.stderr)
        );
        o.stdout
    };
    run(
        &opt,
        Command::new(&opt)
            .args(opt_args)
            .arg("-o")
            .arg(&bc)
            .arg(&src),
    );
    let asm = run(
        &llc,
        Command::new(&llc)
            .args(llc_args.iter().filter(|a| !a.starts_with("-filetype=")))
            .args(["-filetype=asm", "-o", "-"])
            .arg(&bc),
    );
    let _ = std::fs::remove_dir_all(&dir);
    String::from_utf8(asm).unwrap()
}

/// The first guest function's lines in `asm`, up to the line `end` matches.
fn body<'a>(name: &str, asm: &'a str, end: impl Fn(&str) -> bool) -> Vec<&'a str> {
    let from = asm
        .lines()
        .position(|l| l.starts_with("t_") && l.contains(':'))
        .unwrap_or_else(|| panic!("{name}: no function in\n{asm}"));
    asm.lines().skip(from + 1).take_while(|l| !end(l)).collect()
}

/// The mnemonics of the module's first guest function built for `target` with a generated
/// crate's flags for it.
fn mnemonics(name: &str, ll: &str, target: &str) -> Vec<String> {
    let cfg = crate::tests_tcexec_opt::build::Config::for_target(target, "", String::new());
    let asm = assembly(name, ll, &cfg.opt_args, &cfg.llc_args);
    body(name, &asm, |l| {
        l.starts_with(".Lfunc_end") || l.trim() == "end_function"
    })
    .into_iter()
    .filter(|l| l.starts_with('\t') && ![".", "#", "//"].iter().any(|c| l[1..].starts_with(c)))
    .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
    .collect()
}

/// x86-64's mnemonics for the module's first guest function.
pub(crate) fn host(name: &str, ll: &str) -> Vec<String> {
    mnemonics(name, ll, "x86_64-unknown-linux-gnu")
}

/// wasm32's instructions (without operands) for the module's first guest function.
pub(crate) fn wasm(name: &str, ll: &str) -> Vec<String> {
    mnemonics(name, ll, "wasm32-unknown-unknown")
}

/// ARM64's mnemonics for the module's first guest function.
pub(crate) fn arm(name: &str, ll: &str) -> Vec<String> {
    mnemonics(name, ll, "aarch64-unknown-linux-gnu")
}
