// Written by tc (IR mode) from tc/src/codegen/tcir_build.rs, verbatim; edit it there.
//
// The generated crate's build.rs: compiles each `ir/t_<entry>.ll` (one function per module) with
// rustup's llvm-tools (`opt | llc -O2`; TCIR_LLVM_BIN=<dir> to use others) for $TARGET, in
// parallel (NUM_JOBS, or TCIR_LLC_JOBS), and links the objects as a static library.
// For x86-64, Rust target features selected at build time (e.g. -Ctarget-cpu=x86-64-v3)
// also enable SSE4 rounding, integer bit operations (BMI1/BMI2/POPCNT/LZCNT/MOVBE),
// and AVX/AVX2/F16C/FMA with strict IEEE rounding (-fp-contract=off).
//
// Parallel ThinLTO is the default on Linux ELF and wasm32 targets: opt caches per-module bitcode
// with a ThinLTO summary, and lld runs a parallel ThinLTO partial link (`-r --lto-O2`) over this
// PE before archiving. Set TCIR_THINLTO=0 to compile per-module objects with `opt | llc` instead.
// Rust's own LTO setting is independent.
//
// TCIR_EXTRA_LLC=<options> is for measurements only and unset in ordinary builds: the options are
// added to every llc run (for example -align-all-functions=6, to see whether a cycle difference
// between two builds is code placement). They are llc arguments, so part of the object cache key.
// With ThinLTO there is no llc run and they are ignored, with a warning (set TCIR_THINLTO=0).
//
// Object cache: every object is kept in
// TCIR_CACHE_DIR (default ~/.cache/tcir-obj; TCIR_CACHE=0 turns it off) under a 128-bit key over
// the exact bytes opt reads (the function and its callee declarations), the opt and llc arguments
// (target triple and features included) and both tools' `--version`. A hit links or copies that
// object instead of compiling, so a translator change recompiles only the functions whose IR it
// changed. Entries are written to a temp file in the cache and renamed (builds run in parallel);
// the cache is capped at TCIR_CACHE_MAX_MB (default 8192), least recently used out first. Any
// cache failure falls back to compiling; the cache never fails a build. The counts go to
// $OUT_DIR/tcir-cache.txt (and a cargo warning under TCIR_CACHE_VERBOSE=1).
//
// Frames: for a wasm target, the largest frame of the objects linked (`wasm_frame`: parameters
// plus declared locals) is handed to the crate as the environment variable TCIR_FRAME; the
// generated init notes it, and the page bounds nested calls by it (issue 3001).
#![allow(dead_code, deprecated)]

use std::collections::{HashMap, HashSet};
use std::hash::{Hasher, SipHasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Bumped whenever what goes into an object changes outside the key's inputs, and with the
/// IR calling convention (runtime exit_kind.rs ABI; 2: EXIT_RET is 0; 3: the call depth at a
/// fixed offset; 4: the x87 lowering of Rust mode's static plan, rounding decided at translation
/// time; 5: return word 0 and short cold edge; 6: shared `@tr_via` indirect dispatch;
/// 7: per-thread attention word, `EXIT_TERMINATE`, and native depthless calls;
/// 8: `RET_FLAGS_ESP_OFF` and `tcir_ret_flags_trap` for pointer-called flag-returning callees;
/// 9: `JUMP_DEPTH_OFF` (`Context::jump_depth`) for native cross-form jump nesting bound;
/// 10: `HOST_STACK_FLOOR_OFF` (`Context::host_stack_floor`) bounding native nesting by host SP).
const FORMAT: &[u8] = b"tcir-obj 10";

const X86_FIXUP: &str = "-fixup-byte-word-insts=false";
const X86_NO_FMA_CONTRACT: &str = "-fp-contract=off";

/// Rust `CARGO_CFG_TARGET_FEATURE` names forwarded to LLVM on x86-64, in a stable order for
/// the object cache key, mapped to LLVM `-mattr` spellings. Covers x86-64-v2 and x86-64-v3
/// (CMPXCHG16B, SSE3..SSE4.2, POPCNT, BMI1/BMI2, LZCNT, MOVBE, AVX, AVX2, F16C, FMA).
/// Baseline x86-64 (`fxsr,sse,sse2`) matches none of these and stays unspecialized.
const X86_64_FEATURES: &[(&str, &str)] = &[
    ("cmpxchg16b", "cx16"),
    ("sse3", "sse3"),
    ("ssse3", "ssse3"),
    ("sse4.1", "sse4.1"),
    ("sse4.2", "sse4.2"),
    ("popcnt", "popcnt"),
    ("bmi1", "bmi"),
    ("bmi2", "bmi2"),
    ("lzcnt", "lzcnt"),
    ("movbe", "movbe"),
    ("avx", "avx"),
    ("avx2", "avx2"),
    ("f16c", "f16c"),
    ("fma", "fma"),
];

/// VEX-encoded x86-64 features stripped on modules containing legacy non-VEX SSE inline asm
/// (64-bit `llvm_long.rs`) to avoid AVX-SSE transition stalls.
const X86_64_VEX_LLVM: &[&str] = &["+avx", "+avx2", "+f16c", "+fma"];

/// Full x86-64-v3 minus VEX/FMA extensions, used when downgrading `-mcpu=x86-64-v3` on a
/// 64-bit module with legacy non-VEX SSE inline assembly.
const X86_64_V3_NO_VEX_MATTR: &str =
    "-mattr=+cx16,+sse3,+ssse3,+sse4.1,+sse4.2,+popcnt,+bmi,+bmi2,+lzcnt,+movbe";

/// Legacy non-VEX SSE inline-asm mnemonics emitted by 64-bit `llvm_long.rs` (`sse()`).
/// Shared as the single source of truth so modules containing any of these drop VEX features
/// to avoid AVX-SSE transition stalls.
pub const LEGACY_SSE_OPS: [&str; 5] = ["add", "sub", "mul", "div", "sqrt"];
pub const LEGACY_SSE_FORMS: [&str; 4] = ["ss", "sd", "ps", "pd"];

fn has_legacy_sse_asm(ir: &str) -> bool {
    if !ir.contains(" asm \"") {
        return false;
    }
    for op in LEGACY_SSE_OPS {
        for form in LEGACY_SSE_FORMS {
            let mut buf = [0u8; 16];
            let mut n = 0;
            for part in [b"asm \"".as_slice(), op.as_bytes(), form.as_bytes(), b" "] {
                buf[n..n + part.len()].copy_from_slice(part);
                n += part.len();
            }
            if let Ok(pat) = std::str::from_utf8(&buf[..n])
                && ir.contains(pat)
            {
                return true;
            }
        }
    }
    false
}

/// Baseline x86-64 features guaranteed on all x86-64 CPUs (never need a startup check).
const X86_64_BASELINE_FEATURES: &[&str] = &["fxsr", "sse", "sse2"];

/// Rust target-default x86-64 features beyond baseline (`fxsr,sse,sse2`) that the OS/target
/// already guarantees without any user `-C target-cpu` or `-C target-feature` flag
/// (per `rustc --print cfg`).
fn x86_64_target_default_features(target: &str) -> &'static [&'static str] {
    if target.contains("-windows-") {
        &["cmpxchg16b", "sse3"]
    } else if target.contains("-apple-darwin") {
        &["cmpxchg16b", "sse3", "ssse3", "sse4.1"]
    } else {
        &[]
    }
}

/// CPUID / XCR0 feature bitmasks checked at process startup for non-baseline x86-64 builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuCheckSpec {
    pub leaf1_ecx: u32,
    pub leaf7_ebx: u32,
    pub ext1_ecx: u32,
    pub need_ymm: bool,
    pub names: Vec<&'static str>,
}

/// Required x86-64 CPUID bits for features forwarded from `CARGO_CFG_TARGET_FEATURE` beyond
/// the target's own default feature set. Returns `None` for default builds (Linux, Windows,
/// macOS) and non-x86-64 targets (zero overhead).
pub fn cpu_check_spec(target: &str, features: &str) -> Option<CpuCheckSpec> {
    if !target.starts_with("x86_64-") {
        return None;
    }
    let defaults = x86_64_target_default_features(target);
    let mut leaf1_ecx = 0u32;
    let mut leaf7_ebx = 0u32;
    let mut ext1_ecx = 0u32;
    let mut need_ymm = false;
    let mut names = Vec::new();
    for &(rust_name, _) in X86_64_FEATURES {
        if defaults.contains(&rust_name) || !features.split(',').any(|f| f == rust_name) {
            continue;
        }
        names.push(rust_name);
        match rust_name {
            "sse3" => leaf1_ecx |= 1 << 0,
            "ssse3" => leaf1_ecx |= 1 << 9,
            "fma" => {
                leaf1_ecx |= (1 << 12) | (1 << 27);
                need_ymm = true;
            }
            "cmpxchg16b" => leaf1_ecx |= 1 << 13,
            "sse4.1" => leaf1_ecx |= 1 << 19,
            "sse4.2" => leaf1_ecx |= 1 << 20,
            "movbe" => leaf1_ecx |= 1 << 22,
            "popcnt" => leaf1_ecx |= 1 << 23,
            "avx" => {
                leaf1_ecx |= (1 << 28) | (1 << 27);
                need_ymm = true;
            }
            "f16c" => {
                leaf1_ecx |= (1 << 29) | (1 << 27);
                need_ymm = true;
            }
            "bmi1" => leaf7_ebx |= 1 << 3,
            "avx2" => {
                leaf7_ebx |= 1 << 5;
                leaf1_ecx |= 1 << 27;
                need_ymm = true;
            }
            "bmi2" => leaf7_ebx |= 1 << 8,
            "lzcnt" => ext1_ecx |= 1 << 5,
            _ => {}
        }
    }
    if names.is_empty() {
        return None;
    }
    Some(CpuCheckSpec {
        leaf1_ecx,
        leaf7_ebx,
        ext1_ecx,
        need_ymm,
        names,
    })
}

