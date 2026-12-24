// Written by tc (IR mode) from tc/src/codegen/tcir_build.rs, verbatim; edit it there.
//
// The generated crate's build.rs: compiles each `ir/t_<entry>.ll` (one function per module) with
// rustup's llvm-tools (`opt | llc -O2`; TCIR_LLVM_BIN=<dir> to use others) for $TARGET, in
// parallel (NUM_JOBS, or TCIR_LLC_JOBS), and links the objects as a static library.
// For x86-64, Rust target features selected at build time (e.g. -Ctarget-cpu=x86-64-v2)
// also enable SSE4 rounding, integer bit operations and hardware FMA for x87 residuals.
//
// TCIR_THINLTO=1 on x86_64-unknown-linux-gnu caches per-module bitcode and runs
// a native ThinLTO partial link over this PE before archiving. Rust's own LTO
// setting is independent. Only opt produces cached files in this mode.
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

use std::collections::HashSet;
use std::hash::{Hasher, SipHasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Bumped whenever what goes into an object changes outside the key's inputs, and with the
/// IR calling convention (runtime exit_kind.rs ABI; 2: EXIT_RET is 0; 3: the call depth at a
/// fixed offset).
const FORMAT: &[u8] = b"tcir-obj 3";

const X86_FIXUP: &str = "-fixup-byte-word-insts=false";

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
    // Only the selected per-module opt flag affects the artifact key.
    packed_divides: bool,
}

/// The JIT execution tests also use these x86-64 opt arguments.
pub const X86_64_PASSES: &str = "-passes=default<O2>,function(break-crit-edges,sink,simplifycfg)";

/// wasm32: O2, then critical edges split for llc (`Config::for_target`).
pub const WASM_PASSES: &str = "-passes=default<O2>,function(break-crit-edges)";

/// A counted dot product shares two widened stream addresses. SLP packs
/// the main loop, but the scalar tail can extract the same lane again at
/// several joins. A late GVN can reuse extracts on the incoming edges.
pub fn module_pipeline(ir: &str) -> Option<&'static str> {
    product_pipeline(ir).or_else(|| {
        ir.contains("_streamoffset = phi i64 ")
            .then_some("-passes=default<O2>,function(break-crit-edges,sink,simplifycfg,gvn)")
    })
}

/// Late straight-line strength reduction can share address products
/// after the main pipeline has simplified guest register arithmetic.
/// Reserve it for blocks with many variable strides. Running it on
/// sparse products can increase register pressure in unrelated loops.
fn product_pipeline(ir: &str) -> Option<&'static str> {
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

const LARGE_SLP_TREES: &str = "-slp-min-tree-size=8";

/// An ordered subtraction chain consumes one quotient at a time. On
/// x86-64, pairing just the divides and their inputs creates a shuffle
/// and extract sequence on the path to the next scalar subtraction.
/// Keep larger SLP trees eligible. Require a connected chain in one block.
pub fn quotient_pass(ir: &str) -> Option<&'static str> {
    const MIN_TERMS: usize = 8;
    let div = " = fdiv double ";
    ir.match_indices(div).nth(MIN_TERMS - 1)?;
    let mut quotient = None;
    let mut accumulator = None;
    let mut terms = 0;
    for line in ir.lines() {
        if !line.starts_with(' ') {
            quotient = None;
            accumulator = None;
            terms = 0;
        } else if let Some((v, _)) = line.split_once(div) {
            quotient = Some(v.trim());
        } else if let Some((v, inputs)) = line.split_once(" = fsub double ")
            && let Some((lhs, rhs)) = inputs.split_once(", ")
            && quotient.take() == Some(rhs)
        {
            terms = if accumulator == Some(lhs) {
                terms + 1
            } else {
                1
            };
            accumulator = Some(v.trim());
            if terms == MIN_TERMS {
                return Some(LARGE_SLP_TREES);
            }
        }
    }
    None
}

