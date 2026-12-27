//! The generic module, statically (deusex-web issue 2957). tc writes two texts for some
//! functions: `t_X.ll`, which every target but x86-64 compiles (wasm32 and aarch64), and
//! `t_X.ll-x86_64`. The executed tests run on the build host, so what only another target
//! would notice is checked here, on the text of every module they load (the loaders of
//! tests_tcexec_fns.rs and tests_tcexec.rs call `check_loaded`):
//! - nothing only an x86 target compiles (inline asm, `llvm.x86.*`, x86 types and features) is
//!   in a generic text: on wasm that is a failed build in llc, far from its cause.
//!   `check_target` says which variant it loads (`expect_native`) and, when that is the
//!   x86-64 one, also checks the generic text of the same functions (`check_generic`). A test
//!   that loads modules itself may load either: the log counts its x86-64 ones;
//! - no cycle of `tail call`s among the modules loaded together. `Config::wasm_bodies` (tc
//!   tcir_build.rs) enables `+tail-call` for every module in a crate as soon as any `.ll-wasm32`
//!   exists, so `musttail` emits `return_call` there, while an ordinary `tail call` is only a
//!   hint rather than a guaranteed `return_call`: a helper that resumes in the function's general
//!   body (`@t_X_windows`) which can come back to the helper by tail calls alone is a loop on
//!   x86-64 and risks unbounded recursion on wasm;
//! - each `declare` of a runtime entry (`tcir_*`) has the signature of the runtime's function,
//!   and each function's entry, C entry and cache entry (`t_X`, `tcc_X`, `tcic_X`) the type
//!   the runtime and tc's Rust text give it. x86-64 runs a call whose declaration differs;
//!   wasm-ld replaces it with a trap;
//! - on request, llc accepts the generic module for wasm32 with the generated crate's own
//!   flags (`wasm_object`): TCGENERIC_WASM=1 the modules with instructions wasm legalizes
//!   differently (`wasm_risky`), TCGENERIC_WASM=all every module. Without it (the default) no
//!   module is compiled for wasm32 and nothing is said of how one would compile: a test whose
//!   module TCGENERIC_WASM=1 would compile says on stderr that it wasn't.
//!
//! TCIR_LLVM_BIN=<dir>: that opt and llc (the product's wasm is built by the nightly
//! toolchain's) instead of the test toolchain's. TCGENERIC_LOG=<file>: a line for each module
//! checked and each kind of tail call in it. TCGENERIC_KEEP=<dir>: the modules' texts.
//! TCGENERIC_SOFT=1: findings go to the log (`FAIL`) and the tests carry on.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::tests_tcexec_fns::EXTERNS;
use crate::tests_tcexec_opt::build;

/// The lines of `ll` that only an x86 target compiles.
pub(crate) fn x86_only(ll: &str) -> Vec<&str> {
    const MARKS: [&str; 10] = [
        // The bodies that take the registers in host registers (calls.rs).
        "x86_regcallcc ",
        "llvm.x86.",
        " asm \"",
        " asm sideeffect ",
        " asm alignstack ",
        " asm inteldialect ",
        "x86_fp80",
        "x86_mmx",
        "\"target-features\"",
        "\"target-cpu\"",
    ];
    ll.lines()
        .filter(|l| {
            let l = l.trim_start();
            !l.starts_with(';')
                && (l.starts_with("module asm") || MARKS.iter().any(|m| l.contains(m)))
        })
        .collect()
}

/// Whether only x86-64 compiles `ll`: its text says so, or its first line does.
fn x86_64_variant(ll: &str) -> bool {
    ll.starts_with(crate::llvm::PLAIN_VARIANT) || !x86_only(ll).is_empty()
}

/// A global's name at the start of `s` (after its `@`).
fn global(s: &str) -> &str {
    let len = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '$'))
        .unwrap_or(s.len());
    &s[..len]
}

/// The `tail call` edges of the modules loaded together: definer -> the functions it tail
/// calls (also `musttail`; a call through a pointer has no name and is no edge). A function
/// with internal linkage is `<module's index>:<name>`, any other its name.
pub(crate) fn tail_edges(modules: &[&str]) -> BTreeMap<String, BTreeSet<String>> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (k, ll) in modules.iter().enumerate() {
        let local: BTreeSet<&str> = ll
            .lines()
            .filter_map(|l| l.strip_prefix("define "))
            .filter(|l| l.starts_with("internal ") || l.starts_with("private "))
            .filter_map(|l| l.find('@').map(|i| global(&l[i + 1..])))
            .collect();
        let id = |f: &str| match local.contains(f) {
            true => format!("{k}:{f}"),
            false => f.to_string(),
        };
        let mut me = None;
        for line in ll.lines() {
            if let Some(rest) = line.strip_prefix("define ") {
                me = rest.find('@').map(|i| id(global(&rest[i + 1..])));
                if let Some(f) = &me {
                    edges.entry(f.clone()).or_default();
                }
                continue;
            }
            if line == "}" {
                me = None;
                continue;
            }
            let Some(f) = &me else { continue };
            for mark in ["tail call ", "musttail call "] {
                for (i, _) in line.match_indices(mark) {
                    let rest = &line[i + mark.len()..];
                    // The callee is the last global before the argument list.
                    let Some(open) = rest.find('(') else { continue };
                    if let Some(at) = rest[..open].rfind('@') {
                        let to = id(global(&rest[at + 1..]));
                        edges.entry(f.clone()).or_default().insert(to);
                    }
                }
            }
        }
    }
    edges
}