/// Enabled x86-64 `CARGO_CFG_TARGET_FEATURE` entries above x86-64-v3 (e.g. `avx512*`,
/// `znver4`/`native` extensions) that are not verified by `cpu_check_spec` at startup.
pub fn unchecked_x86_64_features<'a>(target: &str, features: &'a str) -> Vec<&'a str> {
    if !target.starts_with("x86_64-") {
        return Vec::new();
    }
    let spec = cpu_check_spec(target, features);
    let checks_xsave = spec.as_ref().is_some_and(|s| s.need_ymm);
    let defaults = x86_64_target_default_features(target);
    let mut extra: Vec<&'a str> = features
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .filter(|f| {
            !X86_64_BASELINE_FEATURES.contains(f)
                && !defaults.contains(f)
                && !X86_64_FEATURES.iter().any(|&(r, _)| r == *f)
                && !(*f == "xsave" && checks_xsave)
        })
        .collect();
    extra.sort_unstable();
    extra.dedup();
    extra
}

/// Baseline x86-64 LLVM IR (compiled with `-mcpu=x86-64`, no VEX/BMI/SSE4) that checks
/// required CPUID/XGETBV bits before `main` and exits cleanly with status 1 instead of SIGILL.
pub fn cpu_check_ir(target: &str, spec: &CpuCheckSpec) -> String {
    let list = spec.names.join(", ");
    let msg = format!(
        "fatal: this binary requires x86-64 CPU features not supported by this host ({list})\n"
    );
    let msg_len = msg.len();
    let msg_lit: String = msg
        .bytes()
        .map(|b| {
            if b.is_ascii_graphic() && b != b'"' && b != b'\\' {
                (b as char).to_string()
            } else {
                format!("\\{b:02X}")
            }
        })
        .collect();
    let windows = target.contains("-windows-");
    let (write_decl, write_call) = if windows {
        (
            "declare i32 @_write(i32, ptr, i32)",
            format!("  %_w = call i32 @_write(i32 2, ptr @.tcir_cpu_msg, i32 {msg_len})"),
        )
    } else {
        (
            "declare i64 @write(i32, ptr, i64)",
            format!("  %_w = call i64 @write(i32 2, ptr @.tcir_cpu_msg, i64 {msg_len})"),
        )
    };
    let mut ir = format!(
        "@.tcir_cpu_msg = private unnamed_addr constant [{msg_len} x i8] c\"{msg_lit}\", align 1\n\
         @llvm.global_ctors = appending global [1 x {{ i32, ptr, ptr }}] [{{ i32, ptr, ptr }} {{ i32 101, ptr @tcir_cpu_check, ptr null }}]\n\
         {write_decl}\n\
         declare void @_exit(i32) noreturn\n\n\
         define internal void @tcir_cpu_check() {{\n\
         entry:\n\
           %c0 = call {{ i32, i32, i32, i32 }} asm \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}}\"(i32 0, i32 0)\n\
           %max_std = extractvalue {{ i32, i32, i32, i32 }} %c0, 0\n\
           %has1 = icmp uge i32 %max_std, 1\n\
           br i1 %has1, label %check1, label %fail\n\
         check1:\n\
           %c1 = call {{ i32, i32, i32, i32 }} asm \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}}\"(i32 1, i32 0)\n\
           %l1_ecx = extractvalue {{ i32, i32, i32, i32 }} %c1, 2\n\
           %m1 = and i32 %l1_ecx, {l1}\n\
           %ok1 = icmp eq i32 %m1, {l1}\n\
           br i1 %ok1, label %after1, label %fail\n\
         after1:\n",
        l1 = spec.leaf1_ecx,
    );
    if spec.leaf7_ebx != 0 {
        ir += &format!(
            "  %has7 = icmp uge i32 %max_std, 7\n\
               br i1 %has7, label %check7, label %fail\n\
             check7:\n\
               %c7 = call {{ i32, i32, i32, i32 }} asm \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}}\"(i32 7, i32 0)\n\
               %l7_ebx = extractvalue {{ i32, i32, i32, i32 }} %c7, 1\n\
               %m7 = and i32 %l7_ebx, {l7}\n\
               %ok7 = icmp eq i32 %m7, {l7}\n\
               br i1 %ok7, label %after7, label %fail\n\
             after7:\n",
            l7 = spec.leaf7_ebx,
        );
    }
    if spec.ext1_ecx != 0 {
        ir += &format!(
            "  %ce0 = call {{ i32, i32, i32, i32 }} asm \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}}\"(i32 -2147483648, i32 0)\n\
               %max_ext = extractvalue {{ i32, i32, i32, i32 }} %ce0, 0\n\
               %hase1 = icmp uge i32 %max_ext, -2147483647\n\
               br i1 %hase1, label %checke1, label %fail\n\
             checke1:\n\
               %ce1 = call {{ i32, i32, i32, i32 }} asm \"cpuid\", \"={{ax}},={{bx}},={{cx}},={{dx}},{{ax}},{{cx}}\"(i32 -2147483647, i32 0)\n\
               %le1_ecx = extractvalue {{ i32, i32, i32, i32 }} %ce1, 2\n\
               %me1 = and i32 %le1_ecx, {le1}\n\
               %oke1 = icmp eq i32 %me1, {le1}\n\
               br i1 %oke1, label %aftere1, label %fail\n\
             aftere1:\n",
            le1 = spec.ext1_ecx,
        );
    }
    if spec.need_ymm {
        ir += "  %xcr = call { i32, i32 } asm \"xgetbv\", \"={ax},={dx},{cx}\"(i32 0)\n\
               %xcr0 = extractvalue { i32, i32 } %xcr, 0\n\
               %mx = and i32 %xcr0, 6\n\
               %okx = icmp eq i32 %mx, 6\n\
               br i1 %okx, label %ok, label %fail\n";
    } else {
        ir += "  br label %ok\n";
    }
    ir += &format!(
        "ok:\n\
           ret void\n\
         fail:\n\
         {write_call}\n\
           call void @_exit(i32 1)\n\
           unreachable\n\
         }}\n"
    );
    ir
}

/// Compiles the baseline x86-64 startup CPU-feature check into a tiny whole-archive library
/// so unsupported pre-v3 CPUs fail cleanly before `main` instead of crashing with SIGILL.
fn build_cpu_check(bin: &Path, out: &Path, target: &str, pkg: &str, spec: &CpuCheckSpec) -> String {
    let triple = llvm_triple(target);
    let ll = out.join("tcir-cpu-check.ll");
    let obj = out.join("tcir-cpu-check.o");
    let lib_name = format!("tcir_cpu_{pkg}");
    let lib = out.join(format!("lib{lib_name}.a"));
    let _ = std::fs::remove_file(&lib);
    let ir = cpu_check_ir(target, spec);
    std::fs::write(&ll, &ir).expect("tcir-cpu-check.ll");
    let cfg = Config {
        opt_args: vec![
            "-O2".into(),
            format!("-mtriple={triple}"),
            "-mcpu=x86-64".into(),
        ],
        llc_args: vec![
            "-O2".into(),
            "-filetype=obj".into(),
            format!("-mtriple={triple}"),
            "-mcpu=x86-64".into(),
            "-relocation-model=pic".into(),
        ],
        version: String::new(),
    };
    run(bin, &cfg, &ll, &obj, false, Some(ir.as_bytes()));
    let st = Command::new(bin.join("llvm-ar"))
        .current_dir(out)
        .arg("crs")
        .arg(&lib)
        .arg("tcir-cpu-check.o")
        .status()
        .expect("llvm-ar");
    assert!(st.success(), "llvm-ar cpu check");
    lib_name
}

fn strip_vex_mattr(args: &mut Vec<String>) {
    let mut i = 0;
    while i < args.len() {
        if let Some(rest) = args[i].strip_prefix("-mattr=") {
            let kept: Vec<&str> = rest
                .split(',')
                .filter(|f| !X86_64_VEX_LLVM.contains(f))
                .collect();
            if kept.len() != rest.split(',').count() {
                if kept.is_empty() {
                    args.remove(i);
                    continue;
                }
                args[i] = format!("-mattr={}", kept.join(","));
            }
        }
        i += 1;
    }
}