/// A Fixed frame guard selects scoped or ordered memory accesses. Move
/// its invariant branch outside the loop so that LICM can promote the
/// scoped accumulators separately from the volatile ordered accesses.
/// The serial exchange select needs the same invariant splitting.
pub fn frame_pass(ir: &str) -> Option<&'static str> {
    (ir.contains("_scoped, label %b") || ir.contains("!tc.exchange "))
        .then_some("-enable-nontrivial-unswitch")
}

/// Rotating the outer loop puts the seed load on the back edge and
/// introduces a loop-carried phi. Keep the load in the body so LLVM
/// can vectorize across independent results after the dot fully unrolls.
pub fn dot_pass(ir: &str) -> Option<&'static str> {
    ir.contains("!tc.nested.dot ")
        .then_some("-rotation-max-header-size=0")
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
    pub fn for_target(target: &str, features: &str, version: String) -> Self {
        let wasm = target.starts_with("wasm32");
        let triple = if wasm {
            "wasm32-unknown-unknown".to_string()
        } else {
            target.to_owned()
        };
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
        if matches!(
            target.split('-').next().unwrap_or_default(),
            "x86_64" | "x86_64h" | "i386" | "i486" | "i586" | "i686"
        ) {
            llc_args.push(X86_FIXUP.into());
        }
        // A compare can feed both a branch and the packed flags of a
        // later call. After O2 the latter use often lives in a PHI at a
        // join. Split critical edges so sink can put parity and the other
        // flag calculations on just the edge that needs them. Fold back
        // the empty splits. Keep this to the target measured so far.
        let pipeline = if target.starts_with("x86_64-") {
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
        if target.starts_with("x86_64-") {
            // Use the deployment target exposed by Cargo, even for local builds.
            // Keep a stable order for the cache. Only pass known LLVM spellings
            // and stay with 128-bit SSE alongside the ordered SSE inline asm.
            let mut attrs = Vec::new();
            for name in [
                "sse3", "ssse3", "sse4.1", "sse4.2", "popcnt", "bmi1", "bmi2", "lzcnt",
            ] {
                if features.split(',').any(|f| f == name) {
                    let llvm = if name == "bmi1" { "bmi" } else { name };
                    attrs.push(format!("+{llvm}"));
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
            packed_divides: false,
        }
    }

    /// Honor an explicit deployment CPU. Only resolve the build host for
    /// target-cpu=native. opt already reports it in the version string.
    pub fn tune_cpu(&mut self, encoded_flags: &str) {
        let mut flags = encoded_flags.split('\x1f');
        let mut cpu = None;
        while let Some(flag) = flags.next() {
            let option = match flag {
                "-C" | "--codegen" => flags.next(),
                _ => flag
                    .strip_prefix("-C")
                    .or_else(|| flag.strip_prefix("--codegen=")),
            };
            if let Some(name) = option.and_then(|s| s.strip_prefix("target-cpu=")) {
                cpu = Some(name);
            }
        }
        self.packed_divides = match cpu {
            Some("raptorlake") => true,
            Some("native") => self
                .version
                .lines()
                .any(|l| l.trim() == "Host CPU: raptorlake"),
            _ => false,
        };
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
    pub fn for_module(&self, ir: &[u8], fma: bool) -> Option<Self> {
        if self.opt_args[0] != X86_64_PASSES {
            return None;
        }
        let text = std::str::from_utf8(ir).ok()?;
        let pipeline = module_pipeline(text);
        let slp = if self.opt_args.iter().any(|a| a == LARGE_SLP_TREES) {
            None
        } else {
            // Raptor Lake benefits from packing more independent divides
            // even with scalar extraction. Deeper SLP search finds the
            // pairs without reassociating the ordered subtraction chain.
            quotient_pass(text).map(|flag| {
                if self.packed_divides {
                    "-slp-recursion-max-depth=32"
                } else {
                    flag
                }
            })
        };
        let passes = [frame_pass(text), dot_pass(text), slp];
        let machine = if self.llc_args.is_empty() {
            [None, None]
        } else {
            [placement_pass(text), reduction_pass(text)]
        };
        let bounded = !self.llc_args.is_empty() && text.contains("!tc.bounded.switch ");
        // Emit fused residuals only when the target supports FMA and AVX.
        let residuals =
            fma && (text.contains("@llvm.fma.f64(") || text.contains("@llvm.fma.v2f64("));
        if pipeline.is_none()
            && passes.iter().chain(&machine).all(Option::is_none)
            && !residuals
            && !bounded
        {
            return None;
        }
        let mut cfg = self.clone();
        if let Some(pipeline) = pipeline {
            cfg.opt_args[0] = pipeline.to_owned();
        }
        for flag in passes.into_iter().flatten() {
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
        if !residuals {
            return Some(cfg);
        }
        for args in [&mut cfg.opt_args, &mut cfg.llc_args] {
            // ThinLTO has no llc invocation.
            if args.is_empty() {
                continue;
            }
            if let Some(flag) = args.iter_mut().find(|a| a.starts_with("-mattr=")) {
                flag.push_str(",+fma");
            } else {
                args.push("-mattr=+fma".into());
            }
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
        hash128(&[
            FORMAT,
            opt.as_bytes(),
            llc.as_bytes(),
            self.version.as_bytes(),
        ])
    }
}

pub fn target_fma(target: &str, features: &str) -> bool {
    target.starts_with("x86_64-")
        && ["avx", "fma"]
            .iter()
            .all(|&name| features.split(',').any(|f| f == name))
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

/// LLD -r otherwise defaults to static relocations, even with opt's
/// -relocation-model=pic. Give the piped IR a stable, distinct module name.
/// tc emits no source_filename or module flags and uses metadata IDs 0..14.
fn thin_module(ll: &Path, mut text: Vec<u8>) -> Vec<u8> {
    let name = ll.file_name().unwrap().to_str().unwrap();
    text.splice(..0, format!("source_filename = \"{name}\"\n").bytes());
    text.extend_from_slice(
        b"\n!llvm.module.flags = !{!100}\n!100 = !{i32 8, !\"PIC Level\", i32 2}\n",
    );
    text
}

/// Specialize the portable x87 residual helpers on baseline x86-64.
/// Inline assembly confines FMA to the guarded arm. In particular, "sideeffect"
/// forbids speculating the instruction on a machine without FMA or AVX state.
/// Keep the original LLVM operation for the fallback and all other targets.
pub fn dynamic_fma(text: &mut Vec<u8>) -> bool {
    let Ok(ir) = std::str::from_utf8(text) else {
        return false;
    };
    if !ir.contains("; tc.residual.") {
        return false;
    }
    for (marker, op, ty) in [
        ("; tc.residual.mul\n", "vfmsub213sd", "double"), // a * b - r
        ("; tc.residual.div\n", "vfnmadd213sd", "double"), // -a * b + r
        ("; tc.residual.pair\n", "vfmsub213pd", "<2 x double>"),
    ] {
        if let Some(i) = std::str::from_utf8(text).unwrap().find(marker) {
            let branch = format!(
                r#"  %has = load atomic i8, ptr @tcir_has_fma unordered, align 1, !tbaa !2
  %hw = icmp ne i8 %has, 0
  br i1 %hw, label %fused, label %soft, !prof !606
fused:
  %e = call {ty} asm sideeffect "{op} $3, $2, $0", "=x,0,x,x"({ty} %a, {ty} %b, {ty} %r) nounwind willreturn memory(none)
  ret {ty} %e
soft:
"#
            );
            text.splice(i..i + marker.len(), branch.bytes());
        }
    }
    text.extend_from_slice(
        b"\n@tcir_has_fma = external global i8\n!606 = !{!\"branch_weights\", i32 128, i32 1}\n",
    );
    true
}

/// Compile to a native object, or keep opt's bitcode for ThinLTO. Piped input
/// is exactly the text hashed for the cache, including any target specialization.
fn compile(bin: &Path, cfg: &Config, ll: &Path, obj: &Path, thin: bool, input: Option<&[u8]>) {
    let _ = std::fs::remove_file(obj);
    let mut opt = Command::new(bin.join("opt"));
    opt.args(&cfg.opt_args).arg("-o");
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
    let sent = input.is_none_or(|text| opt.stdin.take().unwrap().write_all(text).is_ok());
    let ost = opt.wait().expect("opt");
    let linked = llc.is_none_or(|mut llc| llc.wait().expect("llc").success());
    assert!(ost.success() && sent, "opt {}", ll.display());
    assert!(linked, "llc {}", ll.display());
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

fn partial_link(bin: &Path, out: &Path, threads: usize) {
    // llvm-tools ships a GNU-flavor wrapper in gcc-ld. Standalone LLVM
    // normally puts ld.lld alongside opt.
    let mut lld = if let Some(path) = [bin.join("ld.lld"), bin.join("gcc-ld/ld.lld")]
        .into_iter()
        .find(|p| p.is_file())
    {
        Command::new(path)
    } else {
        let mut cmd = Command::new(bin.join("rust-lld"));
        cmd.args(["-flavor", "gnu"]);
        cmd
    };
    let st = lld
        .current_dir(out)
        .args(["-r", "--lto-O2", "--lto-CGO2"])
        .arg(format!("--threads={threads}"))
        .arg(format!("--thinlto-jobs={threads}"))
        .arg(format!("--mllvm={X86_FIXUP}"))
        .args(["@tcir-objs.rsp", "-o", "tcir-thin.o"])
        .status()
        .expect("TCIR_THINLTO requires ld.lld or rust-lld in the LLVM toolchain");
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
    let mut lls = Vec::new();
    let mut native = HashSet::new();
    for entry in std::fs::read_dir(dir).expect("ir/") {
        let path = entry.expect("ir/ entry").path();
        match path.extension().and_then(|s| s.to_str()) {
            Some("ll") => lls.push(path),
            Some("ll-x86_64") if target.starts_with("x86_64-") => {
                native.insert(path.with_extension("ll"));
            }
            _ => {}
        }
    }
    lls.sort();
    for path in &mut lls {
        if native.contains(path) {
            path.set_extension("ll-x86_64");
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
    for v in [
        // Target CPU and feature flags determine CARGO_CFG_TARGET_FEATURE.
        // Re-evaluate it before choosing cached objects after a flag change.
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "TCIR_LLVM_BIN",
        "TCIR_LLC_JOBS",
        "TCIR_THINLTO",
        "TCIR_CACHE",
        "TCIR_CACHE_DIR",
        "TCIR_CACHE_MAX_MB",
        "TCIR_CACHE_VERBOSE",
    ] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let thin = std::env::var("TCIR_THINLTO").is_ok_and(|v| v == "1");
    assert!(
        !thin || target == "x86_64-unknown-linux-gnu",
        "TCIR_THINLTO=1 requires x86_64-unknown-linux-gnu, got {target}"
    );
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
    let x86_64 = target.starts_with("x86_64-");
    let fma = target_fma(&target, &features);
    let mut cfg = Config::for_target(&target, &features, version(&bin.join("opt")));
    if x86_64 && let Ok(flags) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
        cfg.tune_cpu(&flags);
    }
    if thin {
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
                    let (cfg, ckey) = if ll.extension().is_some_and(|s| s == "ll-x86_64") {
                        (&sse, &sse_key)
                    } else {
                        (&cfg, &ckey)
                    };
                    let mut input = (thin || cache.is_some() || x86_64).then(|| {
                        let text =
                            std::fs::read(ll).unwrap_or_else(|e| panic!("{}: {e}", ll.display()));
                        if thin { thin_module(ll, text) } else { text }
                    });
                    let dynamic = x86_64 && !fma && input.as_mut().is_some_and(dynamic_fma);
                    let tuned = input.as_deref().and_then(|ir| cfg.for_module(ir, fma));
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
                            measure(&objs[k]);
                            continue;
                        }
                    }
                    compile(
                        &bin,
                        cfg,
                        ll,
                        &objs[k],
                        thin,
                        input.as_deref().filter(|_| thin || dynamic),
                    );
                    measure(&objs[k]);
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
    let name = format!("tcir_{}", env("CARGO_PKG_NAME").replace('-', "_"));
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
        partial_link(&bin, &out, threads);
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
}