/// A cycle among `tail_edges`, as the functions on it (the first again at the end), or None.
pub(crate) fn tail_cycle(modules: &[&str]) -> Option<Vec<String>> {
    let edges = tail_edges(modules);
    // 0 unseen, 1 on the path, 2 done.
    let mut state: BTreeMap<&str, u8> = BTreeMap::new();
    fn visit<'a>(
        f: &'a str,
        edges: &'a BTreeMap<String, BTreeSet<String>>,
        state: &mut BTreeMap<&'a str, u8>,
        path: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match state.get(f).copied().unwrap_or(0) {
            1 => {
                let from = path.iter().position(|p| *p == f).unwrap_or(0);
                let mut cycle: Vec<String> = path[from..].iter().map(|s| s.to_string()).collect();
                cycle.push(f.to_string());
                return Some(cycle);
            }
            2 => return None,
            _ => {}
        }
        state.insert(f, 1);
        path.push(f);
        for to in edges.get(f).into_iter().flatten() {
            if let Some(c) = visit(to, edges, state, path) {
                return Some(c);
            }
        }
        path.pop();
        state.insert(f, 2);
        None
    }
    edges
        .keys()
        .find_map(|f| visit(f, &edges, &mut state, &mut Vec::new()))
}

/// A function's name with its address left out: `t_401000_windows` is `t_X_windows`,
/// `1:t_401000_ret` is `t_X_ret`.
fn kind(f: &str) -> String {
    let f = f.split_once(':').map_or(f, |(_, name)| name);
    for prefix in ["t_", "tcc_", "tcic_"] {
        if let Some(rest) = f.strip_prefix(prefix) {
            let hex = rest
                .find(|c: char| !c.is_ascii_hexdigit())
                .unwrap_or(rest.len());
            if hex > 0 {
                return format!("{prefix}X{}", &rest[hex..]);
            }
        }
    }
    f.to_string()
}

