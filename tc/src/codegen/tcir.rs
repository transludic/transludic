//! tc IR mode (deusex-web traces/jit-NOTES.md, "tc IR v1"): whole functions lowered into the
//! JIT's region IR (front.rs `tcfn`) and compiled by its LLVM back end (llvm.rs `module_tc`)
//! instead of emitted as Rust text. The rest stay Rust mode; both share `FuncFn`.
//!
//! `TC_IR=all` or `TC_IR=<file>` (function entries in hex, one per line, `#` comments) picks
//! the functions to try; `TC_IR_SKIP=<file>` drops entries (bisecting against Rust mode). v1 is
//! all or nothing per function: one that doesn't lower whole stays Rust mode, and tc lists why
//! in `<crate>/ir/unlowered.txt` (`<crate>/ir/lowered.txt` the others). The crate's `build.rs`
//! (written here) compiles `<crate>/ir/*.ll` with rustup's llvm-tools and links them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

use anyhow::Result;
use iced_x86::{FlowControl, Mnemonic};

use super::CodeGen;
use super::func::{self, Func, Partition};
use crate::{Block, IP, front, ir, llvm, write_if_changed};

/// The functions TC_IR / TC_IR_SKIP pick.
pub struct Selection {
    all: bool,
    list: HashSet<u32>,
    skip: HashSet<u32>,
}

impl Selection {
    pub fn wants(&self, entry: u32) -> bool {
        (self.all || self.list.contains(&entry)) && !self.skip.contains(&entry)
    }
}

fn read_list(path: &str) -> HashSet<u32> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("TC_IR list {path}: {e}"));
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let h = l.trim_start_matches("0x");
            u32::from_str_radix(h, 16).unwrap_or_else(|e| panic!("TC_IR list {path}: {l}: {e}"))
        })
        .collect()
}

/// What keeps a module in Rust mode whatever TC_IR picks: 64-bit or flat DOS code, the Rust-only
/// instrumentation (coverage, call profiles, --trace), and TC_FOLD_LOW (runtime's guest-fold:
/// IR code adds guest addresses to `mem` unfolded; issue 2425).
#[derive(Clone, Copy, Default)]
pub(super) struct IrBlockers {
    pub long: bool,
    pub flat_dos: bool,
    pub coverage: bool,
    pub call_profile: bool,
    pub trace: bool,
    pub fold_low: bool,
}

/// Whether a module may lower functions to IR.
pub(super) fn ir_allowed(b: IrBlockers) -> bool {
    !(b.long || b.flat_dos || b.coverage || b.call_profile || b.trace || b.fold_low)
}

/// TC_IR's selection, or None (Rust mode only).
pub fn selection() -> Option<&'static Selection> {
    static SEL: std::sync::OnceLock<Option<Selection>> = std::sync::OnceLock::new();
    SEL.get_or_init(|| {
        let v = std::env::var("TC_IR").ok().filter(|v| !v.is_empty())?;
        let skip = std::env::var("TC_IR_SKIP")
            .ok()
            .filter(|v| !v.is_empty())
            .map(|p| read_list(&p))
            .unwrap_or_default();
        Some(if v == "all" {
            Selection {
                all: true,
                list: HashSet::new(),
                skip,
            }
        } else {
            Selection {
                all: false,
                list: read_list(&v),
                skip,
            }
        })
    })
    .as_ref()
}