fn is_x86(target: &str) -> bool {
    matches!(
        target.split('-').next().unwrap_or_default(),
        "x86_64" | "x86_64h" | "i386" | "i486" | "i586" | "i686"
    )
}

fn is_aarch64(target: &str) -> bool {
    target.starts_with("aarch64-") || target.starts_with("arm64-")
}

fn is_darwin_arm64(target: &str) -> bool {
    is_aarch64(target) && target.contains("-apple-darwin")
}

fn macos_version() -> String {
    let raw = std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_default();
    let raw = raw.trim();
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return "11.0.0".to_string();
    }
    match raw.matches('.').count() {
        0 => format!("{raw}.0.0"),
        1 => format!("{raw}.0"),
        _ => raw.to_string(),
    }
}

fn llvm_triple(target: &str) -> String {
    if target.starts_with("wasm32") {
        "wasm32-unknown-unknown".to_string()
    } else if target == "aarch64-apple-darwin" {
        format!("arm64-apple-macosx{}", macos_version())
    } else if let Some(rest) = target.strip_prefix("aarch64-apple-darwin") {
        format!("arm64-apple-darwin{rest}")
    } else {
        target.to_owned()
    }
}

/// Targets that support parallel ThinLTO partial linking (`lld -r` on Linux ELF and wasm32,
/// or Apple `ld -r -lto_library` on macOS ARM64 hosts).
pub fn thinlto_supported(target: &str) -> bool {
    target.starts_with("wasm32-")
        || target.contains("-linux-")
        || (cfg!(target_os = "macos") && is_darwin_arm64(target))
}

/// A 128-bit hash: two SipHash-2-4 (a fixed, specified function) under distinct fixed keys, over
/// the length-prefixed parts. Hex, 32 characters.
pub fn hash128(parts: &[&[u8]]) -> String {
    let mut a = SipHasher::new_with_keys(0x7463_6972_2d6f_626a, 0x0000_0000_0000_0001);
    let mut b = SipHasher::new_with_keys(0x7463_6972_2d6f_626a, 0x0000_0000_0000_0002);
    for p in parts {
        let n = (p.len() as u64).to_le_bytes();
        a.write(&n);
        a.write(p);
        b.write(&n);
        b.write(p);
    }
    format!("{:016x}{:016x}", a.finish(), b.finish())
}

/// What, besides the module itself, decides an object's bytes.
#[derive(Clone)]
pub struct Config {
    pub opt_args: Vec<String>,
    pub llc_args: Vec<String>,
    /// Versions of the tools that produce the cached artifact.
    pub version: String,
}

/// The JIT execution tests also use these x86-64 opt arguments.
pub const X86_64_PASSES: &str = "-passes=default<O2>,function(break-crit-edges,sink,simplifycfg)";

/// wasm32: O2, then critical edges split for llc (`Config::for_target`).
pub const WASM_PASSES: &str = "-passes=default<O2>,function(break-crit-edges)";

/// Late straight-line strength reduction can share address products
/// after the main pipeline has simplified guest register arithmetic.
/// Reserve it for blocks with many variable strides. Running it on
/// sparse products can increase register pressure in unrelated loops.
pub fn module_pipeline(ir: &str) -> Option<&'static str> {
    const MIN_PRODUCTS: usize = 16;
    let mul = " = mul i32 %";
    ir.match_indices(mul).nth(MIN_PRODUCTS - 1)?;
    let mut products = 0;
    for line in ir.lines() {
        if !line.starts_with(' ') {
            products = 0;
        } else if let Some((_, operands)) = line.split_once(mul)
            && operands.contains(", %")
        {
            products += 1;
            if products == MIN_PRODUCTS {
                return Some(
                    "-passes=default<O2>,function(break-crit-edges,sink,simplifycfg,slsr)",
                );
            }
        }
    }
    None
}

/// What a module that `separate_loops` rewrote goes through instead of O2, which it is past: the
/// loops it chose get a copy under run-time alias checks, whose loads and stores of a fixed
/// address leave the loop, and whose element accesses can then be paired.
pub const VERSION_PASSES: &str = "function(loop(loop-versioning-licm),loop-mssa(licm),instcombine,simplifycfg,slp-vectorizer,instcombine)";

const O2_STAGE: &str = "-passes=default<O2>";

fn is_x86_64(pipeline: &str) -> bool {
    pipeline.starts_with(X86_64_PASSES.trim_end_matches(')'))
}

/// An x86-64 pipeline that also prints the module `ir` as O2 leaves it, on stderr. Only for one
/// with a block that stores and that itself or a bare jump after it branches back to: printing
/// costs a tenth of a run.
pub fn printing(ir: &str, pipeline: &str) -> Option<String> {
    let late = pipeline.strip_prefix(O2_STAGE)?;
    let (mut label, mut block, mut stores) = ("", "", false);
    let loops = ir.lines().any(|line| {
        if line.starts_with("  br ") {
            let mut targets = line.split("label %").skip(1);
            return stores && targets.any(|t| name(t) == block);
        }
        if !line.starts_with(' ') {
            label = line.split(':').next().unwrap_or("");
        } else if !label.is_empty() {
            (block, stores, label) = (label, false, "");
        }
        stores |= line.trim_start().starts_with("store ");
        false
    });
    (loops && is_x86_64(pipeline)).then(|| format!("{O2_STAGE},print{late}"))
}

/// The name at the start of `s`.
fn name(s: &str) -> &str {
    let end = s.find([',', ')', ' ']);
    &s[..end.unwrap_or(s.len())]
}

/// The module a `printing` run wrote to stderr, rewritten by `separate_loops`, and the pipeline
/// for it: `pipeline` with `VERSION_PASSES` in the place of O2.
pub fn second_run(stderr: &str, pipeline: &str) -> Option<(String, String)> {
    let text = separate_loops(&stderr[stderr.find("; ModuleID = ")?..])?;
    let late = pipeline.strip_prefix(O2_STAGE)?;
    Some((text, format!("-passes={VERSION_PASSES}{late}")))
}

/// The largest loop, in IR instructions, that may be copied (`separate_loops`).
const VERSIONED_LOOP: usize = 128;

/// Minimum accesses to a hoistable read-only fixed address in one loop trip (`separate_loops`):
/// skips single-load cleanup tails and non-unit fallback loops while keeping unrolled repeated
/// loads and all hoistable fixed-address stores.
const VERSIONED_MIN_HITS: usize = 2;

/// Maximum loops versioned per function (`separate_loops`), ranked by hoistable fixed-address
/// accesses, so functions with unrolled loops and cleanup tails bound code growth.
const VERSIONED_PER_FN: usize = 2;

/// Every guest address is an offset from `%mem`, one object to LLVM, so its loop access
/// analysis never compares two of them at run time: a loop that sums into `*result` stores it
/// on every trip in case it lies in the arrays read. In `ir`, optimized text, find the inner
/// loops where such a check would take a load or store out of the loop, give each address root
/// in them a base of its own (`llvm.ptr.annotation`, which says nothing about aliasing) and
/// return the text for `VERSION_PASSES`. LLVM takes a loop only while its one exit is on the back
/// edge, so this is the text before break-crit-edges and sink. A chosen loop
/// - is one block of at most `VERSIONED_LOOP` instructions, not left over by the vectorizer or
///   an earlier loop-versioning pass,
/// - has at least one loop-varying load (excluding write-only initialization and zero-stream
///   scalar loops),
/// - has a fixed address (stored to, or accessed at least `VERSIONED_MIN_HITS` times) whose
///   every other possible alias in the loop has another root, and
/// - calls nothing and has no volatile or atomic access, which LLVM would refuse anyway.
///
/// At most `VERSIONED_PER_FN` loops are chosen per function; the other loops are marked, so that
/// sharing a root with a chosen one doesn't copy them.
pub fn separate_loops(ir: &str) -> Option<String> {
    let lines: Vec<&str> = ir.lines().collect();
    let mut edits: HashMap<usize, String> = HashMap::new();
    let mut marks = Vec::new();
    let mut at = 0;
    while let Some(start) = (at..lines.len()).find(|&i| lines[i].starts_with("define ")) {
        let end = (start..lines.len()).find(|&i| lines[i] == "}")?;
        separate_function(ir, &lines, start..end, &mut edits, &mut marks);
        at = end;
    }
    if edits.is_empty() {
        return None;
    }
    let id = |l: &&str| l.strip_prefix('!')?.split_once(' ')?.0.parse::<u32>().ok();
    let mut id = lines.iter().filter_map(id).max().map_or(0, |n| n + 1);
    let no = id;
    let mut tail = format!("!{no} = !{{!\"llvm.loop.licm_versioning.disable\"}}\n");
    for line in marks {
        id += 1;
        if let Some((before, rest)) = lines[line].split_once("!llvm.loop !") {
            let old = name(rest);
            let after = &rest[old.len()..];
            let pat = format!("\n!{old} = ");
            let extra = ir
                .split_once(&pat)
                .and_then(|(_, t)| t.lines().next())
                .and_then(|t| t.split_once('{'))
                .and_then(|(_, t)| t.strip_suffix('}'))
                .and_then(|t| t.split_once(','))
                .map_or("", |(_, rest)| rest);
            edits.insert(line, format!("{before}!llvm.loop !{id}{after}"));
            let comma = if extra.is_empty() { "" } else { "," };
            tail += &format!("!{id} = distinct !{{!{id}{comma}{extra}, !{no}}}\n");
        } else {
            edits.insert(line, format!("{}, !llvm.loop !{id}", lines[line]));
            tail += &format!("!{id} = distinct !{{!{id}, !{no}}}\n");
        }
    }
    let mut out = String::with_capacity(ir.len() + 4096);
    for (i, line) in lines.iter().enumerate() {
        out += edits.get(&i).map_or(*line, String::as_str);
        out.push('\n');
    }
    if !ir.contains("declare ptr @llvm.ptr.annotation.p0.p0(") {
        out += "declare ptr @llvm.ptr.annotation.p0.p0(ptr, ptr, ptr, i32, ptr)\n";
    }
    Some(out + &tail)
}