/// An LLVM type as the runtime's C entries take and return it.
pub(crate) trait Ll {
    const LL: &'static str;
}
macro_rules! ll {
    ($($t:ty => $s:literal),* $(,)?) => { $(impl Ll for $t { const LL: &'static str = $s; })* };
}
ll!(() => "void", u32 => "i32", i32 => "i32", u64 => "i64", i64 => "i64", f64 => "double",
    f32 => "float", *mut u8 => "ptr", *const u8 => "ptr",
    unsafe extern "C-unwind" fn(*mut u8, u32) -> u32 => "ptr");

/// A C entry's signature in LLVM's types: what it returns, what it takes.
pub(crate) trait Sig {
    fn sig() -> (&'static str, Vec<&'static str>);
}
// The four kinds of C entry (macro_rules can't splice a qualifier list before `fn(..)`).
macro_rules! sigs {
    ($($a:ident),*) => {
        impl<R: Ll, $($a: Ll),*> Sig for extern "C" fn($($a),*) -> R {
            fn sig() -> (&'static str, Vec<&'static str>) { (R::LL, vec![$($a::LL),*]) }
        }
        impl<R: Ll, $($a: Ll),*> Sig for unsafe extern "C" fn($($a),*) -> R {
            fn sig() -> (&'static str, Vec<&'static str>) { (R::LL, vec![$($a::LL),*]) }
        }
        impl<R: Ll, $($a: Ll),*> Sig for extern "C-unwind" fn($($a),*) -> R {
            fn sig() -> (&'static str, Vec<&'static str>) { (R::LL, vec![$($a::LL),*]) }
        }
        impl<R: Ll, $($a: Ll),*> Sig for unsafe extern "C-unwind" fn($($a),*) -> R {
            fn sig() -> (&'static str, Vec<&'static str>) { (R::LL, vec![$($a::LL),*]) }
        }
    };
}
sigs!();
sigs!(A);
sigs!(A, B);
sigs!(A, B, C);
sigs!(A, B, C, D);
sigs!(A, B, C, D, E);

fn sig_of<F: Sig>(_: F) -> (&'static str, Vec<&'static str>) {
    F::sig()
}

/// The runtime's C entries compiled code may call, each with the signature of the function
/// itself (a change to one there changes this, or stops it compiling).
pub(crate) fn runtime_sigs() -> BTreeMap<&'static str, (&'static str, Vec<&'static str>)> {
    use runtime::tcir as t;
    // By kind and number of arguments: `c` extern "C", `uc` unsafe extern "C", `cu` and `ucu`
    // the "C-unwind" ones.
    macro_rules! e {
        (c $f:path, $($u:tt)*) => { sig_of($f as extern "C" fn($($u)*) -> _) };
        (uc $f:path, $($u:tt)*) => { sig_of($f as unsafe extern "C" fn($($u)*) -> _) };
        (ucu $f:path, $($u:tt)*) => { sig_of($f as unsafe extern "C-unwind" fn($($u)*) -> _) };
    }
    let mut m = BTreeMap::from([
        ("tcir_recursion_room", e!(uc t::tcir_recursion_room, _)),
        (
            "tcir_call_skipped",
            e!(ucu t::tcir_call_skipped, _, _, _, _),
        ),
        ("tcir_call_nested", e!(ucu t::tcir_call_nested, _, _, _, _)),
        ("tcir_finish", e!(ucu t::tcir_finish, _, _, _)),
        ("tcir_spin", e!(c t::tcir_spin,)),
        ("tcir_safepoint", e!(c t::tcir_safepoint,)),
        ("tcir_rdtsc", e!(c t::tcir_rdtsc,)),
        ("tcir_rcpss", e!(c t::tcir_rcpss, _)),
        ("tcir_rsqrtss", e!(c t::tcir_rsqrtss, _)),
        ("tcir_f2xm1", e!(c t::tcir_f2xm1, _)),
        ("tcir_fist", e!(c t::tcir_fist, _, _, _)),
        ("tcir_fscale", e!(c t::tcir_fscale, _, _)),
        ("tcir_fyl2x", e!(c t::tcir_fyl2x, _, _)),
        ("tcir_fyl2xp1", e!(c t::tcir_fyl2xp1, _, _)),
        ("tcir_fprem", e!(c t::tcir_fprem, _, _, _)),
        ("tcir_fprem_cc", e!(c t::tcir_fprem_cc, _, _, _)),
        ("tcir_x87", e!(c t::tcir_x87, _, _, _, _)),
        ("tcir_ldmxcsr", e!(uc t::tcir_ldmxcsr, _, _)),
        ("tcir_stmxcsr", e!(uc t::tcir_stmxcsr, _)),
        ("tcir_fpu_image", e!(ucu t::tcir_fpu_image, _, _, _)),
        (
            "tcir_divide_error",
            e!(ucu t::tcir_divide_error, _, _, _, _, _),
        ),
        ("tcir_trap", e!(ucu t::tcir_trap, _, _)),
        (
            "tcir_ret_flags_trap",
            e!(ucu t::tcir_ret_flags_trap, _, _, _),
        ),
        ("tcir_attention", e!(ucu t::tcir_attention, _, _)),
        ("tcir_left", e!(ucu t::tcir_left, _, _)),
        ("tcir_builtin", e!(ucu t::tcir_builtin, _, _)),
        ("tcir_call", e!(ucu t::tcir_call, _, _)),
        ("tcir_jump", e!(ucu t::tcir_jump, _, _)),
        ("tcir_ret_dispatch", e!(ucu t::tcir_ret_dispatch, _, _)),
        ("tcir_leave", e!(ucu t::tcir_leave, _, _, _)),
        ("tcir_xchg", e!(ucu t::tcir_xchg, _, _, _, _)),
        ("tcir_maskmov", e!(ucu t::tcir_maskmov, _, _, _, _)),
        ("tcir_rep_movs", e!(ucu t::tcir_rep_movs, _, _, _)),
        ("tcir_rep_stos", e!(ucu t::tcir_rep_stos, _, _)),
        ("tcir_dispatch", e!(ucu t::tcir_dispatch, _, _)),
        ("tcir_locked", e!(ucu t::tcir_locked, _, _, _, _, _)),
        ("tcir_cmpxchg", e!(ucu t::tcir_cmpxchg, _, _, _, _, _)),
        ("tcir_cmpxchg8b", e!(ucu t::tcir_cmpxchg8b, _, _, _, _)),
        ("tcir_cov_tick", e!(c runtime::tcir_cov_tick, _)),
        ("tcir_port_in", e!(c t::tcir_port_in, _)),
        ("tcir_bcd", e!(c runtime::tcir_bcd, _, _, _, _)),
        ("tcir_dos", e!(ucu runtime::tcir_dos::tcir_dos, _, _, _, _)),
        ("tcir_entry_hook", e!(ucu t::tcir_entry_hook, _, _)),
        (
            "tcir_real_divide_error",
            e!(ucu runtime::tcir_real::tcir_real_divide_error, _, _, _, _, _),
        ),
        (
            "tcir_real_hlt",
            e!(ucu runtime::tcir_real::tcir_real_hlt, _, _),
        ),
        (
            "tcir_real_in",
            e!(ucu runtime::tcir_real::tcir_real_in, _, _, _),
        ),
        (
            "tcir_real_int",
            e!(ucu runtime::tcir_real::tcir_real_int, _, _, _),
        ),
        (
            "tcir_real_out",
            e!(ucu runtime::tcir_real::tcir_real_out, _, _, _, _),
        ),
        (
            "tcir_real_serve",
            e!(ucu runtime::tcir_real::tcir_real_serve, _),
        ),
        (
            "tcir_real_str_io",
            e!(ucu runtime::tcir_real::tcir_real_str_io, _, _),
        ),
        (
            "tcir_vga_read_1",
            e!(ucu runtime::tcir_dos::tcir_vga_read_1, _, _),
        ),
        (
            "tcir_vga_read_2",
            e!(ucu runtime::tcir_dos::tcir_vga_read_2, _, _),
        ),
        (
            "tcir_vga_read_4",
            e!(ucu runtime::tcir_dos::tcir_vga_read_4, _, _),
        ),
        (
            "tcir_vga_write_1",
            e!(ucu runtime::tcir_dos::tcir_vga_write_1, _, _, _),
        ),
        (
            "tcir_vga_write_2",
            e!(ucu runtime::tcir_dos::tcir_vga_write_2, _, _, _),
        ),
        (
            "tcir_vga_write_4",
            e!(ucu runtime::tcir_dos::tcir_vga_write_4, _, _, _),
        ),
    ]);
    m
}

/// The `declare`s of runtime entries (`@tcir_*` functions) in `ll`: name, return type, the
/// parameters' types.
pub(crate) fn runtime_declares(ll: &str) -> Vec<(&str, &str, Vec<&str>)> {
    let mut found = Vec::new();
    for line in ll.lines() {
        let Some(rest) = line.strip_prefix("declare ") else {
            continue;
        };
        let Some(at) = rest.find("@tcir_") else {
            continue;
        };
        let name = global(&rest[at + 1..]);
        let Some(args) = rest[at + 1 + name.len()..].strip_prefix('(') else {
            continue;
        };
        let Some(close) = args.find(')') else {
            continue;
        };
        // The type is each parameter's first word (attributes may follow it).
        let params = args[..close]
            .split(',')
            .filter_map(|p| p.split_whitespace().next())
            .collect();
        // The return type is the last word before the name (linkage and attributes come first).
        let ret = rest[..at].split_whitespace().last().unwrap_or_default();
        found.push((name, ret, params));
    }
    found
}

/// What differs between `ll`'s declarations of runtime entries and the runtime's functions.
pub(crate) fn declare_mismatches(ll: &str) -> Vec<String> {
    let sigs = runtime_sigs();
    let mut bad = Vec::new();
    for (name, ret, params) in runtime_declares(ll) {
        bad.extend(crate::helpers::row(name).err());
        match sigs.get(name) {
            None => bad.push(format!(
                "{name}: declared, but not in tests_tcgeneric.rs runtime_sigs (add it there)"
            )),
            Some((r, p)) if *r != ret || *p != params => bad.push(format!(
                "{name}: declared {ret} ({}), the runtime's is {r} ({})",
                params.join(", "),
                p.join(", ")
            )),
            _ => {}
        }
    }
    bad
}

/// What differs between the entries `ll` defines or declares (`t_X`, `tcc_X`, `tcic_X`) and
/// their types: the runtime's `TFn`, and the C and cache entries tc's Rust text defines
/// (tc tcir.rs: `tcc_X(st: *mut u8, entry: u32) -> u32`, `tcic_X(st: *mut u8) -> u32`).
pub(crate) fn entry_mismatches(ll: &str) -> Vec<String> {
    let tfn = <runtime::tcir::TFn as Sig>::sig();
    let tcc = <unsafe extern "C-unwind" fn(*mut u8, u32) -> u32 as Sig>::sig();
    let tcic = <extern "C" fn(*mut u8) -> u32 as Sig>::sig();
    let mut bad = Vec::new();
    for line in ll.lines() {
        let Some(rest) = line
            .strip_prefix("define ")
            .or_else(|| line.strip_prefix("declare "))
        else {
            continue;
        };
        let Some(at) = rest.find('@') else { continue };
        // A private copy (llvm.rs: an inlined leaf, a helper) has a type of its own.
        if (rest[..at].split_whitespace()).any(|w| w == "internal" || w == "private") {
            continue;
        }
        let name = global(&rest[at + 1..]);
        let want = match &*kind(name) {
            "t_X" => &tfn,
            "tcc_X" => &tcc,
            "tcic_X" => &tcic,
            _ => continue,
        };
        let Some(args) = rest[at + 1 + name.len()..].strip_prefix('(') else {
            continue;
        };
        let Some(close) = args.find(')') else {
            continue;
        };
        let params: Vec<&str> = args[..close]
            .split(',')
            .filter_map(|p| p.split_whitespace().next())
            .collect();
        let ret = rest[..at].split_whitespace().last().unwrap_or_default();
        if (ret, &params) != (want.0, &want.1) {
            bad.push(format!(
                "{name}: {ret} ({}), its type is {} ({})",
                params.join(", "),
                want.0,
                want.1.join(", ")
            ));
        }
    }
    bad
}

/// TCGENERIC_LOG=<file>: `<test>\t<what>` lines.
fn note(name: &str, what: &str) {
    use std::io::Write;
    let Some(path) = std::env::var_os("TCGENERIC_LOG") else {
        return;
    };
    let line = format!("{name}\t{what}\n");
    // One write of a whole line to a file opened for append: lines of parallel tests don't mix.
    let f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    f.and_then(|mut f| f.write_all(line.as_bytes()))
        .expect("TCGENERIC_LOG");
}

/// Whether `ll` has an instruction wasm32 legalizes or lowers unlike x86-64: a vector wider
/// than v128, fused multiply-add (a library call without relaxed SIMD), atomics, a saturating
/// vector conversion, the bit-exact float intrinsics, a wide integer, a tail call. Such a
/// module is compiled for wasm32 in a test run with TCGENERIC_WASM=1. Declarations don't count
/// (every module starts with llvm.rs HEADER's).
pub(crate) fn wasm_risky(ll: &str) -> bool {
    const MARKS: [&str; 16] = [
        "<4 x double>",
        "<8 x i32>",
        "<8 x float>",
        "<16 x i16>",
        "<32 x i8>",
        "@llvm.fma.",
        "@llvm.canonicalize.",
        "@llvm.roundeven.",
        " atomicrmw ",
        " cmpxchg ",
        " load atomic ",
        " store atomic ",
        " fence ",
        ".sat.v",
        " i128 ",
        " musttail call ",
    ];
    ll.lines()
        .filter(|l| !l.starts_with("declare ") && !l.trim_start().starts_with(';'))
        .any(|l| MARKS.iter().any(|m| l.contains(m)))
}

fn llvm_tool(name: &str) -> Option<PathBuf> {
    match std::env::var_os("TCIR_LLVM_BIN") {
        Some(dir) => {
            let p = Path::new(&dir).join(name);
            assert!(p.exists(), "TCIR_LLVM_BIN: no {}", p.display());
            Some(p)
        }
        None => crate::tests_ir::tool(name),
    }
}

/// `ll` through opt and llc for wasm32 with the generated crate's flags (tc tcir_build.rs
/// `Config::for_target`), into `obj`, as text if it is a `.s`. Err: what the tool said; Ok(false): no llvm-tools.
pub(crate) fn wasm_object(ll: &str, obj: &Path) -> Result<bool, String> {
    let (Some(opt), Some(llc)) = (llvm_tool("opt"), llvm_tool("llc")) else {
        return Ok(false);
    };
    let mut cfg = build::Config::for_target("wasm32-unknown-unknown", "", String::new());
    cfg.wasm_bodies();
    if obj.extension().is_some_and(|e| e == "s") {
        cfg.llc_args.push("-filetype=asm".into());
        cfg.llc_args.retain(|a| a != "-filetype=obj");
    }
    let src = obj.with_extension("ll");
    let bc = obj.with_extension("bc");
    std::fs::write(&src, ll).map_err(|e| format!("{}: {e}", src.display()))?;
    let run = |c: &mut std::process::Command, what: &str| {
        let o = c.output().map_err(|e| format!("{what}: {e}"))?;
        let err = String::from_utf8_lossy(&o.stderr);
        // A warning is a failure too: llc only warns about a feature the target doesn't have.
        if !o.status.success() || !err.trim().is_empty() {
            return Err(format!("{what} (wasm32): {}", err.trim()));
        }
        Ok(())
    };
    run(
        std::process::Command::new(opt)
            .args(&cfg.opt_args)
            .arg("-o")
            .arg(&bc)
            .arg(&src),
        "opt",
    )?;
    run(
        std::process::Command::new(llc)
            .args(&cfg.llc_args)
            .arg("-o")
            .arg(obj)
            .arg(&bc),
        "llc",
    )?;
    Ok(true)
}

/// The wasm code of `ll`, a line each (`wasm_object`); None without llvm-tools.
pub(crate) fn wasm_code(ll: &str) -> Option<Vec<String>> {
    let dir = scratch();
    let s = dir.join("m.s");
    let done = wasm_object(ll, &s).unwrap();
    let text = done.then(|| std::fs::read_to_string(&s).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    let line = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    text.map(|t| t.lines().map(line).collect())
}

/// TCGENERIC_WASM: which generic modules are compiled for wasm32.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Wasm {
    /// Not set, or anything but the two below: none.
    Off,
    /// `1`: the ones `wasm_risky` names.
    Risky,
    /// `all`.
    All,
}

fn wasm_mode() -> Wasm {
    static MODE: std::sync::OnceLock<Wasm> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("TCGENERIC_WASM").as_deref() {
        Ok("1") => Wasm::Risky,
        Ok("all") => Wasm::All,
        _ => Wasm::Off,
    })
}

thread_local! {
    /// Whether this thread (a test) has said that its modules aren't compiled for wasm32.
    static SAID_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Says once per test, on stderr, that TCGENERIC_WASM is off and `name`'s module wasn't
/// compiled for wasm32.
fn say_off(name: &str) {
    if !SAID_OFF.replace(true) {
        eprintln!(
            "{name}: no wasm32 opt and llc of the generic modules (TCGENERIC_WASM=1 runs them); only their text was checked"
        );
    }
}

/// A directory of this process's own, for one check's files.
fn scratch() -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "theseus-tcgeneric-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A generic text (what wasm32 and aarch64 compile): nothing x86-only in it, and with
/// TCGENERIC_WASM llc takes it for wasm32 (see the module's text). Returns what was done, for
/// the log.
pub(crate) fn check_text(name: &str, ll: &str) -> &'static str {
    if let Some(line) = x86_only(ll).first() {
        fail(
            name,
            format!(
                "x86-only in a generic module (wasm32 can't compile it): {}",
                line.trim()
            ),
        );
        return "FAILED";
    }
    let risky = wasm_risky(ll);
    match wasm_mode() {
        Wasm::Off if risky => {
            say_off(name);
            return "generic, wasm32 llc off";
        }
        Wasm::Risky if risky => {}
        Wasm::All => {}
        Wasm::Off | Wasm::Risky => return "generic",
    }
    let dir = scratch();
    let r = wasm_object(ll, &dir.join("m.o"));
    let _ = std::fs::remove_dir_all(&dir);
    match r {
        Ok(true) => "generic, wasm32 llc",
        Ok(false) => {
            eprintln!("{name}: no llvm-tools in the toolchain; wasm32 llc skipped");
            "generic"
        }
        Err(e) => {
            fail(name, e);
            "FAILED"
        }
    }
}

thread_local! {
    /// What `check_target` said of this thread's next load (`expect_native`).
    static NATIVE_NEXT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `check_target` before its load: whether the module is the x86-64 variant, which may hold
/// x86-only text (the next `check_loaded` on this thread takes the answer). Its generic
/// module must hold none.
pub(crate) fn expect_native(native: bool) {
    NATIVE_NEXT.set(Some(native));
}

/// A finding: the test fails. TCGENERIC_SOFT=1 only logs it (`FAIL`), to see every finding of
/// a run at once.
fn fail(name: &str, what: String) {
    if std::env::var_os("TCGENERIC_SOFT").is_some() {
        return note(name, &format!("FAIL\t{}", what.replace('\n', " | ")));
    }
    panic!("{name}: {what}");
}

/// The modules a test loads together: no cycle of tail calls among them, their declarations
/// of runtime entries and their own entries have the runtime's types, and `check_text` for
/// each generic one. `check_target` says which variant it loads. A test that loads modules
/// itself (`module_tc_linked`'s) may load either: one with x86-only text is its x86-64
/// variant, counted in the log.
pub(crate) fn check_loaded(name: &str, modules: &[&str]) {
    let native = NATIVE_NEXT.replace(None);
    if let Some(dir) = std::env::var_os("TCGENERIC_KEEP") {
        let dir = scratch_in(Path::new(&dir), name);
        for (k, ll) in modules.iter().enumerate() {
            std::fs::write(dir.join(format!("m{k}.ll")), ll).unwrap();
        }
    }
    // Bodies jump to each other with `musttail`, a jump on every target. So does an x86-64
    // variant's chunk to its sibling (llvm_chunk.rs), which no wasm module has: there it returns
    // to the trampoline (tests_tcexec_chunks.rs tc_chunk_loop_returns_on_wasm).
    let bodies = modules.iter().any(|ll| ll.contains(" @tr_"));
    let calls: Vec<String> = (modules.iter())
        .map(|ll| match native == Some(true) || x86_64_variant(ll) {
            true => ll.replace(" musttail call ", " call "),
            false => ll.to_string(),
        })
        .collect();
    let calls: Vec<&str> = calls.iter().map(|ll| &**ll).collect();
    if let Some(cycle) = tail_cycle(&calls).filter(|_| !bodies) {
        fail(
            name,
            format!(
                "a cycle of tail calls, which wasm runs as unbounded recursion: {}",
                cycle.join(" -> ")
            ),
        );
    }
    for (from, to) in tail_edges(modules)
        .iter()
        .flat_map(|(f, tos)| tos.iter().map(move |t| (kind(f), kind(t))))
        .collect::<BTreeSet<_>>()
    {
        note(name, &format!("tail\t{from} -> {to}"));
    }
    for ll in modules {
        let mut bad = declare_mismatches(ll);
        bad.extend(entry_mismatches(ll));
        if !bad.is_empty() {
            fail(name, bad.join("; "));
        }
        let x86 = !x86_only(ll).is_empty();
        let what = match (native, x86) {
            (Some(true), true) => "native",
            (Some(true), false) => "native, nothing x86-only",
            (None, true) => "native (the test's own load)",
            (Some(false), _) | (None, false) => check_text(name, ll),
        };
        note(name, &format!("module\t{what}"));
    }
}

/// `<dir>/<name>-<pid>-<n>`, made.
fn scratch_in(dir: &Path, name: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let d = dir.join(format!(
        "{safe}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `check_target`'s generic text when it loads the x86-64 variant.
pub(crate) fn check_generic(name: &str, ll: &str) {
    let what = check_text(name, ll);
    note(name, &format!("module\t{what} (beside the native one)"));
}

/// llvm.rs `module_tc_linked` as it writes each variant of a module: the generic one, which
/// every target but x86-64 compiles, holds no x86-only text. A test that goes on to load only
/// the x86-64 variant has the other checked here.
pub(crate) fn written(native: bool, ll: &str) {
    if let (false, Some(line)) = (native, x86_only(ll).first()) {
        fail(
            "module_tc_linked",
            format!(
                "x86-only in the generic variant (wasm32 can't compile it): {}",
                line.trim()
            ),
        );
    }
}

#[test]
fn a_written_generic_variant_with_x86_only_text_fails() {
    let generic = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  ret i64 0\n}\n";
    let native = format!("{generic}declare i32 @llvm.x86.sse.cvtss2si(<4 x float>)\n");
    written(false, generic);
    written(true, generic);
    written(true, &native);
    // TCGENERIC_SOFT (a run that logs every finding) logs this one too and doesn't panic.
    let soft = std::env::var_os("TCGENERIC_SOFT").is_some();
    let r = std::panic::catch_unwind(|| written(false, &native));
    assert_eq!(r.is_err(), !soft);
}

#[test]
fn x86_only_text_is_found() {
    let generic = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %a = fadd double %x, %y\n  ; asm \"comment\"\n  ret i64 0\n}\n";
    assert!(x86_only(generic).is_empty());
    for line in [
        "  %r = call double asm \"addsd $2, $0\", \"=x,0,x\"(double %a, double %b)",
        "  %r = call i32 @llvm.x86.sse2.cvttsd2si(<2 x double> %v)",
        "declare i32 @llvm.x86.sse.cvtss2si(<4 x float>)",
        "  call void asm sideeffect \"pause\", \"\"()",
        "module asm \".globl x\"",
        "  %x = fpext double %a to x86_fp80",
        "attributes #0 = { \"target-features\"=\"+sse4.1\" }",
    ] {
        let ll = format!("{generic}{line}\n");
        assert_eq!(x86_only(&ll), [line], "{line}");
    }
}

#[test]
fn tail_call_cycles_are_found() {
    // An entry forwarding to its variant, and a helper resuming in the general body: no cycle.
    let ok = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %r = tail call i64 @t_1000_ret(ptr %st, ptr %mem, i32 %pc_in, i64 -1)\n  ret i64 %r\n}\ndefine i64 @t_1000_ret(ptr %st, ptr %mem, i32 %pc_in, i64 %d) {\nother:\n  %ret = tail call i64 @t_1000_windows(ptr %st, ptr %mem, i32 %pc_in)\n  ret i64 %ret\n}\ndefine internal i64 @t_1000_windows(ptr %st, ptr %mem, i32 %pc_in) {\n  %c = call i32 @tcc_2000(ptr %st, i32 8192)\n  %f = tail call i64 %fp(ptr %st)\n  ret i64 0\n}\n";
    assert_eq!(tail_cycle(&[ok]), None);
    let edges = tail_edges(&[ok]);
    assert_eq!(
        edges["t_1000_ret"].iter().collect::<Vec<_>>(),
        ["0:t_1000_windows"]
    );
    assert!(edges["0:t_1000_windows"].is_empty());
    // The general body tail calls a helper that resumes in the general body.
    let cycle = ok.replace(
        "  %c = call i32 @tcc_2000(ptr %st, i32 8192)",
        "  %h = tail call i64 @t_1000_fixed(ptr %st, ptr %mem)\n  ret i64 %h\n}\ndefine internal i64 @t_1000_fixed(ptr %st, ptr %mem) {\n  %r = tail call i64 @t_1000_windows(ptr %st, ptr %mem, i32 4100)",
    );
    assert_eq!(
        tail_cycle(&[&cycle]).unwrap(),
        ["0:t_1000_fixed", "0:t_1000_windows", "0:t_1000_fixed"]
    );
    // Across two modules loaded together, each one's half alone being no cycle.
    let a = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %r = tail call i64 @t_2000(ptr %st, ptr %mem, i32 0)\n  ret i64 %r\n}\n";
    let b = a
        .replace("@t_2000", "@t_3000")
        .replace("@t_1000", "@t_2000")
        .replace("@t_3000", "@t_1000");
    assert_eq!(tail_cycle(&[a]), None);
    assert_eq!(tail_cycle(&[&b]), None);
    assert_eq!(
        tail_cycle(&[a, &b]).unwrap(),
        ["t_1000", "t_2000", "t_1000"]
    );
    // An internal function of the same name in each module is two functions.
    let own = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %r = tail call i64 @t_1000_ret(ptr %st)\n  ret i64 %r\n}\ndefine internal i64 @t_1000_ret(ptr %st) {\n  ret i64 0\n}\n";
    let other = "define internal i64 @t_1000_ret(ptr %st) {\n  %r = tail call i64 @t_1000(ptr %st, ptr null, i32 0)\n  ret i64 %r\n}\n";
    assert_eq!(tail_cycle(&[own, other]), None);
    assert_eq!(kind("1:t_401000_ret"), "t_X_ret");
    assert_eq!(kind("tcc_4010a0"), "tcc_X");
    assert_eq!(kind("tcir_finish"), "tcir_finish");
    // A function that tail calls itself.
    let own = "define i64 @t_1000_recur(ptr %st, ptr %mem, i64 %d) {\n  %r = musttail call i64 @t_1000_recur(ptr %st, ptr %mem, i64 %d)\n  ret i64 %r\n}\n";
    assert_eq!(
        tail_cycle(&[own]).unwrap(),
        ["t_1000_recur", "t_1000_recur"]
    );
}

/// A cycle of chunk jumps is one of jumps in the x86-64 variant, and refused in a module for
/// every target.
#[test]
fn chunk_jumps_may_cycle_only_on_x86_64() {
    // TCGENERIC_SOFT logs a finding and doesn't panic.
    if std::env::var_os("TCGENERIC_SOFT").is_some() {
        return;
    }
    let jump = |from: &str, to: &str| {
        format!(
            "define i64 @t_{from}(ptr %st, ptr %mem, i32 %pc_in) {{\n  %r = musttail call i64 @t_{to}(ptr %st, ptr %mem, i32 0)\n  ret i64 %r\n}}\n"
        )
    };
    let (a, b) = (jump("1000", "1010"), jump("1010", "1000"));
    let mark = |ll: &str| format!("{}{ll}", crate::llvm::PLAIN_VARIANT);
    check_loaded("chunk_cycle", &[&mark(&a), &mark(&b)]);
    let generic = || check_loaded("chunk_cycle", &[&a, &b]);
    assert!(std::panic::catch_unwind(generic).is_err());
}

/// The table the executed tests' stubs are made from (tests_tcexec_fns.rs EXTERNS) and the
/// emitter's fixed declarations (llvm.rs HEADER) have the runtime's own signatures: natively a
/// stub that forwards with other types still runs, and the test passes.
#[test]
fn declared_runtime_entries_have_the_runtimes_signatures() {
    let sigs = runtime_sigs();
    for (name, ret, params) in EXTERNS {
        let (r, p) = sigs
            .get(name)
            .unwrap_or_else(|| panic!("{name}: in EXTERNS, not in runtime_sigs"));
        assert_eq!((r, &p[..]), (ret, &params[..]), "{name}");
    }
    assert_eq!(declare_mismatches(crate::llvm::HEADER), [] as [String; 0]);
    // The check itself: a wrong parameter, a wrong return type, an entry it doesn't know.
    let bad = declare_mismatches(
        "declare i32 @tcir_rcpss(i64)\ndeclare void @tcir_rdtsc()\ndeclare i32 @tcir_new(ptr)\ndeclare i32 @tcir_finish(ptr, i32, i64) cold\ndeclare double @tcir_x87(i32 noundef, i32, double, double)\n",
    );
    assert_eq!(bad.len(), 4, "{bad:?}");
    assert!(bad[0].starts_with("tcir_rcpss: declared i32 (i64), the runtime's is i32 (i32)"));
    assert!(bad[1].starts_with("tcir_rdtsc: declared void (), the runtime's is i64 ()"));
    assert!(bad[2].starts_with("tcir_new has no row in"));
    assert!(bad[3].starts_with("tcir_new: declared, but not in"));
}

/// A function's entry is called through the runtime's `TFn`, and tc's Rust text defines its C
/// entry and its cache entry: a module that gives one another type is found.
#[test]
fn entry_types_are_checked() {
    let ok = "define i64 @t_401000(ptr %st, ptr %mem, i32 %pc_in) #0 {\ndefine internal i64 @t_401000_ret(ptr %st, ptr %mem, i32 %pc_in, i64 %d) {\ndeclare i32 @tcc_4010a0(ptr, i32)\ndeclare i32 @tcic_4010b0(ptr) nounwind memory(read)\ndefine dso_local i64 @t_402000(ptr noalias %st, ptr %mem, i32 %pc_in) {\n";
    assert_eq!(entry_mismatches(ok), [] as [String; 0]);
    let bad = entry_mismatches(
        "define i64 @t_401000(ptr %st, i32 %pc_in) {\ndeclare i64 @tcc_4010a0(ptr, i32)\ndeclare i32 @tcic_4010b0(ptr, i32)\n",
    );
    assert_eq!(
        bad,
        [
            "t_401000: i64 (ptr, i32), its type is i64 (ptr, ptr, i32)",
            "tcc_4010a0: i64 (ptr, i32), its type is i32 (ptr, i32)",
            "tcic_4010b0: i32 (ptr, i32), its type is i32 (ptr)",
        ]
    );
}

/// llvm.rs `module_tc_linked`: a module's text for wasm alone (`Indirect::wasm`) is the one for
/// every target with the shared words' loads made plain, at every place that reads one, and
/// nothing else.
pub(crate) fn wasm_loads(ll: &str, wasm: &str) {
    use crate::llvm::{Shared, shared_load};
    let mut expected = ll.to_owned();
    for word in [Shared::MaxDepth, Shared::Requests, Shared::Parallel] {
        expected = expected.replace(shared_load(word, false), shared_load(word, true));
    }
    if let Some((a, b)) = expected.lines().zip(wasm.lines()).find(|(a, b)| a != b) {
        fail(
            "module_tc_linked",
            format!("the text for wasm has\n{b}\nfor\n{a}"),
        );
    }
    let left = wasm
        .lines()
        .find(|l| l.contains(" = load atomic ") && l.contains("ptr @tcir_"));
    if expected.len() != wasm.len() || left.is_some() {
        fail(
            "module_tc_linked",
            format!("the text for wasm differs, or loads a runtime word atomically: {left:?}"),
        );
    }
}

/// llc compiles what wasm legalizes differently, with the generated crate's flags, and
/// refuses what it can't select: the check `check_generic` applies to the tests' modules with
/// TCGENERIC_WASM. Without it this test compiles nothing either, says so, and checks only
/// which texts would be compiled.
#[test]
fn wasm32_llc_takes_the_wide_forms() {
    let ll = "declare double @llvm.fma.f64(double, double, double)\ndeclare <4 x double> @llvm.roundeven.v4f64(<4 x double>)\ndeclare <4 x i32> @llvm.fptosi.sat.v4i32.v4f64(<4 x double>)\ndeclare i32 @llvm.vector.reduce.add.v8i32(<8 x i32>)\ndefine i32 @f(ptr %p, double %a, double %b, <4 x double> %v, <8 x i32> %w) {\n  %m = call double @llvm.fma.f64(double %a, double %b, double %a)\n  store double %m, ptr %p\n  %r = call <4 x double> @llvm.roundeven.v4f64(<4 x double> %v)\n  %i = call <4 x i32> @llvm.fptosi.sat.v4i32.v4f64(<4 x double> %r)\n  %e = extractelement <4 x i32> %i, i32 3\n  %s = call i32 @llvm.vector.reduce.add.v8i32(<8 x i32> %w)\n  %o = atomicrmw add ptr %p, i32 %s seq_cst\n  %x = cmpxchg ptr %p, i32 %o, i32 %e seq_cst seq_cst\n  fence seq_cst\n  %t = tail call i32 @g(ptr %p)\n  ret i32 %t\n}\ndeclare i32 @g(ptr)\n";
    // Such a module is compiled in a run with TCGENERIC_WASM=1; the declarations every module
    // starts with don't make it one.
    assert!(wasm_risky(ll));
    assert!(!wasm_risky(crate::llvm::HEADER));
    assert!(!wasm_risky(
        "declare <8 x i32> @llvm.abs.v8i32(<8 x i32>, i1)\ndefine i32 @f(i32 %a) {\n  %b = add i32 %a, 1\n  ret i32 %b\n}\n"
    ));
    if wasm_mode() == Wasm::Off {
        eprintln!(
            "wasm32_llc_takes_the_wide_forms: no wasm32 opt and llc (TCGENERIC_WASM=1 runs them); nothing compiled, nothing asserted of llc"
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!("theseus-tcgeneric-{}-forms", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    match wasm_object(ll, &dir.join("ok.o")) {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("no llvm-tools in the toolchain; skipped");
            return;
        }
        Err(e) => panic!("{e}"),
    }
    let x86 = "define double @f(double %a, double %b) {\n  %r = call double asm \"addsd $2, $0\", \"=x,0,x\"(double %a, double %b)\n  ret double %r\n}\n";
    let e = wasm_object(x86, &dir.join("x86.o")).expect_err("x86 asm compiles for wasm32");
    assert!(e.contains("(wasm32)"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