/// One module's IR functions and the report.
#[derive(Default)]
pub struct Ir {
    pub regions: Vec<ir::Region>,
    /// entry, blocks, instructions
    pub lowered: Vec<(u32, usize, usize)>,
    /// entry, why, the instruction (address, mnemonic)
    pub unlowered: Vec<(u32, &'static str, Option<(u32, Mnemonic)>)>,
}

/// Whether `i` uses vector state IR mode doesn't take: MMX (front.rs's mm registers; llvm.rs
/// keeps only xmm and the x87 stack in a tc function's locals), or SSE when Rust mode leaves it
/// untranslated (no tc --sse in 32-bit code). x87 and translated SSE are lowered (llvm.rs
/// vec_copy).
fn vector_unsupported(i: &iced_x86::Instruction) -> bool {
    (0..i.op_count()).any(|k| {
        i.op_kind(k) == iced_x86::OpKind::Register && {
            let r = i.op_register(k);
            r.is_mm() || r.is_xmm() && !super::sse()
        }
    })
}

impl CodeGen<'_> {
    /// Lower `f` whole, or say why not.
    pub(super) fn try_ir(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> std::result::Result<ir::Region, (&'static str, Option<(u32, Mnemonic)>)> {
        if part.split.contains_key(&f.entry) {
            return Err(("split chunk", None));
        }
        if func::is_hooked(f.entry) {
            return Err(("hooked", None));
        }
        let mut code: Vec<(u32, &[crate::Instr])> = Vec::new();
        for &b in &f.blocks {
            let Some(is) = blocks.get(&b).and_then(func::instrs) else {
                return Err(("builtin block", None));
            };
            if is.iter().any(|i| !matches!(i.ip, IP::Flat(_))) {
                return Err(("segmented code", None));
            }
            code.push((b, is));
        }
        let first = |is: &[crate::Instr]| is.first().map(|i| (i.ip.to_addr(), i.iced.mnemonic()));
        for &(b, is) in &code {
            if let Some(i) = is.iter().find(|i| {
                let a = i.ip.to_addr();
                self.smc_sites.iter().any(|s| (s.start..s.end).contains(&a))
            }) {
                return Err(("smc site", Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            if let Some(i) = is.iter().find(|i| vector_unsupported(&i.iced)) {
                return Err(("mmx/sse", Some((i.ip.to_addr(), i.iced.mnemonic()))));
            }
            let Some(last) = is.last() else { continue };
            if part.jump_targets.contains_key(&last.ip.to_addr()) {
                return Err((
                    "jump table",
                    Some((last.ip.to_addr(), last.iced.mnemonic())),
                ));
            }
            // Rust mode's spin_wait() self-loop (gen_func_block_code).
            if last.iced.flow_control() == FlowControl::ConditionalBranch
                && func::near_target(&last.iced) == Some(b)
                && super::frame::is_spin_wait(is[..is.len() - 1].iter().map(|i| &i.iced))
            {
                return Err(("spin wait", first(is)));
            }
        }
        if func::spin_checks() && !func::spin_heads(f, part, blocks).is_empty() {
            return Err(("spin loop", None));
        }
        if func::loop_barriers() && !func::barrier_heads(self.module, f, part, blocks).is_empty() {
            return Err(("loop barrier", None));
        }
        let iced: Vec<(u32, Vec<iced_x86::Instruction>)> = code
            .iter()
            .map(|(b, is)| (*b, is.iter().map(|i| i.iced).collect()))
            .collect();
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            iced.iter().map(|(b, v)| (*b, &v[..])).collect();
        let formed =
            front::tcfn::form(f.entry, &refs).map_err(|e| (e.why, Some((e.at, e.mnemonic))))?;
        let (r, st) = front::tcfn::lower(&formed);
        if st.fallbacks != 0 {
            return Err(("fallback", None));
        }
        // mm0-7 (bits 8-15): not in llvm.rs's locals.
        if st.xmm & 0xff00 != 0 {
            return Err(("mmx", None));
        }
        llvm::tc_check(&r).map_err(|_| ("tc_check", None))?;
        ir::verify(&r).map_err(|_| ("verify", None))?;
        Ok(r)
    }

    /// f_X for an IR function: Rust mode's depth check (gen_wrapper), then the compiled code.
    pub(super) fn gen_ir_wrapper(&mut self, f: &Func) {
        let name = Self::func_name(f.entry);
        self.line(format!(
            "unsafe extern \"C-unwind\" {{ fn t_{e:x}(st: *mut u8, mem: *mut u8, entry: u32) -> u64; }}\n\
             pub fn {name}(ctx: &mut Context, entry: u32) -> u32 {{ \
             if ctx.depth >= runtime::max_depth() {{ return entry; }} ctx.depth += 1; \
             let r = runtime::tcir::enter(ctx, entry, {e:#x}, t_{e:x}); ctx.depth -= 1; r }}\n",
            e = f.entry
        ));
    }

    /// After the functions: the C entries IR code calls, `ir/*.ll`, the reports and build.rs.
    pub(super) fn finish_ir(&mut self, outdir: &str, ir: &Ir, part: &Partition) -> Result<()> {
        let dir = format!("{outdir}/ir");
        if ir.regions.is_empty() {
            clear_ir(outdir);
            return Ok(());
        }
        std::fs::create_dir_all(&dir)?;
        let cold = &self.cold;
        let called = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let resolve = |t: u32| -> Option<String> {
            let &o = part.owner.get(&t)?;
            if cold.contains(&o) {
                return None;
            }
            called.borrow_mut().insert(o);
            Some(format!("tcc_{o:x}"))
        };
        // Parts of about 64 functions: llc's time grows with module size, and build.rs runs
        // the parts in parallel.
        let mut names = Vec::new();
        for (k, chunk) in ir.regions.chunks(64).enumerate() {
            let refs: Vec<&ir::Region> = chunk.iter().collect();
            let ll = llvm::module_tc(&refs, &resolve);
            let name = format!("part_{k:03}.ll");
            write_if_changed(&format!("{dir}/{name}"), ll.as_bytes())?;
            names.push(name);
        }
        // Stale parts from a larger earlier run.
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.ends_with(".ll") && !names.contains(&n) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        for o in called.into_inner() {
            let name = Self::func_name(o);
            self.line(format!(
                "#[unsafe(no_mangle)] pub extern \"C-unwind\" fn tcc_{o:x}(st: *mut u8, entry: u32) -> u32 {{ \
                 unsafe {{ runtime::tcir::shim(st, entry, {name}) }} }}"
            ));
        }
        let mut lowered = String::from("# entry blocks instrs (tc IR mode)\n");
        for (e, b, n) in &ir.lowered {
            let _ = writeln!(lowered, "{e:x} {b} {n}");
        }
        write_if_changed(&format!("{dir}/lowered.txt"), lowered.as_bytes())?;
        let mut unl = String::from("# entry why at mnemonic (stayed Rust mode)\n");
        let mut why: BTreeMap<&str, usize> = BTreeMap::new();
        let mut mn: BTreeMap<String, usize> = BTreeMap::new();
        for (e, w, at) in &ir.unlowered {
            *why.entry(w).or_default() += 1;
            match at {
                Some((a, m)) => {
                    *mn.entry(format!("{w} {m:?}")).or_default() += 1;
                    let _ = writeln!(unl, "{e:x} {w} {a:x} {m:?}");
                }
                None => {
                    let _ = writeln!(unl, "{e:x} {w} - -");
                }
            }
        }
        write_if_changed(&format!("{dir}/unlowered.txt"), unl.as_bytes())?;
        let mut top: Vec<(usize, String)> = mn.into_iter().map(|(k, v)| (v, k)).collect();
        top.sort_unstable_by(|a, b| b.cmp(a));
        log::info!(
            "tc IR: {} of {} functions lowered; stayed Rust: {:?}; top: {:?}",
            ir.lowered.len(),
            ir.lowered.len() + ir.unlowered.len(),
            why,
            &top[..top.len().min(12)]
        );
        write_if_changed(&format!("{outdir}/build.rs"), BUILD_RS.as_bytes())?;
        Ok(())
    }
}

/// Removes what an earlier IR-mode run left in `outdir` (its `ir/` and the build.rs tc wrote),
/// so a run with nothing lowered, or a Rust-mode run, doesn't link stale IR objects.
pub(super) fn clear_ir(outdir: &str) {
    let _ = std::fs::remove_dir_all(format!("{outdir}/ir"));
    let b = format!("{outdir}/build.rs");
    if std::fs::read_to_string(&b).is_ok_and(|t| t.starts_with(BUILD_RS_MARK)) {
        let _ = std::fs::remove_file(b);
    }
}

/// How the build.rs tc writes starts (clear_ir removes only that one).
const BUILD_RS_MARK: &str = "// Written by tc (IR mode)";

/// The generated crate's build.rs in IR mode.
const BUILD_RS: &str = r#"// Written by tc (IR mode): compiles ir/*.ll with
// rustup's llvm-tools (opt -O2, llc -O2; TCIR_LLVM_BIN=<dir> to use others) for $TARGET, in
// parallel (NUM_JOBS, or TCIR_LLC_JOBS), and links them as a static library.
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("build.rs: no {k}"));
    let dir = PathBuf::from(env("CARGO_MANIFEST_DIR")).join("ir");
    let out = PathBuf::from(env("OUT_DIR"));
    let target = env("TARGET");
    println!("cargo:rerun-if-changed=ir");
    println!("cargo:rerun-if-env-changed=TCIR_LLVM_BIN");
    println!("cargo:rerun-if-env-changed=TCIR_LLC_JOBS");
    let bin = match std::env::var("TCIR_LLVM_BIN") {
        Ok(b) => PathBuf::from(b),
        Err(_) => {
            let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
            let o = Command::new(rustc).args(["--print", "sysroot"]).output().expect("rustc");
            let root = String::from_utf8(o.stdout).expect("sysroot");
            Path::new(root.trim()).join("lib/rustlib").join(env("HOST")).join("bin")
        }
    };
    let mut lls: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("ir/")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "ll"))
        .collect();
    lls.sort();
    let wasm = target.starts_with("wasm32");
    let triple = if wasm { "wasm32-unknown-unknown".to_string() } else { target.clone() };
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
    let next = std::sync::atomic::AtomicUsize::new(0);
    // At most cargo's job count (NUM_JOBS, from -j; TCIR_LLC_JOBS overrides): a big game's parts
    // take GBs each in opt/llc, and its builds run at -j1 to bound memory.
    let threads = std::env::var("TCIR_LLC_JOBS")
        .or_else(|_| std::env::var("NUM_JOBS"))
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let objs: Vec<PathBuf> = lls.iter().map(|l| out.join(l.file_name().unwrap()).with_extension("o")).collect();
    std::thread::scope(|s| {
        for _ in 0..threads.min(lls.len()) {
            s.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(ll) = lls.get(k) else { return };
                let bc = objs[k].with_extension("bc");
                let st = Command::new(bin.join("opt"))
                    .args(["-O2", &format!("-mtriple={triple}"), "-o"])
                    .arg(&bc)
                    .arg(ll)
                    .status()
                    .expect("opt");
                assert!(st.success(), "opt {}", ll.display());
                let st = Command::new(bin.join("llc"))
                    .args(&llc_args)
                    .arg("-o")
                    .arg(&objs[k])
                    .arg(&bc)
                    .status()
                    .expect("llc");
                assert!(st.success(), "llc {}", ll.display());
            });
        }
    });
    let name = format!("tcir_{}", env("CARGO_PKG_NAME").replace('-', "_"));
    let lib = out.join(format!("lib{name}.a"));
    let _ = std::fs::remove_file(&lib);
    let st = Command::new(bin.join("llvm-ar")).arg("crs").arg(&lib).args(&objs).status().expect("llvm-ar");
    assert!(st.success(), "llvm-ar");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static={name}");
}
"#;