/// `separate_loops` for the function at `lines[body]`: its rewritten lines go to `edits`, the
/// branches of the loops to leave alone to `marks`.
fn separate_function<'a>(
    ir: &'a str,
    lines: &[&'a str],
    body: std::ops::Range<usize>,
    edits: &mut HashMap<usize, String>,
    marks: &mut Vec<usize>,
) {
    // Definitions and blocks, in the order of the text.
    let mut defs: HashMap<&'a str, usize> = HashMap::new();
    let mut blocks: Vec<(&str, usize)> = Vec::new();
    for i in body.start + 1..body.end {
        if let Some(l) = lines[i].strip_prefix("  ") {
            if let Some((d, _)) = l.split_once(" = ").filter(|_| l.starts_with('%')) {
                defs.insert(d, i);
            }
        } else if let Some((label, _)) = lines[i].split_once(':') {
            blocks.push((label, i));
        }
    }
    let text = |i: usize| -> &'a str { lines[i].split_once(" = ").map_or("", |(_, t)| t) };
    let targets = |i: usize| {
        let labels = lines[i].split("label %").skip(1).map(name);
        labels.filter(move |_| lines[i].starts_with("  br "))
    };
    let order: HashMap<&str, usize> = blocks.iter().enumerate().map(|(k, b)| (b.0, k)).collect();
    let index = |label: &str| order.get(label).copied();
    let last = |k: usize| {
        let end = blocks.get(k + 1).map_or(body.end, |b| b.1);
        (blocks[k].1 + 1..end).rev().find(|&i| !lines[i].is_empty())
    };
    // The gep a pointer starts from: `%mem` plus an index.
    let root = |mut p: &'a str| loop {
        let &i = defs.get(p)?;
        let (_, base) = text(i)
            .strip_prefix("getelementptr ")?
            .split_once(", ptr ")?;
        if name(base) == "%mem" {
            return Some(i);
        }
        p = name(base);
    };
    let mut candidates: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    let mut back = Vec::new();
    let mut keys: HashMap<usize, String> = HashMap::new();
    for (k, &(label, at)) in blocks.iter().enumerate() {
        let Some(end) = last(k) else { continue };
        if targets(end).any(|t| index(t).is_some_and(|t| t <= k)) {
            back.push(end);
        }
        let own = targets(end).any(|t| t == label);
        let looped = |i: usize| (at..=end).contains(&i);
        let take = || {
            let meta = lines[end].split_once("!llvm.loop !").map(|(_, n)| n);
            let vectorized = meta.is_some_and(|n| {
                let node = format!("\n!{} = distinct !{{", name(n));
                let node = ir.split_once(&node).and_then(|(_, t)| t.lines().next());
                let known =
                    |r: &str| ir.contains(&format!("\n!{r} = !{{!\"llvm.loop.isvectorized\""));
                node.is_none_or(|t| t.trim_end_matches('}').split(", !").skip(1).any(known))
            });
            if !own || label.ends_with(".lver.orig") || end - at > VERSIONED_LOOP || vectorized {
                return None;
            }
            let mut accesses = Vec::new();
            for i in at + 1..end {
                let l = lines[i].trim_start();
                let op = if l.starts_with('%') { text(i) } else { l };
                let store = op.starts_with("store ");
                if op.contains("call ") && !op.contains(" @llvm.") {
                    return None;
                }
                if !store && !op.starts_with("load ") {
                    continue;
                }
                if op.contains(" volatile ") || op.contains(" atomic ") {
                    return None;
                }
                let p = name(op.rsplit_once(", ptr ")?.1);
                accesses.push((p, store, root(p)?));
            }
            Some(accesses)
        };
        let Some(accesses) = take() else { continue };
        let has_var_load = accesses
            .iter()
            .any(|a| !a.1 && defs.get(a.0).is_some_and(|&d| looped(d)));
        if !has_var_load {
            continue;
        }
        let mut key = |g: usize| {
            let k = keys.entry(g).or_insert_with(|| {
                let index = text(g).rsplit_once(", i64 ").map_or("", |(_, i)| name(i));
                index_key(index, |v| defs.get(v).map(|&i| text(i)))
            });
            k.clone()
        };
        let mut score = 0usize;
        for &(p, ..) in accesses
            .iter()
            .filter(|a| !defs.get(a.0).is_some_and(|&d| looped(d)))
        {
            let hits = accesses.iter().filter(|a| a.0 == p).count();
            let p_store = accesses.iter().any(|b| b.0 == p && b.1);
            if !p_store && hits < VERSIONED_MIN_HITS {
                continue;
            }
            let own = key(root(p).unwrap());
            let others = || accesses.iter().filter(|a| a.0 != p);
            let apart = others().all(|a| key(a.2) != own || !(a.1 || p_store));
            if apart && others().next().is_some() {
                score = score.max(hits);
            }
        }
        if score > 0 {
            candidates.push((score, end, accesses.iter().map(|a| a.2).collect()));
        }
    }
    if candidates.is_empty() {
        return;
    }
    if candidates.len() > VERSIONED_PER_FN {
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        candidates.truncate(VERSIONED_PER_FN);
    }
    let mut chosen: Vec<usize> = Vec::new();
    let mut taken_ends: HashSet<usize> = HashSet::new();
    for (_, end, roots) in candidates {
        chosen.extend(roots);
        taken_ends.insert(end);
    }
    let mut bases: Vec<&String> = Vec::new();
    chosen.sort();
    chosen.dedup();
    for g in chosen {
        let key = &keys[&g];
        let k = bases.iter().position(|b| *b == key).unwrap_or_else(|| {
            bases.push(key);
            bases.len() - 1
        });
        edits.insert(
            g,
            lines[g].replacen("ptr %mem,", &format!("ptr %own_base{k},"), 1),
        );
    }
    let entry = body.start + 1;
    let mut first = edits
        .remove(&entry)
        .unwrap_or_else(|| lines[entry].to_string());
    let mut calls = String::new();
    for k in 0..bases.len() {
        calls += &format!(
            "  %own_base{k} = call ptr @llvm.ptr.annotation.p0.p0(ptr %mem, ptr null, ptr null, i32 0, ptr null)\n"
        );
    }
    calls.pop();
    first = if first.starts_with(' ') {
        format!("{calls}\n{first}")
    } else {
        format!("{first}\n{calls}")
    };
    edits.insert(entry, first);
    marks.extend(back.into_iter().filter(|i| !taken_ends.contains(i)));
}

/// What the index of an address adds a constant to, by name: elements of one array under one
/// index share it, and so a base (`separate_loops`).
fn index_key<'a>(mut v: &'a str, def: impl Fn(&str) -> Option<&'a str>) -> String {
    while v.starts_with('%') {
        let next = def(v).and_then(|t| {
            if t.starts_with("zext ") {
                return t.strip_suffix(" to i64")?.rsplit(' ').next();
            }
            let sum = t.starts_with("add ") || t.starts_with("or disjoint ");
            let (left, right) = t.split_once(", ")?;
            let constant = right
                .trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_digit());
            (sum && constant).then(|| left.rsplit(' ').next())?
        });
        let Some(next) = next else {
            return v.to_string();
        };
        v = next;
    }
    String::new()
}

const LARGE_SLP_TREES: &str = "-slp-min-tree-size=8";

/// The first line of an `.ll-x86_64` module that has the generic lowering: it differs from its
/// `.ll` only in jumping between the chunks of a split function by tail calls, so it is
/// compiled with the generic configuration, not the native lowering's (`Config::native_sse`).
/// theseus-jit's llvm_chunk.rs writes the line (its `PLAIN_VARIANT`, the same text). It is part
/// of the module's text, so of its object's cache key.
pub const PLAIN_VARIANT: &[u8] = b"; tc: generic lowering, chunk jumps\n";

/// Whether the module at `ll` with text `text` gets the native lowering's configuration: an
/// x86-64 variant that isn't marked `PLAIN_VARIANT`.
pub fn native_variant(ll: &Path, text: &[u8]) -> bool {
    ll.extension().is_some_and(|s| s == "ll-x86_64") && !text.starts_with(PLAIN_VARIANT)
}