#[cfg(test)]
mod tests {
    /// Each blocker alone keeps the module in Rust mode; TC_FOLD_LOW too (issue 2425).
    #[test]
    fn ir_blockers() {
        use super::{IrBlockers, ir_allowed};
        assert!(ir_allowed(IrBlockers::default()));
        let each: [fn(&mut IrBlockers); 6] = [
            |b| b.long = true,
            |b| b.flat_dos = true,
            |b| b.coverage = true,
            |b| b.call_profile = true,
            |b| b.trace = true,
            |b| b.fold_low = true,
        ];
        for (k, set) in each.iter().enumerate() {
            let mut b = IrBlockers::default();
            set(&mut b);
            assert!(!ir_allowed(b), "blocker {k}");
        }
    }

    /// F3: a Rust-mode run (or one with nothing lowered) removes an earlier IR run's `ir/` and
    /// tc's build.rs, and keeps a build.rs tc didn't write.
    #[test]
    fn clear_ir_removes_stale_ir_only() {
        let d = std::env::temp_dir().join(format!("tc-clear-ir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("ir")).unwrap();
        std::fs::write(d.join("ir/part_000.ll"), "define").unwrap();
        std::fs::write(d.join("build.rs"), super::BUILD_RS).unwrap();
        let out = d.to_str().unwrap();
        super::clear_ir(out);
        assert!(!d.join("ir").exists());
        assert!(!d.join("build.rs").exists());
        std::fs::write(d.join("build.rs"), "fn main() {}\n").unwrap();
        super::clear_ir(out);
        assert!(d.join("build.rs").exists(), "not tc's: kept");
        assert!(super::BUILD_RS.starts_with(super::BUILD_RS_MARK));
        let _ = std::fs::remove_dir_all(&d);
    }
}