pub fn exchange_pass(ir: &str) -> Option<&'static str> {
    ir.contains("!tc.exchange ")
        .then_some("-enable-nontrivial-unswitch")
}

/// A join containing a store, load, comparison and branch fits LLVM's
/// aggressive placement limit. Duplicating that short tail removes a
/// jump per test, at the cost of a little more code on the other arm.
pub fn placement_pass(ir: &str) -> Option<&'static str> {
    ir.contains("!tc.load.branch.chain ")
        .then_some("-tail-dup-placement-threshold=4")
}

/// Unrolling a conditional reduction makes a long chain of CMOVs. The
/// x86 backend otherwise turns each select back into a data-dependent
/// branch, including for min/max intrinsics formed during optimization.
pub fn reduction_pass(ir: &str) -> Option<&'static str> {
    ir.contains("!tc.move.reduction ")
        .then_some("-x86-cmov-converter=false")
}

impl Config {
    /// Only tc-generated objects use the multivalue ABI. All calls into Rust
    /// still have scalar parameters and at most one scalar result.
    pub fn wasm_bodies(&mut self) {
        let features = "-mattr=+atomics,+bulk-memory,+simd128,+multivalue,+tail-call";
        self.opt_args.retain(|a| !a.starts_with("-mattr="));
        self.opt_args.push(features.into());
        self.llc_args.retain(|a| !a.starts_with("-mattr="));
        self.llc_args
            .extend([features.into(), "-target-abi=experimental-mv".into()]);
    }

    pub fn for_target(target: &str, features: &str, version: String) -> Self {
        assert!(
            !target.contains("-apple-ios"),
            "iOS targets are not supported: {target}"
        );
        let wasm = target.starts_with("wasm32");
        let aarch64 = is_aarch64(target);
        let darwin_arm64 = is_darwin_arm64(target);
        let triple = llvm_triple(target);
        let mut llc_args = vec![
            "-O2".to_string(),
            "-filetype=obj".to_string(),
            format!("-mtriple={triple}"),
        ];
        if wasm {
            llc_args.push("-mattr=+atomics,+bulk-memory,+simd128".into());
        } else {
            llc_args.push("-relocation-model=pic".into());
        }
        // Keep the workaround in .cargo/config.toml in sync. Cargo's rustflags
        // do not reach this separate llc process. X86FixupBWInsts can widen
        // a load into AL to MOVZX EAX, losing AH (see .cargo/llvm-fixupbw.ll).
        if is_x86(target) {
            llc_args.push(X86_FIXUP.into());
        }
        // A compare can feed both a branch and the packed flags of a
        // later call. After O2 the latter use often lives in a PHI at a
        // join. Split critical edges so sink can put parity and the other
        // flag calculations on just the edge that needs them. Fold back
        // the empty splits.
        let pipeline = if target.starts_with("x86_64-") || aarch64 {
            X86_64_PASSES
        } else if wasm {
            // llc gives each value that is live across a critical edge a wasm local of
            // its own; a function with many entries then has hundreds. Splitting the
            // edges after O2 gives its coalescing a block to put the copies in.
            WASM_PASSES
        } else {
            "-O2"
        };
        let mut opt_args = vec![pipeline.to_string(), format!("-mtriple={triple}")];
        if wasm {
            opt_args.push("-mattr=+atomics,+bulk-memory,+simd128".into());
        }
        if target.starts_with("x86_64-") {
            // Use the deployment target exposed by Cargo, even for local builds.
            // Keep a stable order for the cache and only pass known LLVM spellings.
            // 32-bit IR uses pure LLVM FP ops (no legacy SSE inline asm); modules with
            // legacy SSE inline asm (64-bit llvm_long.rs) drop VEX features in `for_module`.
            let mut attrs = Vec::new();
            let mut has_fma = false;
            for (rust_name, llvm_name) in X86_64_FEATURES {
                if features.split(',').any(|f| f == *rust_name) {
                    if *llvm_name == "fma" {
                        has_fma = true;
                    }
                    attrs.push(format!("+{llvm_name}"));
                }
            }
            if attrs.len() == X86_64_FEATURES.len() {
                // Full x86-64-v3 ISA + modern Haswell/Skylake/Zen2-class tuning/scheduling.
                opt_args.push("-mcpu=x86-64-v3".into());
                llc_args.push("-mcpu=x86-64-v3".into());
            } else if !attrs.is_empty() {
                let flag = format!("-mattr={}", attrs.join(","));
                opt_args.push(flag.clone());
                llc_args.push(flag);
            }
            // Never fuse separate fmul+fadd into hardware FMA: guest x87/SSE rounding
            // requires each operation to round independently (explicit @llvm.fma.* still
            // lowers to vfmadd*).
            if has_fma {
                llc_args.push(X86_NO_FMA_CONTRACT.into());
            }
        } else if darwin_arm64 {
            // Baseline Apple Silicon microarchitecture and ISA (v8.5-A, LSE, RCPC, dotprod, FP16).
            opt_args.push("-mcpu=apple-m1".into());
            llc_args.push("-mcpu=apple-m1".into());
        } else if aarch64 {
            let mut attrs = Vec::new();
            for (rust_name, llvm_name) in [
                ("crc", "crc"),
                ("lse", "lse"),
                ("rdm", "rdm"),
                ("rcpc", "rcpc"),
                ("rcpc2", "rcpc-immo"),
                ("dotprod", "dotprod"),
                ("fp16", "fullfp16"),
                ("bf16", "bf16"),
                ("i8mm", "i8mm"),
                ("sve", "sve"),
                ("sve2", "sve2"),
            ] {
                if features.split(',').any(|f| f == rust_name) {
                    attrs.push(format!("+{llvm_name}"));
                }
            }
            if !attrs.is_empty() {
                let flag = format!("-mattr={}", attrs.join(","));
                opt_args.push(flag.clone());
                llc_args.push(flag);
            }
        }
        Self {
            opt_args,
            llc_args,
            version,
        }
    }

    /// Extra llc options of a measurement build (TCIR_EXTRA_LLC), split at white space. They join
    /// `llc_args`, so every key covers them; without any the configuration stays as it was.
    /// Frame-pointer flags (`-frame-pointer=all`, `-frame-pointer=non-leaf`) are refused on x86-64
    /// because a frame pointer inside a register body with `"probe-stack"="inline-asm"` triggers
    /// LLVM's unexpanded RBP-save padding pseudo around calls, misaligning RSP by 8 bytes.
    pub fn extra_llc(&mut self, options: &str) {
        let x86_64 = self
            .opt_args
            .iter()
            .any(|a| a.starts_with("-mtriple=x86_64"));
        for opt in options.split_whitespace() {
            if x86_64
                && let Some(val) = opt
                    .strip_prefix("-frame-pointer=")
                    .or_else(|| opt.strip_prefix("--frame-pointer="))
                && val != "none"
            {
                panic!(
                    "TCIR_EXTRA_LLC={opt} is unsupported on x86-64 register bodies: \
                     a frame pointer with \"probe-stack\"=\"inline-asm\" misaligns RSP around calls"
                );
            }
            self.llc_args.push(opt.to_string());
        }
    }

    /// These modules already have explicit packed operations. SLP can
    /// pack independent scalar loop PHIs, only to extract and reinsert
    /// each lane on every trip because the SSE instructions are opaque.
    pub fn native_sse(&self) -> Self {
        let mut cfg = self.clone();
        cfg.opt_args.push(LARGE_SLP_TREES.to_owned());
        cfg
    }

    /// Tune only modules containing the relevant operations. All options
    /// participate in the configuration key, including for cached bitcode.
    pub fn for_module(&self, ir: &[u8]) -> Option<Self> {
        if self.opt_args[0] != X86_64_PASSES {
            return None;
        }
        let text = std::str::from_utf8(ir).ok()?;
        let x86 = self
            .opt_args
            .iter()
            .any(|a| a.starts_with("-mtriple=x86_64"));
        let pipeline = module_pipeline(text);
        let exchange = exchange_pass(text);
        let machine = if self.llc_args.is_empty() {
            [None, None]
        } else {
            [
                placement_pass(text),
                x86.then(|| reduction_pass(text)).flatten(),
            ]
        };
        let bounded = !self.llc_args.is_empty() && text.contains("!tc.bounded.switch ");
        let strip_vex =
            x86 && self.opt_args.iter().any(|a| {
                a == "-mcpu=x86-64-v3"
                    || a.strip_prefix("-mattr=")
                        .is_some_and(|rest| rest.split(',').any(|f| X86_64_VEX_LLVM.contains(&f)))
            }) && has_legacy_sse_asm(text);
        if pipeline.is_none()
            && exchange.is_none()
            && machine.iter().all(Option::is_none)
            && !bounded
            && !strip_vex
        {
            return None;
        }
        let mut cfg = self.clone();
        if let Some(pipeline) = pipeline {
            cfg.opt_args[0] = pipeline.to_owned();
        }
        if let Some(flag) = exchange {
            cfg.opt_args.push(flag.into());
        }
        for flag in machine.into_iter().flatten() {
            cfg.llc_args.push(flag.into());
        }
        if bounded {
            // One destination per 50 guest code bytes, at most 32 KiB
            // of PIC offsets per table, including any resume table.
            cfg.llc_args.extend([
                "-jump-table-density=2".into(),
                "-max-jump-table-size=8192".into(),
            ]);
        }
        if strip_vex {
            for args in [&mut cfg.opt_args, &mut cfg.llc_args] {
                if let Some(pos) = args.iter().position(|a| a == "-mcpu=x86-64-v3") {
                    args[pos] = X86_64_V3_NO_VEX_MATTR.into();
                } else {
                    strip_vex_mattr(args);
                }
            }
            cfg.llc_args.retain(|a| a != X86_NO_FMA_CONTRACT);
        }
        Some(cfg)
    }

    pub fn enable_thinlto(&mut self) {
        self.opt_args.push("-module-summary".into());
        self.opt_args.push("-module-hash".into());
        // opt records -mattr on each function. LLD reads these attributes
        // from the bitcode and generates the native code after importing.
        self.llc_args.clear();
    }

    /// The configuration's own hash, computed once per build.
    pub fn key(&self) -> String {
        let opt = self.opt_args.join("\0");
        let llc = self.llc_args.join("\0");
        let mut parts = vec![
            FORMAT,
            opt.as_bytes(),
            llc.as_bytes(),
            self.version.as_bytes(),
        ];
        let limit = VERSIONED_LOOP.to_le_bytes();
        let min_hits = VERSIONED_MIN_HITS.to_le_bytes();
        let per_fn = VERSIONED_PER_FN.to_le_bytes();
        if is_x86_64(&self.opt_args[0]) {
            parts.extend([
                VERSION_PASSES.as_bytes(),
                &limit,
                &min_hits,
                &per_fn,
                b"lv3",
            ]);
        }
        hash128(&parts)
    }
}

/// The cache key of the object compiled from module text `ll` under configuration key `config`.
pub fn object_key(config: &str, ll: &[u8]) -> String {
    hash128(&[FORMAT, config.as_bytes(), ll])
}

pub struct Cache {
    pub dir: PathBuf,
    pub max_bytes: u64,
}

static TMP_SEQ: AtomicUsize = AtomicUsize::new(0);

impl Cache {
    pub fn from_env() -> Option<Cache> {
        if std::env::var("TCIR_CACHE").is_ok_and(|v| v == "0") {
            return None;
        }
        let dir = match std::env::var_os("TCIR_CACHE_DIR") {
            Some(d) => PathBuf::from(d),
            None => match std::env::var_os("XDG_CACHE_HOME") {
                Some(x) => PathBuf::from(x).join("tcir-obj"),
                None => PathBuf::from(std::env::var_os("HOME")?).join(".cache/tcir-obj"),
            },
        };
        let mb = std::env::var("TCIR_CACHE_MAX_MB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(8192);
        Some(Cache {
            dir,
            max_bytes: mb << 20,
        })
    }

    pub fn path(&self, key: &str) -> PathBuf {
        self.dir.join(&key[..2]).join(format!("{key}.o"))
    }

    /// A hit puts the cached object at `dst` (a hard link, else a copy) and marks it used.
    /// `dst` is always removed first: it may be a link to an older entry, which must never be
    /// written through.
    pub fn get(&self, key: &str, dst: &Path) -> bool {
        let src = self.path(key);
        let _ = std::fs::remove_file(dst);
        if std::fs::hard_link(&src, dst).is_err() && std::fs::copy(&src, dst).is_err() {
            let _ = std::fs::remove_file(dst);
            return false;
        }
        if let Ok(f) = std::fs::File::open(&src) {
            let _ = f.set_modified(SystemTime::now());
        }
        true
    }

    /// Stores `obj` under `key`: a temp file in the entry's own directory, then a rename, so a
    /// reader sees the whole object or none.
    pub fn put(&self, key: &str, obj: &Path) -> bool {
        let dst = self.path(key);
        let Some(shard) = dst.parent() else {
            return false;
        };
        if std::fs::create_dir_all(shard).is_err() {
            return false;
        }
        let tmp = shard.join(format!(
            ".tmp-{}-{}-{key}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::copy(obj, &tmp).is_err() || std::fs::rename(&tmp, &dst).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        true
    }

    /// Size cap: removes the least recently used entries until the cache is under 90% of the cap.
    /// Entries used within `fresh` (a parallel build may be about to link them) are kept, so the
    /// cap is soft. Temp files older than `fresh` (a build that died) go too. Returns (entries
    /// removed, bytes removed).
    pub fn evict(&self, fresh: Duration) -> (usize, u64) {
        let now = SystemTime::now();
        let old = |t: SystemTime| now.duration_since(t).unwrap_or_default() > fresh;
        let mut entries = Vec::new();
        let mut total = 0u64;
        let Ok(shards) = std::fs::read_dir(&self.dir) else {
            return (0, 0);
        };
        for s in shards.flatten() {
            let Ok(files) = std::fs::read_dir(s.path()) else {
                continue;
            };
            for f in files.flatten() {
                let Ok(md) = f.metadata() else { continue };
                let t = md.modified().unwrap_or(now);
                let name = f.file_name();
                let name = name.to_string_lossy();
                if name.starts_with(".tmp-") {
                    if old(t) {
                        let _ = std::fs::remove_file(f.path());
                    }
                } else if name.ends_with(".o") {
                    total += md.len();
                    entries.push((t, md.len(), f.path()));
                }
            }
        }
        if total <= self.max_bytes {
            return (0, 0);
        }
        entries.sort();
        let goal = self.max_bytes / 10 * 9;
        let (mut n, mut freed) = (0, 0);
        for (t, len, p) in entries {
            if total <= goal || !old(t) {
                break;
            }
            if std::fs::remove_file(&p).is_ok() {
                total -= len;
                freed += len;
                n += 1;
            }
        }
        (n, freed)
    }
}

/// LLD -r on ELF otherwise defaults to static relocations, even with opt's
/// -relocation-model=pic. Give the piped IR a stable, distinct module name.
/// tc emits no source_filename or module flags and uses metadata IDs 0..28.
fn thin_module(ll: &Path, mut text: Vec<u8>, wasm: bool) -> Vec<u8> {
    let name = ll.file_name().unwrap().to_str().unwrap();
    text.splice(..0, format!("source_filename = \"{name}\"\n").bytes());
    if !wasm {
        text.extend_from_slice(
            b"\n!llvm.module.flags = !{!100}\n!100 = !{i32 8, !\"PIC Level\", i32 2}\n",
        );
    }
    text
}

/// Compile to a native object, or keep opt's bitcode for ThinLTO. The text `ir`, if it was read,
/// is exactly what is hashed for the cache, including any target specialization; it is piped
/// where it isn't the file's. A module with loops for `separate_loops` is compiled again from
/// that text.
fn compile(bin: &Path, cfg: &Config, ll: &Path, obj: &Path, thin: bool, ir: Option<&[u8]>) {
    let input = ir.filter(|_| thin);
    let text = ir.and_then(|t| std::str::from_utf8(t).ok());
    let Some(first) = text.and_then(|t| printing(t, &cfg.opt_args[0])) else {
        run(bin, cfg, ll, obj, thin, input);
        return;
    };
    let with = |pipeline: String| {
        let mut cfg = cfg.clone();
        cfg.opt_args[0] = pipeline;
        cfg
    };
    let printed = run(bin, &with(first), ll, obj, thin, input);
    if let Some((text, passes)) = second_run(&printed, &cfg.opt_args[0]) {
        run(bin, &with(passes), ll, obj, thin, Some(text.as_bytes()));
    }
}

/// One run of opt, and of llc without `thin`. What opt printed.
fn run(
    bin: &Path,
    cfg: &Config,
    ll: &Path,
    obj: &Path,
    thin: bool,
    input: Option<&[u8]>,
) -> String {
    let _ = std::fs::remove_file(obj);
    let mut opt = Command::new(bin.join("opt"));
    opt.args(&cfg.opt_args).arg("-o").stderr(Stdio::piped());
    if thin {
        opt.arg(obj);
    } else {
        opt.arg("-").stdout(Stdio::piped());
    }
    if input.is_some() {
        opt.arg("-").stdin(Stdio::piped());
    } else {
        opt.arg(ll);
    }
    let mut opt = opt.spawn().expect("opt");
    // Drain opt concurrently before feeding it a possibly large module.
    let llc = opt.stdout.take().map(|pipe| {
        Command::new(bin.join("llc"))
            .args(&cfg.llc_args)
            .arg("-o")
            .arg(obj)
            .arg("-")
            .stdin(pipe)
            .spawn()
            .expect("llc")
    });
    // opt reads the whole module before it prints.
    let sent = input.is_none_or(|text| opt.stdin.take().unwrap().write_all(text).is_ok());
    let out = opt.wait_with_output().expect("opt");
    let linked = llc.is_none_or(|mut llc| llc.wait().expect("llc").success());
    let printed = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() || !sent {
        panic!("opt {}\n{printed}", ll.display());
    }
    assert!(linked, "llc {}", ll.display());
    printed
}

/// The largest frame of a wasm object's functions: a function's parameters plus the locals it
/// declares. A browser's first tier gives every one of them a slot on the stack, live or not
/// (Safari 16 bytes, Chrome 4), so this, not the shadow stack, is what bounds how deep
/// translated calls can nest in a worker (winapi program.rs web_depth_limit; issue 3001).
/// 0 for an object without code; None for anything that isn't an object llc writes for us
/// (types of one byte only).
pub fn wasm_frame(obj: &[u8]) -> Option<u32> {
    fn leb(d: &[u8], p: &mut usize) -> Option<u32> {
        let mut r = 0u32;
        for shift in [0, 7, 14, 21, 28] {
            let b = *d.get(*p)?;
            *p += 1;
            r |= ((b & 0x7f) as u32) << shift;
            if b < 0x80 {
                return Some(r);
            }
        }
        None
    }
    // `n` value types, one byte each (numbers and vectors 0x7b..=0x7f, funcref, externref).
    fn types(d: &[u8], p: &mut usize, n: u32) -> Option<()> {
        let end = p.checked_add(n as usize)?;
        d.get(*p..end)?.iter().all(|&t| t >= 0x6f).then_some(())?;
        *p = end;
        Some(())
    }
    if obj.get(..8)? != b"\0asm\x01\0\0\0" {
        return None;
    }
    let (mut p, mut params, mut funcs, mut max) = (8, Vec::new(), Vec::new(), 0u32);
    while p < obj.len() {
        let id = obj[p];
        p += 1;
        let size = leb(obj, &mut p)? as usize;
        let sec = obj.get(p..p.checked_add(size)?)?;
        p += size;
        let mut q = 0;
        match id {
            // Types: 0x60, parameters, results.
            1 => {
                for _ in 0..leb(sec, &mut q)? {
                    (*sec.get(q)? == 0x60).then_some(())?;
                    q += 1;
                    let n = leb(sec, &mut q)?;
                    types(sec, &mut q, n)?;
                    params.push(n);
                    let results = leb(sec, &mut q)?;
                    types(sec, &mut q, results)?;
                }
            }
            // Functions: the type of each one the code section defines.
            3 => {
                for _ in 0..leb(sec, &mut q)? {
                    funcs.push(leb(sec, &mut q)?);
                }
            }
            // Code: per function its size, then groups of (count, type) locals, then the body.
            10 => {
                (leb(sec, &mut q)? as usize == funcs.len()).then_some(())?;
                for ty in &funcs {
                    let size = leb(sec, &mut q)? as usize;
                    let end = q.checked_add(size).filter(|&e| e <= sec.len())?;
                    let mut frame = *params.get(*ty as usize)?;
                    for _ in 0..leb(sec, &mut q)? {
                        frame = frame.saturating_add(leb(sec, &mut q)?);
                        types(sec, &mut q, 1)?;
                    }
                    (q <= end).then_some(())?;
                    q = end;
                    max = max.max(frame);
                }
            }
            _ => {}
        }
    }
    Some(max)
}

fn llvm_major(ver: &str) -> Option<u32> {
    let rest = ver.split("LLVM version ").nth(1)?;
    rest.split('.').next()?.parse().ok()
}

/// Find a `libLTO.dylib` compatible with `opt`'s LLVM version for macOS Mach-O ThinLTO.
fn darwin_liblto(bin: &Path, opt_ver: &str) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") || !Path::new("/usr/bin/ld").is_file() {
        return None;
    }
    if let Some(p) = bin.parent().map(|p| p.join("lib/libLTO.dylib"))
        && p.is_file()
    {
        return Some(p);
    }
    let want = llvm_major(opt_ver);
    for dir in ["/opt/homebrew/opt/llvm", "/usr/local/opt/llvm"] {
        let root = Path::new(dir);
        let lib = root.join("lib/libLTO.dylib");
        let alt_opt = root.join("bin/opt");
        if lib.is_file() && alt_opt.is_file() && llvm_major(&version(&alt_opt)) >= want {
            return Some(lib);
        }
    }
    None
}

fn partial_link(
    bin: &Path,
    out: &Path,
    threads: usize,
    target: &str,
    wasm_bodies: bool,
    liblto: Option<&Path>,
) {
    if let Some(liblto) = liblto {
        let ver = macos_version();
        let st = Command::new("/usr/bin/ld")
            .current_dir(out)
            .args([
                "-arch",
                "arm64",
                "-platform_version",
                "macos",
                &ver,
                &ver,
                "-lto_library",
            ])
            .arg(liblto)
            .args(["-r", "-filelist", "tcir-objs.rsp", "-o", "tcir-thin.o"])
            .status()
            .expect("Mach-O ThinLTO requires /usr/bin/ld");
        assert!(st.success(), "TCIR Mach-O ThinLTO partial link failed");
        return;
    }
    let wasm = target.starts_with("wasm32");
    let mut lld = if wasm {
        if let Some(path) = [bin.join("wasm-ld")].into_iter().find(|p| p.is_file()) {
            Command::new(path)
        } else {
            let mut cmd = Command::new(bin.join("rust-lld"));
            cmd.args(["-flavor", "wasm"]);
            cmd
        }
    } else if let Some(path) = [bin.join("ld.lld"), bin.join("gcc-ld/ld.lld")]
        .into_iter()
        .find(|p| p.is_file())
    {
        // llvm-tools ships a GNU-flavor wrapper in gcc-ld. Standalone LLVM
        // normally puts ld.lld alongside opt.
        Command::new(path)
    } else {
        let mut cmd = Command::new(bin.join("rust-lld"));
        cmd.args(["-flavor", "gnu"]);
        cmd
    };
    lld.current_dir(out)
        .args(["-r", "--lto-O2", "--lto-CGO2"])
        .arg(format!("--threads={threads}"))
        .arg(format!("--thinlto-jobs={threads}"));
    if is_x86(target) {
        lld.arg(format!("--mllvm={X86_FIXUP}"));
        lld.arg(format!("--mllvm={X86_NO_FMA_CONTRACT}"));
    }
    if wasm && wasm_bodies {
        lld.arg("--mllvm=-target-abi=experimental-mv");
    }
    let st = lld
        .args(["@tcir-objs.rsp", "-o", "tcir-thin.o"])
        .status()
        .expect("ThinLTO requires ld.lld, wasm-ld or rust-lld in the LLVM toolchain");
    assert!(st.success(), "TCIR ThinLTO partial link failed");
}

fn version(tool: &Path) -> String {
    let o = Command::new(tool)
        .arg("--version")
        .output()
        .unwrap_or_else(|_| panic!("{}", tool.display()));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Select before hashing. Both variants have the same object filename,
/// and every cross build still sees the portable source by default.
pub fn module_sources(dir: &Path, target: &str) -> Vec<PathBuf> {
    let checked = std::env::var("TCIR_CHECKED_DEPTH").is_ok_and(|v| v == "1");
    module_sources_with(dir, target, checked)
}

/// Like `module_sources`, with `checked` (`TCIR_CHECKED_DEPTH=1`) passed explicitly so tests can
/// check both modes for x86-64 and ARM64 without mutating process environment variables.
pub fn module_sources_with(dir: &Path, target: &str, checked: bool) -> Vec<PathBuf> {
    let mut lls = Vec::new();
    let mut native = HashSet::new();
    // TCIR_CHECKED_DEPTH=1 builds keep the checked depth-counter path (for ucdiff / finite
    // THESEUS_MAX_DEPTH runs) by selecting the portable checked `.ll` modules on both x86-64 and
    // ARM64 (paired with `cargo:rustc-cfg=tcir_checked_depth` so generated Rust matches).
    let variant = if target.starts_with("wasm32-") {
        "ll-wasm32"
    } else if target.starts_with("x86_64-") && !checked {
        "ll-x86_64"
    } else if is_aarch64(target) && !checked {
        "ll-aarch64"
    } else {
        ""
    };
    for entry in std::fs::read_dir(dir).expect("ir/") {
        let path = entry.expect("ir/ entry").path();
        match path.extension().and_then(|s| s.to_str()) {
            Some("ll") => lls.push(path),
            Some(ext) if ext == variant => {
                native.insert(path.with_extension("ll"));
            }
            _ => {}
        }
    }
    lls.sort();
    for path in &mut lls {
        if native.contains(path) {
            path.set_extension(variant);
        }
    }
    lls
}

fn main() {
    let t0 = Instant::now();
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("build.rs: no {k}"));
    let dir = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("ir");
    let out = PathBuf::from(env("OUT_DIR"));
    let target = env("TARGET");
    println!("cargo:rerun-if-changed=ir");
    println!("cargo:rustc-check-cfg=cfg(tcir_checked_depth)");
    if std::env::var("TCIR_CHECKED_DEPTH").is_ok_and(|v| v == "1") {
        println!("cargo:rustc-cfg=tcir_checked_depth");
    }
    for v in [
        // Target CPU and feature flags determine CARGO_CFG_TARGET_FEATURE.
        // Re-evaluate it before choosing cached objects after a flag change.
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "MACOSX_DEPLOYMENT_TARGET",
        "TCIR_LLVM_BIN",
        "TCIR_LLC_JOBS",
        "TCIR_THINLTO",
        "TCIR_CHECKED_DEPTH",
        "TCIR_EXTRA_LLC",
        "TCIR_CACHE",
        "TCIR_CACHE_DIR",
        "TCIR_CACHE_MAX_MB",
        "TCIR_CACHE_VERBOSE",
    ] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let thin_env = std::env::var("TCIR_THINLTO").ok();
    let mut thin = match thin_env.as_deref() {
        Some("0") => false,
        Some("1") => {
            assert!(
                thinlto_supported(&target),
                "TCIR_THINLTO=1 requires a Linux ELF, wasm32, or macOS ARM64 target, got {target}"
            );
            true
        }
        None => thinlto_supported(&target),
        Some(v) => panic!("TCIR_THINLTO={v}: expected 0 or 1"),
    };
    let bin = match std::env::var("TCIR_LLVM_BIN") {
        Ok(b) => std::env::current_dir().expect("build directory").join(b),
        Err(_) => {
            let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
            let o = Command::new(rustc)
                .args(["--print", "sysroot"])
                .output()
                .expect("rustc");
            let root = String::from_utf8(o.stdout).expect("sysroot");
            Path::new(root.trim())
                .join("lib/rustlib")
                .join(env("HOST"))
                .join("bin")
        }
    };
    let lls = module_sources(&dir, &target);
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    let native_ir = target.starts_with("x86_64-") || is_aarch64(&target);
    let opt_ver = version(&bin.join("opt"));
    let liblto = if thin && is_darwin_arm64(&target) {
        let found = darwin_liblto(&bin, &opt_ver);
        if found.is_none() {
            if thin_env.as_deref() == Some("1") {
                panic!(
                    "TCIR_THINLTO=1 on macOS requires libLTO.dylib alongside TCIR_LLVM_BIN or in /opt/homebrew/opt/llvm/lib"
                );
            }
            thin = false;
        }
        found
    } else {
        None
    };
    let mut cfg = Config::for_target(&target, &features, opt_ver);
    let wasm_bodies = lls
        .iter()
        .any(|p| p.extension().is_some_and(|s| s == "ll-wasm32"));
    if wasm_bodies {
        cfg.wasm_bodies();
    }
    let extra = std::env::var("TCIR_EXTRA_LLC").unwrap_or_default();
    cfg.extra_llc(&extra);
    if thin {
        if !extra.trim().is_empty() {
            println!(
                "cargo:warning=TCIR_EXTRA_LLC is ignored with ThinLTO (set TCIR_THINLTO=0 to run llc)"
            );
        }
        cfg.enable_thinlto();
    } else {
        cfg.version += &version(&bin.join("llc"));
    }
    let ckey = cfg.key();
    let sse = cfg.native_sse();
    let sse_key = sse.key();
    let cache = Cache::from_env();
    // At most cargo's job count (NUM_JOBS, from -j; TCIR_LLC_JOBS overrides): a big game's
    // builds run at -j1 to bound memory.
    let threads = std::env::var("TCIR_LLC_JOBS")
        .or_else(|_| std::env::var("NUM_JOBS"))
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let ext = if thin { "bc" } else { "o" };
    let objs: Vec<PathBuf> = lls
        .iter()
        .map(|l| out.join(l.file_name().unwrap()).with_extension(ext))
        .collect();
    // The largest frame of the objects linked (wasm_frame), from the cache or just compiled.
    // One that can't be measured fails the build: the page would bound nested calls for
    // frames it knows nothing of.
    let wasm = target.starts_with("wasm32");
    let frame = AtomicU32::new(0);
    let measure = |obj: &Path| {
        if wasm {
            let measured = std::fs::read(obj).ok().and_then(|o| wasm_frame(&o));
            let measured = measured
                .unwrap_or_else(|| panic!("{}: its frames can't be measured", obj.display()));
            frame.fetch_max(measured, Ordering::Relaxed);
        }
    };
    let next = AtomicUsize::new(0);
    let hits = AtomicUsize::new(0);
    let stored = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.min(lls.len()) {
            s.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(ll) = lls.get(k) else { return };
                    // Always read for native register-form targets (for_module / separate_loops).
                    let text = (thin || cache.is_some() || native_ir).then(|| {
                        std::fs::read(ll).unwrap_or_else(|e| panic!("{}: {e}", ll.display()))
                    });
                    let native = text.as_deref().is_some_and(|t| native_variant(ll, t));
                    let (cfg, ckey) = if native {
                        (&sse, &sse_key)
                    } else {
                        (&cfg, &ckey)
                    };
                    let input = text.map(|text| {
                        if thin {
                            thin_module(ll, text, wasm)
                        } else {
                            text
                        }
                    });
                    let tuned = input.as_deref().and_then(|ir| cfg.for_module(ir));
                    let tuned_key;
                    let (cfg, ckey) = if let Some(ref tuned) = tuned {
                        tuned_key = tuned.key();
                        (tuned, &tuned_key)
                    } else {
                        (cfg, ckey)
                    };
                    let key = input
                        .as_ref()
                        .filter(|_| cache.is_some())
                        .map(|text| object_key(ckey, text));
                    if let (Some(c), Some(key)) = (&cache, &key) {
                        if c.get(key, &objs[k]) {
                            hits.fetch_add(1, Ordering::Relaxed);
                            if !thin {
                                measure(&objs[k]);
                            }
                            continue;
                        }
                    }
                    compile(&bin, cfg, ll, &objs[k], thin, input.as_deref());
                    if !thin {
                        measure(&objs[k]);
                    }
                    if let (Some(c), Some(key)) = (&cache, &key) {
                        if c.put(key, &objs[k]) {
                            stored.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    // Remove stale inputs and any previous partial link when switching modes.
    let keep: HashSet<&PathBuf> = objs.iter().collect();
    if let Ok(rd) = std::fs::read_dir(&out) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "o" || x == "bc") && !keep.contains(&p) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
    let pkg = env("CARGO_PKG_NAME").replace('-', "_");
    let name = format!("tcir_{pkg}");
    let lib = out.join(format!("lib{name}.a"));
    let _ = std::fs::remove_file(&lib);
    // A response file: tens of thousands of objects overflow the command line.
    let rsp = out.join("tcir-objs.rsp");
    let list: String = objs
        .iter()
        .map(|p| format!("{}\n", p.file_name().unwrap().to_str().unwrap()))
        .collect();
    std::fs::write(&rsp, list).expect("tcir-objs.rsp");
    let members = if thin && !objs.is_empty() {
        partial_link(&bin, &out, threads, &target, wasm_bodies, liblto.as_deref());
        measure(&out.join("tcir-thin.o"));
        "tcir-thin.o"
    } else {
        "@tcir-objs.rsp"
    };
    let st = Command::new(bin.join("llvm-ar"))
        .current_dir(&out)
        .arg("crs")
        .arg(&lib)
        .arg(members)
        .status()
        .expect("llvm-ar");
    assert!(st.success(), "llvm-ar");
    let cpu_check_lib = if let Some(spec) = cpu_check_spec(&target, &features) {
        Some(build_cpu_check(&bin, &out, &target, &pkg, &spec))
    } else {
        let _ = std::fs::remove_file(out.join(format!("libtcir_cpu_{pkg}.a")));
        None
    };
    let unchecked = unchecked_x86_64_features(&target, &features);
    if !unchecked.is_empty() {
        println!(
            "cargo:warning=tcir: x86-64 startup CPU check covers up to x86-64-v3; unchecked target features: {}",
            unchecked.join(", ")
        );
    }
    let hits = hits.into_inner();
    let compiled = lls.len() - hits;
    let evicted = match &cache {
        Some(c) if compiled > 0 => c.evict(Duration::from_secs(3600)),
        _ => (0, 0),
    };
    let report = format!(
        "tcir: {} functions, {hits} cache hits, {compiled} compiled ({} stored), {} evicted ({} MB), {:.1} s, cache {}\n",
        lls.len(),
        stored.into_inner(),
        evicted.0,
        evicted.1 >> 20,
        t0.elapsed().as_secs_f64(),
        cache
            .as_ref()
            .map_or("off".to_string(), |c| c.dir.display().to_string())
    );
    let _ = std::fs::write(out.join("tcir-cache.txt"), &report);
    if std::env::var("TCIR_CACHE_VERBOSE").is_ok_and(|v| v == "1") {
        println!("cargo:warning={}", report.trim_end());
    }
    if wasm {
        println!("cargo:rustc-env=TCIR_FRAME={}", frame.into_inner());
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static={name}");
    if let Some(cpu_lib) = cpu_check_lib {
        println!("cargo:rustc-link-lib=static:+whole-archive={cpu_lib}");
    }
}
