//! tc IR mode's per-function object cache: module texts (the key's input) depend only on their
//! own function and inlined dependencies, and the key (tcir_build.rs, the generated build.rs) covers every input.

use std::time::{Duration, SystemTime};

use super::tcir::modules;
use super::tcir_build::{Cache, Config, hash128, object_key};
use crate::{front, ir};

/// One tc function per (entry, bytes): a single block.
fn region(pc: u32, bytes: &[u8]) -> ir::Region {
    let mut d = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0);
    let mut v = Vec::new();
    while d.can_decode() {
        v.push(d.decode());
    }
    let blocks = [(pc, &v[..])];
    let f = front::tcfn::form(pc, &blocks).expect("formed");
    front::tcfn::lower(&f).0
}

// 0x1000: mov eax, 1 / ret      0x2000: call 0x1000 / ret      0x3000: add eax, ebx / ret
fn a() -> ir::Region {
    region(0x1000, &[0xb8, 1, 0, 0, 0, 0xc3])
}
fn b() -> ir::Region {
    // call rel32 to 0x1000 from 0x2005: 0x1000 - 0x2005 = -0x1005.
    region(0x2000, &[0xe8, 0xfb, 0xef, 0xff, 0xff, 0xc3])
}
fn c() -> ir::Region {
    region(0x3000, &[0x01, 0xd8, 0xc3])
}

fn resolve(t: u32) -> Option<String> {
    (t == 0x1000).then(|| "tcc_1000".to_string())
}

fn texts(rs: &[ir::Region]) -> std::collections::BTreeMap<String, String> {
    modules(rs, &resolve, Default::default()).collect()
}

/// A module with an IR function asks the runtime whether it may have one (ir_mode.rs: the
/// features such functions would ignore), once; one without doesn't.
#[test]
fn ir_modules_check_the_runtime_features() {
    let d = std::env::temp_dir().join(format!("tc-ir-mode-check-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (state, _) = super::tests_tcdos::instrs32(&[]);
    let part = super::func::Partition {
        jump_targets: Default::default(),
        funcs: Vec::new(),
        owner: Default::default(),
        emitted_blocks: 0,
        split: Default::default(),
    };
    for (regions, n) in [(vec![], 0), (vec![a(), c()], 1)] {
        let mut cg = super::CodeGen::new(&state, false, false, false);
        let ir = super::tcir::Ir {
            regions,
            ..Default::default()
        };
        cg.finish_ir(d.to_str().unwrap(), &ir, &part).unwrap();
        let checks = cg.buf.matches("runtime::ir_mode_check!();\n").count();
        assert_eq!(checks, n, "{}", cg.buf);
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn x87_mode_preserves_unrelated_modules() {
    for r in [a(), b(), c()] {
        let text = |exact| crate::llvm::module_tc_x87(&[&r], &resolve, exact);
        assert_eq!(text(false), text(true));
        assert!(!text(false).contains("branch_weights"));
    }
}

#[test]
fn modules_one_per_function_by_entry() {
    let m = texts(&[a(), b(), c()]);
    assert_eq!(
        m.keys().cloned().collect::<Vec<_>>(),
        ["t_1000.ll", "t_2000.ll", "t_3000.ll"]
    );
    // A one-call wrapper embeds its leaf privately. The leaf still has
    // exactly one public entry and can be compiled independently.
    let wrapper = &m["t_2000.ll"];
    assert!(wrapper.contains("define internal i64 @t_1000("));
    assert!(wrapper.contains("call i64 @t_1000("));
    assert!(!wrapper.contains("tcc_1000"));
    assert!(!m["t_3000.ll"].contains("t_1000"));
    for (n, t) in &m {
        let public = t
            .lines()
            .filter(|l| l.starts_with("define i64 @"))
            .collect::<Vec<_>>();
        assert_eq!(public.len(), 1, "{n}: one public function per module");
        assert!(public[0].starts_with(&format!("define i64 @{}(", n.trim_end_matches(".ll"))));
    }
    let separate = texts(&[b()]);
    assert!(separate["t_2000.ll"].contains("declare i32 @tcc_1000(ptr, i32)"));
    let modified = texts(&[region(0x1000, &[0xb8, 2, 0, 0, 0, 0xc3]), b(), c()]);
    assert_ne!(modified["t_2000.ll"], *wrapper);
    assert_eq!(modified["t_3000.ll"], m["t_3000.ll"]);
}

/// Reordering the functions or adding one changes no other function's module, so no other key.
#[test]
fn modules_stable_under_reorder_and_add() {
    let ab = texts(&[a(), b()]);
    let ba = texts(&[b(), a()]);
    let abc = texts(&[c(), a(), b()]);
    assert_eq!(ab, ba);
    for (n, t) in &ab {
        assert_eq!(&abc[n], t, "{n} changed when 0x3000 was added");
    }
}

fn cfg() -> Config {
    Config::for_target(
        "x86_64-unknown-linux-gnu",
        "",
        "LLVM version 21.1.8-rust-1.94.1-stable\n".into(),
    )
}

#[test]
fn x86_byte_load_workaround_is_target_specific() {
    let flag = "-fixup-byte-word-insts=false";
    for (target, x86) in [
        ("x86_64-unknown-linux-gnu", true),
        ("i686-pc-windows-msvc", true),
        ("aarch64-apple-darwin", false),
        ("wasm32-unknown-unknown", false),
    ] {
        let cfg = Config::for_target(target, "", String::new());
        assert!(cfg.opt_args.iter().all(|s| s != flag));
        assert_eq!(cfg.llc_args.iter().any(|s| s == flag), x86, "{target}");
        assert_eq!(cfg.native_sse().llc_args, cfg.llc_args);
    }
}

#[test]
fn x86_64_flag_sinking_changes_the_object_key() {
    let current = cfg();
    let mut previous = current.clone();
    previous.opt_args[0] = "-O2".into();
    assert_ne!(current.key(), previous.key());
    assert_ne!(current.native_sse().key(), previous.native_sse().key());
    assert!(current.opt_args[0].contains("break-crit-edges,sink,simplifycfg"));
    assert_eq!(current.llc_args[0], "-O2");
    for target in [
        "i686-pc-windows-msvc",
        "aarch64-apple-darwin",
        "wasm32-unknown-unknown",
    ] {
        let other = Config::for_target(target, "", String::new());
        assert_eq!(other.opt_args[0], "-O2");
    }
}

#[test]
fn cargo_features_select_and_key_x86_64_objects() {
    let target = "x86_64-unknown-linux-gnu";
    let build = |features| Config::for_target(target, features, cfg().version);
    let baseline = build("fxsr,sse,sse2");
    assert_eq!(baseline.key(), cfg().key());
    assert!(!baseline.llc_args.iter().any(|s| s.starts_with("-mattr=")));

    let features = "sse,sse2,ssse3,sse3,bmi1,bmi2,lzcnt,popcnt,sse4.2,sse4.1,avx2,fma";
    let tuned = build(features);
    let flag = "-mattr=+sse3,+ssse3,+sse4.1,+sse4.2,+popcnt,+bmi,+bmi2,+lzcnt";
    assert!(tuned.opt_args.iter().any(|s| s == flag));
    assert!(tuned.llc_args.iter().any(|s| s == flag));
    assert_ne!(baseline.key(), tuned.key());
    assert_ne!(baseline.native_sse().key(), tuned.native_sse().key());
    let reordered = build("sse3,ssse3,sse4.1,sse4.2,popcnt,bmi1,bmi2,lzcnt");
    assert_eq!(tuned.key(), reordered.key());

    for target in ["wasm32-unknown-unknown", "aarch64-apple-darwin"] {
        let other = |features| Config::for_target(target, features, String::new()).key();
        assert_eq!(other(features), other(""));
    }
}

fn residual_module() -> String {
    // FMUL dword [esi], FDIV dword [esi], RET. Both need a PC53 residual.
    let r = region(0x3000, &[0xd8, 0x0e, 0xd8, 0x36, 0xc3]);
    // FLD ST(0), FMUL ST(4), FXCH, FMUL ST(3), FXCH, two FISTPs.
    let pair = region(
        0x4000,
        &[
            0xd9, 0xc0, 0xd8, 0xcc, 0xd9, 0xc9, 0xd8, 0xcb, 0xd9, 0xc9, 0xdb, 0x1f, 0xdb, 0x5f, 4,
            0xc3,
        ],
    );
    crate::llvm::module_tc_target(&[&r, &pair], &resolve, false, true)
}

#[test]
fn generic_x86_fma_is_guarded_and_changes_the_cache_key() {
    use super::tcir_build::dynamic_fma;
    let old = residual_module();
    assert_eq!(old.matches("call double @llvm.fma.f64").count(), 2);
    assert!(!old.contains("tcir_has_fma"));
    let mut new = old.as_bytes().to_vec();
    assert!(dynamic_fma(&mut new));
    assert_ne!(object_key("cfg", old.as_bytes()), object_key("cfg", &new));
    let ir = std::str::from_utf8(&new).unwrap();
    assert_eq!(ir.matches("ptr @tcir_has_fma").count(), 3);
    assert_eq!(ir.matches("call <2 x double> @llvm.fma.v2f64").count(), 1);
    assert_eq!(ir.matches("call double @llvm.fma.f64").count(), 2);
    for instruction in ["vfmsub213sd", "vfnmadd213sd", "vfmsub213pd"] {
        assert_eq!(ir.matches(instruction).count(), 1);
    }
    assert!(!dynamic_fma(&mut new));
    let mut other = texts(&[a()])["t_1000.ll"].as_bytes().to_vec();
    assert!(!dynamic_fma(&mut other));
}

#[test]
fn hardware_fma_requires_target_support_and_an_exact_residual() {
    use super::tcir_build::target_fma;
    let x86 = "x86_64-unknown-linux-gnu";
    assert!(target_fma(x86, "sse2,fma,avx"));
    for other in ["", "avx2,fma", "avx,fma4", "sse2,avx"] {
        assert!(!target_fma(x86, other));
    }
    assert!(!target_fma("aarch64-apple-darwin", "avx,fma"));
    let call = b"call double @llvm.fma.f64(double %a, double %b, double %neg)";
    for mut base in [
        cfg(),
        Config::for_target(x86, "sse4.1", cfg().version).native_sse(),
    ] {
        assert!(base.for_module(b"fmul double %a, %b", true).is_none());
        let tuned = base.for_module(call, true).unwrap();
        let pair = base
            .for_module(b"call <2 x double> @llvm.fma.v2f64(", true)
            .unwrap();
        assert_eq!(pair.key(), tuned.key());
        assert_ne!(base.key(), tuned.key());
        for args in [&tuned.opt_args, &tuned.llc_args] {
            let attrs = args
                .iter()
                .filter(|s| s.starts_with("-mattr="))
                .collect::<Vec<_>>();
            assert_eq!(attrs.len(), 1);
            assert!(attrs[0].ends_with("+fma"));
            assert_eq!(
                attrs[0].contains("sse4.1"),
                base.opt_args.iter().any(|s| s.contains("sse4.1"))
            );
        }
        base.enable_thinlto();
        let thin = base.for_module(call, true).unwrap();
        assert!(thin.llc_args.is_empty());
        assert_ne!(base.key(), thin.key());
        assert!(thin.opt_args.iter().any(|s| s.ends_with("+fma")));
    }
}

#[test]
fn bounded_switch_native_cache_key() {
    let mark = b"], !tc.bounded.switch !{}";
    for mut base in [cfg(), cfg().native_sse()] {
        assert!(
            base.for_module(b"switch i32 %v, label %m []", false)
                .is_none()
        );
        let tuned = base.for_module(mark, false).unwrap();
        assert_eq!(tuned.opt_args, base.opt_args);
        assert_eq!(
            &tuned.llc_args[base.llc_args.len()..],
            ["-jump-table-density=2", "-max-jump-table-size=8192"]
        );
        assert_ne!(
            object_key(&base.key(), mark),
            object_key(&tuned.key(), mark)
        );
        base.enable_thinlto();
        assert!(base.for_module(mark, false).is_none());
    }
    for target in ["aarch64-unknown-linux-gnu", "wasm32-unknown-unknown"] {
        assert!(
            Config::for_target(target, "", String::new())
                .for_module(mark, false)
                .is_none()
        );
    }
}

#[test]
fn machine_passes_only_change_native_x86_llc() {
    for (mark, flag) in [
        (
            "!tc.load.branch.chain = !{}",
            "-tail-dup-placement-threshold=4",
        ),
        (
            "br label %b1, !llvm.loop !10, !tc.move.reduction !{}",
            "-x86-cmov-converter=false",
        ),
    ] {
        let mark = mark.as_bytes();
        for mut base in [cfg(), cfg().native_sse()] {
            assert!(base.for_module(b"br label %next", false).is_none());
            let tuned = base.for_module(mark, false).unwrap();
            assert_eq!(tuned.opt_args, base.opt_args);
            assert_eq!(tuned.llc_args.last().unwrap(), flag);
            assert_ne!(
                object_key(&base.key(), mark),
                object_key(&tuned.key(), mark)
            );
            base.enable_thinlto();
            assert!(base.for_module(mark, false).is_none());
        }
        for target in ["aarch64-unknown-linux-gnu", "wasm32-unknown-unknown"] {
            let other = Config::for_target(target, "", String::new());
            assert!(other.for_module(mark, false).is_none());
        }
    }
}

#[test]
fn unswitch_scoped_frames_and_conditional_exchanges_and_key_the_pass() {
    let ir = b"br i1 %b4_separate, label %b6_scoped, label %b6_ordered, !prof !5";
    let exchange = b"select i1 %serial, i32 %carried, i32 %read, !tc.exchange !{}";
    let pass = "-enable-nontrivial-unswitch";
    for mut base in [cfg(), cfg().native_sse()] {
        for thin in [false, true] {
            if thin {
                base.enable_thinlto();
            }
            let ordinary = b"br i1 %guard, label %range7_serial, label %range7_ordinary";
            assert!(base.for_module(ordinary, false).is_none());
            let tuned = base.for_module(ir, false).unwrap();
            assert_eq!(base.for_module(exchange, false).unwrap().key(), tuned.key());
            assert_eq!(tuned.opt_args.last().unwrap(), pass);
            assert_eq!(tuned.llc_args, base.llc_args);
            assert_ne!(object_key(&tuned.key(), ir), object_key(&base.key(), ir));

            // The module can require both FMA residuals and unswitching.
            let both = [ir.as_slice(), b"\ncall double @llvm.fma.f64("].concat();
            assert_eq!(base.for_module(&both, false).unwrap().key(), tuned.key());
            let fused = base.for_module(&both, true).unwrap();
            assert!(fused.opt_args.iter().any(|a| a == pass));
            assert!(fused.opt_args.iter().any(|a| a.ends_with("+fma")));
            assert_ne!(tuned.key(), fused.key());
        }
    }
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(ir, false).is_none());
        assert!(other.for_module(exchange, false).is_none());
    }
}

#[test]
fn thinlto_keys_the_prelink_bitcode() {
    let native = cfg();
    let mut thin = native.clone();
    thin.enable_thinlto();
    assert_ne!(native.key(), thin.key());
    assert_ne!(thin.key(), thin.native_sse().key());
    for flag in ["-module-summary", "-module-hash"] {
        assert!(thin.opt_args.iter().any(|a| a == flag));
    }
    let mut tuned = Config::for_target("x86_64-unknown-linux-gnu", "bmi1", native.version);
    tuned.enable_thinlto();
    assert!(tuned.opt_args.iter().any(|a| a == "-mattr=+bmi"));
    assert_ne!(thin.key(), tuned.key());
}

#[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
#[test]
fn thinlto_switches_cache_and_links_a_pie() {
    use std::{fs, path::Path, process::Command};

    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{cmd:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let target = "x86_64-unknown-linux-gnu";
    let root = run(Command::new("rustc").args(["--print", "sysroot"]));
    let bin = Path::new(std::str::from_utf8(&root).unwrap().trim())
        .join("lib/rustlib")
        .join(target)
        .join("bin");
    if !bin.join("opt").is_file() || Command::new("cc").arg("--version").output().is_err() {
        eprintln!("ThinLTO link test requires rustup llvm-tools and cc");
        return;
    }
    let d = scratch("thin");
    let out = d.join("out");
    let ir = d.join("ir");
    fs::create_dir(&out).unwrap();
    fs::create_dir(&ir).unwrap();
    fs::write(ir.join("t_2000.ll"), "wrong target").unwrap();
    // Taking the address of local data catches a missing PIC module flag.
    fs::write(
        ir.join("t_2000.ll-x86_64"),
        r#"
declare i64 @t_1000(ptr, ptr, i32)
@data = private constant i32 42
define ptr @address() {
  br i1 true, label %b1_scoped, label %b1_ordered
b1_scoped:
  ret ptr @data
b1_ordered:
  ret ptr null
}
define i64 @invoke(ptr %st, ptr %mem) {
  %r = call i64 @t_1000(ptr %st, ptr %mem, i32 4096)
  ret i64 %r
}
"#,
    )
    .unwrap();
    // Exercise both the ordinary and the ThinLTO path with the actual helpers.
    // Isolate those functions so the test needs no guest CPU or runtime.
    let module = residual_module();
    let mut helpers = format!(
        "{}declare double @llvm.fma.f64(double, double, double)\n",
        crate::llvm::FOOTER
    );
    helpers += "declare <2 x double> @llvm.fma.v2f64(<2 x double>, <2 x double>, <2 x double>)\n";
    for (kind, ty) in [
        ("mul", "double"),
        ("div", "double"),
        ("pair", "<2 x double>"),
    ] {
        let sig = format!("define internal {ty} @tcir_residual_{kind}");
        let (_, text) = module.split_once(&sig).unwrap();
        let (body, _) = text.split_once("\n}").unwrap();
        helpers += &format!("{sig}{body}\n}}\n");
        helpers += &format!(
            "define {ty} @probe_{kind}({ty} %a, {ty} %b, {ty} %r) {{
  %v = call {ty} @tcir_residual_{kind}({ty} %a, {ty} %b, {ty} %r)
  ret {ty} %v
}}\n"
        );
    }
    let caller = ir.join("t_2000.ll-x86_64");
    fs::write(&caller, fs::read_to_string(&caller).unwrap() + &helpers).unwrap();
    fs::write(
        d.join("main.c"),
        r#"
#include <stdint.h>
#include <math.h>
#include <string.h>
_Atomic unsigned char tcir_has_fma;
extern double probe_mul(double, double, double);
extern double probe_div(double, double, double);
typedef double pair __attribute__((vector_size(16)));
extern pair probe_pair(pair, pair, pair);
static int check(double got, double want) {
    return isnan(want) ? !isnan(got) : memcmp(&got, &want, sizeof(double));
}
extern const int *address(void);
extern uint64_t invoke(void *, void *);
int main(void) {
    double vals[] = {0., -0., 0x1p-1074, 0x1p-1022, 0x1.0000000000001p0,
                     -0x1.0000001p0, -1., 3., 7., 0x1p512, INFINITY, NAN};
    int detected = __builtin_cpu_supports("avx") && __builtin_cpu_supports("fma");
    for (int hw = 0; hw <= detected; hw++) {
        tcir_has_fma = hw;
        for (int i = 0; i < sizeof(vals)/sizeof(double); i++) {
            for (int j = 0; j < sizeof(vals)/sizeof(double); j++) {
                double a = vals[i], b = vals[j], p = a*b, q = a/b;
                if (check(probe_mul(a,b,p), fma(a,b,-p))) return 2;
                if (check(probe_div(q,b,a), fma(-q,b,a))) return 3;
                pair e = probe_pair((pair){a,a}, (pair){b,-b}, (pair){p,-p});
                if (check(e[0], fma(a,b,-p)) || check(e[1], fma(a,-b,p))) return 4;
            }
        }
    }
    uint32_t st[256] = {0}, pc = 123;
    return (uint32_t)invoke(st, &pc) != 123 || st[0] != EXPECT || st[6] != 4 || *address() != 42;
}
"#,
    )
    .unwrap();
    let script = d.join("build");
    run(Command::new("rustc")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["--edition=2024", "src/codegen/tcir_build.rs", "-o"])
        .arg(&script));
    let mut cmd = Command::new(&script);
    cmd.env("CARGO_MANIFEST_DIR", &d)
        .env("CARGO_PKG_NAME", "cache")
        .env("TARGET", target)
        .env("OUT_DIR", &out)
        .env("TCIR_LLVM_BIN", bin)
        .env("CARGO_CFG_TARGET_FEATURE", "sse2")
        .env("TCIR_CACHE", "1")
        .env("TCIR_CACHE_DIR", d.join("cache"))
        .env("TCIR_LLC_JOBS", "1");
    // Change only the callee last. Cached caller bitcode must import the new body.
    for (mode, hits, value) in [(0, 0, 1), (1, 0, 1), (0, 2, 1), (1, 2, 1), (1, 1, 2)] {
        let callee = region(0x1000, &[0xb8, value, 0, 0, 0, 0xc3]);
        fs::write(ir.join("t_1000.ll"), &texts(&[callee])["t_1000.ll"]).unwrap();
        let output = run(cmd.env("TCIR_THINLTO", mode.to_string()));
        assert!(
            String::from_utf8_lossy(&output).contains("cargo:rerun-if-env-changed=TCIR_THINLTO")
        );
        let report = fs::read_to_string(out.join("tcir-cache.txt")).unwrap();
        assert!(report.contains(&format!("{hits} cache hits")), "{report}");
        assert_eq!(out.join("tcir-thin.o").exists(), mode == 1);
        assert_eq!(out.join("t_1000.bc").exists(), mode == 1);
        assert_eq!(out.join("t_1000.o").exists(), mode == 0);
        run(Command::new("cc")
            .current_dir(&d)
            .arg(format!("-DEXPECT={value}"))
            .args([
                "-fPIE",
                "-pie",
                "main.c",
                "out/libtcir_cache.a",
                "-lm",
                "-o",
                "run",
            ]));
        run(&mut Command::new(d.join("run")));
    }
    let bad = cmd
        .env("TARGET", "aarch64-unknown-linux-gnu")
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("TCIR_THINLTO=1 requires"));
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn hash_is_fixed_and_length_prefixed() {
    // A golden value: the key must not drift between builds of build.rs (SipHash-2-4 is specified).
    assert_eq!(hash128(&[b"abc"]), hash128(&[b"abc"]));
    assert_eq!(hash128(&[b"abc"]).len(), 32);
    assert_eq!(hash128(&[b"abc"]), "10332531109e9a6081cc612ccf2ea377");
    assert_ne!(hash128(&[b"ab", b"c"]), hash128(&[b"a", b"bc"]));
}

/// Every input of the object changes the key: the module bytes, the opt and llc arguments
/// (triple, features) and the tool version.
#[test]
fn key_covers_every_input() {
    let ll = texts(&[a()])["t_1000.ll"].clone();
    let base = object_key(&cfg().key(), ll.as_bytes());
    assert_eq!(base, object_key(&cfg().key(), ll.as_bytes()));
    assert_ne!(
        base,
        object_key(&cfg().key(), ll.replace("i32 1", "i32 2").as_bytes())
    );
    let mut o = cfg();
    o.opt_args[0] = "-O3".into();
    let mut l = cfg();
    l.llc_args.push("-mattr=+avx2".into());
    let mut w = cfg();
    w.llc_args[2] = "-mtriple=wasm32-unknown-unknown".into();
    let mut v = cfg();
    v.version = "LLVM version 22.1.0\n".into();
    // An argument moved from opt to llc is a different configuration too.
    let mut m = cfg();
    m.llc_args.push(m.opt_args.pop().unwrap());
    for (what, c) in [
        ("opt", o),
        ("native SSE", cfg().native_sse()),
        ("llc", l),
        ("triple", w),
        ("version", v),
        ("split", m),
    ] {
        assert_ne!(base, object_key(&c.key(), ll.as_bytes()), "{what}");
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("tc-tcir-cache-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn age(p: &std::path::Path, secs: u64) {
    let f = std::fs::File::open(p).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn cache_put_get() {
    let d = scratch("pg");
    let cache = Cache {
        dir: d.join("c"),
        max_bytes: 1 << 20,
    };
    let obj = d.join("a.o");
    std::fs::write(&obj, b"object a").unwrap();
    let k = "0123456789abcdef0123456789abcdef";
    let out = d.join("out.o");
    assert!(!cache.get(k, &out), "empty cache");
    assert!(cache.put(k, &obj));
    assert_eq!(
        cache.path(k),
        d.join("c/01/0123456789abcdef0123456789abcdef.o")
    );
    age(&cache.path(k), 7200);
    assert!(cache.get(k, &out));
    assert_eq!(std::fs::read(&out).unwrap(), b"object a");
    // A hit marks the entry used.
    let t = std::fs::metadata(cache.path(k))
        .unwrap()
        .modified()
        .unwrap();
    assert!(SystemTime::now().duration_since(t).unwrap() < Duration::from_secs(600));
    // A second hit at the same path replaces the old link instead of writing through it.
    let k2 = "fedcba9876543210fedcba9876543210";
    std::fs::write(&obj, b"object b").unwrap();
    assert!(cache.put(k2, &obj));
    assert!(cache.get(k2, &out));
    assert_eq!(std::fs::read(&out).unwrap(), b"object b");
    assert_eq!(std::fs::read(cache.path(k)).unwrap(), b"object a");
    // No temp files left behind.
    let left: Vec<_> = std::fs::read_dir(d.join("c/01"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn cache_evicts_least_recently_used() {
    let d = scratch("ev");
    let cache = Cache {
        dir: d.join("c"),
        max_bytes: 3000,
    };
    let obj = d.join("x.o");
    std::fs::write(&obj, vec![0u8; 1000]).unwrap();
    let keys: Vec<String> = (0..5)
        .map(|i| format!("{i:02x}{}", "0".repeat(30)))
        .collect();
    for (i, k) in keys.iter().enumerate() {
        assert!(cache.put(k, &obj));
        // keys[0] is the oldest, keys[4] the newest; keys[4] was used just now.
        if i < 4 {
            age(&cache.path(k), 10_000 - 1000 * i as u64);
        }
    }
    let tmp = d.join("c/00/.tmp-1-0-dead");
    std::fs::write(&tmp, b"x").unwrap();
    age(&tmp, 7200);
    // 5000 bytes over a 3000 cap: down to 2700 or less, oldest first, the fresh one kept.
    assert_eq!(cache.evict(Duration::from_secs(3600)), (3, 3000));
    let have: Vec<bool> = keys.iter().map(|k| cache.path(k).exists()).collect();
    assert_eq!(have, [false, false, false, true, true]);
    assert!(!tmp.exists(), "a dead build's temp file goes");
    // Under the cap: nothing more.
    assert_eq!(cache.evict(Duration::from_secs(3600)), (0, 0));
    // Fresh entries are never evicted, even over the cap.
    let small = Cache {
        dir: d.join("c"),
        max_bytes: 100,
    };
    age(&cache.path(&keys[3]), 0);
    assert_eq!(small.evict(Duration::from_secs(3600)), (0, 0));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sse_variant_selected_by_build_target() {
    use super::tcir_build::module_sources;
    let d = scratch("sse");
    // addps is LLVM's fadd for every target: one module.
    let addps = region(0x4000, &[0x0f, 0x58, 0xc1, 0xc3]);
    let m = texts(&[a(), addps]);
    assert_eq!(m.len(), 2);
    assert!(m["t_4000.ll"].contains("fadd <4 x float>"));
    // cvttps2dq xmm0, xmm1: the instruction itself on x86-64.
    let cvt = region(0x4000, &[0xf3, 0x0f, 0x5b, 0xc1, 0xc3]);
    let m = texts(&[a(), cvt]);
    assert_eq!(m.len(), 3);
    assert!(m["t_4000.ll"].contains("@llvm.fptosi.sat.v4i32.v4f32("));
    assert!(m["t_4000.ll-x86_64"].contains("@llvm.x86.sse2.cvttps2dq("));
    for (n, ll) in &m {
        std::fs::write(d.join(n), ll).unwrap();
    }
    for (target, name) in [
        ("x86_64-unknown-linux-gnu", "t_4000.ll-x86_64"),
        ("aarch64-apple-darwin", "t_4000.ll"),
        ("wasm32-unknown-unknown", "t_4000.ll"),
    ] {
        assert_eq!(
            module_sources(&d, target),
            [d.join("t_1000.ll"), d.join(name)]
        );
    }
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn inline_leaf_cache_dependencies() {
    let caller = || {
        region(
            0x2000,
            &[
                0xe8, 0xfb, 0xef, 0xff, 0xff, 0xe8, 0xf6, 0xef, 0xff, 0xff, 0xc3,
            ],
        )
    };
    let rendered = texts(&[caller(), a(), c()]);
    let linked = &rendered["t_2000.ll"];
    assert_eq!(linked.matches("call i64 @t_1000(").count(), 2);
    assert!(linked.contains("define internal i64 @t_1000("));
    assert!(rendered["t_1000.ll"].contains("define i64 @t_1000("));
    assert_eq!(rendered, texts(&[c(), a(), caller()]));
    let changed = texts(&[caller(), region(0x1000, &[0xb8, 2, 0, 0, 0, 0xc3]), c()]);
    assert_ne!(linked, &changed["t_2000.ll"]);
    assert_eq!(rendered["t_3000.ll"], changed["t_3000.ll"]);

    // A call to a different owner or a dispatch target must go through
    // the same wrapper as an unresolved call without a visible body.
    for owner in [None, Some("tcc_1001".to_owned())] {
        let entries = [a(), caller()];
        let output = modules(&entries, &|_| owner.clone(), Default::default())
            .collect::<std::collections::HashMap<_, _>>();
        assert!(!output["t_2000.ll"].contains("call i64 @t_1000("));
    }
    let count = |region: &mut ir::Region| {
        let ops = &mut region.blocks[0].ops;
        ops.insert(ops.len() - 1, ir::Op::Count([1, 0]));
        ir::verify(region).unwrap();
    };
    for case in 0..6 {
        let (mut r, mut l) = (caller(), a());
        match case {
            0 => l.split = true,
            1 => l.entries.clear(),
            2 => count(&mut l),
            3 => count(&mut r),
            4 => l = region(0x1000, &[0xe8, 0xfb, 0x1f, 0, 0, 0xc3]),
            _ => {
                let Some(ir::Op::Br(ir::Target::Out(exit))) = l.blocks[0].ops.last_mut() else {
                    panic!("expected ret");
                };
                exit.kind = ir::EXIT_GUARD;
            }
        }
        let output = texts(&[r, l]);
        let caller = &output["t_2000.ll"];
        assert!(!caller.contains("define internal i64 @t_1000("));
        if case < 4 {
            assert!(caller.contains("call i32 @tcc_1000("), "case {case}");
        } else {
            // A nested call or guard requires full exit processing.
            assert!(caller.contains("declare i64 @t_1000("));
            assert!(caller.contains("call i32 @tcir_finish("));
        }
    }
}

#[test]
fn inline_tiny_siblings() {
    // One call each to the two integer leaves. The resolver knows both.
    let caller = region(
        0x2000,
        &[0xe8, 0xfb, 0xef, 0xff, 0xff, 0xe8, 0xf6, 0x0f, 0, 0, 0xc3],
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let linked = |entries: &[ir::Region]| {
        modules(entries, &resolve, Default::default())
            .find(|(name, _)| name == "t_2000.ll")
            .unwrap()
            .1
    };
    let body = linked(&[caller.clone(), a(), c()]);
    assert_eq!(body, linked(&[c(), a(), caller.clone()]));
    assert!(body.contains("define internal i64 @t_1000("));
    assert!(body.contains("define internal i64 @t_3000("));
    assert_eq!(body.matches("load atomic volatile i32,").count(), 2);
    assert!(!body.contains("@tcc_"));
    // Keep the small site eligible if the other target needs a depth frame.
    let other = region(0x3000, &[0x0f, 0x31, 0xc3]); // rdtsc; ret
    let mixed = linked(&[caller, a(), other]);
    assert!(mixed.contains("define internal i64 @t_1000("));
    assert!(mixed.contains("declare i64 @t_3000("));
    assert!(mixed.contains("call i32 @tcir_finish("));
}

#[test]
fn pe_abi_flags_only_at_calls_and_returns() {
    use ir::{Op, P_FLAGS, Target};
    for mut r in [c(), b()] {
        let before = texts(&[r.clone()]);
        let mut chunk = r.clone();
        chunk.split = true;
        let old = texts(&[chunk.clone()]);
        super::tcir::pe_call_flags(&mut chunk);
        assert_eq!(old, texts(&[chunk]));
        super::tcir::pe_call_flags(&mut r);
        ir::verify(&r).unwrap();
        for block in &r.blocks {
            let flags = match block.ops.last().unwrap() {
                Op::Call(c) => c.exit.state[P_FLAGS as usize],
                Op::Br(Target::Out(x)) if x.kind == ir::EXIT_RET => x.state[P_FLAGS as usize],
                _ => continue,
            };
            assert!(matches!(block.ops[flags as usize], Op::Const(0)));
        }
        assert_ne!(before, texts(&[r]));
    }
    // add eax, ebx / jmp 0x5000 can carry live flags across a tail jump.
    let mut jump = region(0x4000, &[0x01, 0xd8, 0xe9, 0xf9, 0x0f, 0, 0]);
    let before = texts(&[jump.clone()]);
    super::tcir::pe_call_flags(&mut jump);
    assert_eq!(before, texts(&[jump]));
}

#[test]
fn indirect_leaf_hints() {
    let caller = || region(0x2000, &[0xff, 0x14, 0x8d, 0, 0x40, 0, 0, 0xc3]); // call [ecx*4+0x4000]
    let mut image = vec![0; 0x4000];
    image.extend_from_slice(&0x1000u32.to_le_bytes());
    let entries = [a(), caller(), c()];
    let body = |data: &[u8]| {
        let plan = crate::llvm::Indirect::new(&entries, data, |_| true);
        modules(&entries, &resolve, plan)
            .find(|(name, _)| name == "t_2000.ll")
            .unwrap()
            .1
    };
    let first = body(&image);
    assert!(first.contains("call i32 @tcic_1000("));
    assert!(!first.contains("call i32 @tcic_3000("));
    image.extend_from_slice(&0x3000u32.to_le_bytes());
    assert!(body(&image).contains("call i32 @tcic_3000("));
    assert!(!body(&image[..0x4003]).contains("@tcic_"));
    let cold = crate::llvm::Indirect::new(&entries, &image, |_| false);
    assert!(cold.targets().is_empty());

    // A vtable's second slot: lea edx,[eax*8+0x4000]; mov ecx,[ebx]; call [ecx+4].
    let vtable = region(
        0x2000,
        &[
            0x8d, 0x14, 0xc5, 0, 0x40, 0, 0, 0x8b, 0x0b, 0xff, 0x51, 4, 0xc3,
        ],
    );
    let vt = [a(), vtable, c()];
    let plan = crate::llvm::Indirect::new(&vt, &image, |_| true);
    assert_eq!(plan.targets(), [0x3000].into());

    // A comparator passed to a direct callee and called via a register.
    let push = region(0x2000, &[0x68, 0, 0x10, 0, 0, 0xe8, 0xf6, 0x0f, 0, 0, 0xc3]);
    let callback = region(0x3000, &[0xff, 0xd3, 0xc3]);
    let rs = [a(), push, callback];
    let plan = crate::llvm::Indirect::new(&rs, &[], |_| true);
    assert_eq!(plan.targets(), [0x1000].into());
}

#[test]
fn method_initializer_hints() {
    let hints = |code: &[u8], image: &[u8]| {
        let rs = [a(), region(0x2000, code), c()];
        crate::llvm::Indirect::new(&rs, image, |_| true).targets()
    };
    // mov [eax],0x4000 / mov edx,[ebp] / call [edx+4] / ret
    let table = [0xc7, 0, 0, 0x40, 0, 0, 0x8b, 0x55, 0, 0xff, 0x52, 4, 0xc3];
    let mut image = vec![0; 0x4004];
    image[0x4000..].copy_from_slice(&0x3000u32.to_le_bytes());
    image.extend_from_slice(&0x1000u32.to_le_bytes());
    assert_eq!(hints(&table, &image), [0x1000].into());
    assert!(hints(&table, &image[..0x4007]).is_empty());
    // A base near UINT_MAX cannot wrap around to an unrelated slot.
    let mut wrap = table;
    wrap[2..6].copy_from_slice(&0xffff_fffcu32.to_le_bytes());
    assert!(hints(&wrap, &0x1000u32.to_le_bytes()).is_empty());

    // mov [esi+8],0x1000 / mov [esi+4],0x3000 / call [eax+8] / ret
    let slots = [
        0xc7, 0x46, 8, 0, 0x10, 0, 0, 0xc7, 0x46, 4, 0, 0x30, 0, 0, 0xff, 0x50, 8, 0xc3,
    ];
    assert_eq!(hints(&slots, &[]), [0x1000].into());
}

#[test]
fn profiled_ir_dispatch() {
    let entries = [
        a(),
        b(),
        c(),
        region(0x4000, &[0x90, 0xff, 0x51, 4, 0xc3]), // nop / call [ecx+4] / ret
        region(0x5000, &[0xff, 0xd0, 0xc3]),          // call eax / ret
        region(0x6000, &[0xff, 0xd3, 0xc3]),          // call ebx / ret
    ];
    let mut plan = crate::llvm::Indirect::new(&entries, &[], |_| true);
    let hints = [
        (0x2000, vec![0x3000]), // direct
        (0x4001, vec![0x3000, 0x1000]),
        (0x5000, vec![0x3000, 0x1000]),
        (0x6000, vec![0x1001]), // unavailable
    ]
    .into();
    let shims = plan.bind_profile(&entries, &hints, |a| matches!(a, 0x1000 | 0x3000));
    assert_eq!(shims.len(), 1);
    assert_eq!(shims[&vec![0x3000, 0x1000]], "tcig_3000_1000");
    let ordinary: std::collections::HashMap<_, _> = modules(
        &entries,
        &resolve,
        crate::llvm::Indirect::new(&entries, &[], |_| true),
    )
    .collect();
    for (name, ll) in modules(&entries, &resolve, plan) {
        if name == "t_4000.ll" || name == "t_5000.ll" {
            assert!(ll.contains("call i32 @tcig_3000_1000(ptr %st, i32"));
            assert!(!ll.contains("call i32 @tcir_dispatch("));
            assert!(ordinary[&name].contains("call i32 @tcir_dispatch("));
        } else {
            assert_eq!(ordinary[&name], ll);
        }
    }
}

#[test]
fn stack_callback_hints() {
    // Pass a function pointer through two wrappers. The first gets it
    // from ESP, the second from EBP. The last call reads a frame slot.
    let push = region(0x2000, &[0x68, 0, 0x10, 0, 0, 0xe8, 0xf6, 0x0f, 0, 0, 0xc3]);
    let first = region(0x3000, &[0xff, 0x74, 0x24, 4, 0xe8, 0xf7, 0x0f, 0, 0, 0xc3]);
    let second = region(0x4000, &[0xff, 0x75, 8, 0xe8, 0xf8, 0x0f, 0, 0, 0xc3]);
    let callback = region(0x5000, &[0xff, 0x55, 8, 0xc3]);
    let body = |rs: &[ir::Region]| {
        let plan = crate::llvm::Indirect::new(rs, &[], |_| true);
        modules(rs, &resolve, plan)
            .find(|(name, _)| name == "t_5000.ll")
            .unwrap()
            .1
    };
    let mut entries = [a(), push, first, second, callback];
    let expected = body(&entries);
    let mut plan = crate::llvm::Indirect::new(&entries, &[], |_| true);
    assert!(
        plan.bind_profile(&entries, &[(0x5000, vec![0x1000])].into(), |_| true)
            .is_empty()
    );
    assert!(expected.contains("call i32 @tcic_1000("));
    assert!(expected.contains("call i32 @tcir_dispatch("));
    entries.reverse();
    assert_eq!(expected, body(&entries));
    // Two different callers can pass different comparators to the
    // same sorting wrapper. Keep both hints through the second wrapper.
    let mut pair = entries.to_vec();
    pair.push(region(0x6000, &[0xc3]));
    pair.push(region(
        0x7000,
        &[0x68, 0, 0x60, 0, 0, 0xe8, 0xf6, 0xbf, 0xff, 0xff, 0xc3],
    ));
    let both = body(&pair);
    assert!(both.contains("call i32 @tcic_1000("));
    assert!(both.contains("call i32 @tcic_6000("));
    pair.reverse();
    assert_eq!(both, body(&pair));
    // A load through EAX gives no stack forwarding hint.
    entries[1] = region(0x4000, &[0xff, 0x70, 8, 0xe8, 0xf8, 0x0f, 0, 0, 0xc3]);
    assert!(!body(&entries).contains("@tcic_"));
    // A direct callee may also call through a displaced ESP without forwarding.
    entries[2] = region(0x3000, &[0xff, 0x94, 0x24, 0x20, 1, 0, 0, 0xc3]);
    let plan = crate::llvm::Indirect::new(&entries, &[], |_| true);
    assert_eq!(plan.targets(), [0x1000].into());
}

#[test]
fn retain_the_dot_seed_only_in_marked_modules() {
    let flag = "-rotation-max-header-size=0";
    let ordinary = b"br label %b2, !llvm.loop !16";
    let ir = b"br label %b2, !llvm.loop !16, !tc.nested.dot !{}";
    for mut base in [cfg(), cfg().native_sse()] {
        for thin in [false, true] {
            if thin {
                base.enable_thinlto();
            }
            assert!(base.for_module(ordinary, false).is_none());
            let tuned = base.for_module(ir, false).unwrap();
            assert!(tuned.opt_args.iter().any(|a| a == flag));
            assert_eq!(base.llc_args, tuned.llc_args);
            assert_ne!(object_key(&base.key(), ir), object_key(&tuned.key(), ir));
            let both = [
                ir.as_slice(),
                b"\nbr i1 %s, label %b2_scoped, label %b2_ordered",
            ]
            .concat();
            let scoped = base.for_module(&both, false).unwrap();
            assert!(scoped.opt_args.iter().any(|a| a == flag));
            assert!(
                scoped
                    .opt_args
                    .iter()
                    .any(|a| a == "-enable-nontrivial-unswitch")
            );
            assert_ne!(scoped.key(), tuned.key());
        }
    }
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(ir, false).is_none());
    }
}

#[test]
fn serial_quotient_tuning_is_scoped_and_keyed() {
    let term = |i: usize| {
        format!(
            "  %q{i} = fdiv double %x, %y\n  %a{} = fsub double %a{i}, %q{i}\n",
            i + 1
        )
    };
    let short = (0..7).map(term).collect::<String>();
    let split = format!("{short}b2:\n{}", term(7));
    let chain = format!("{short}{}", term(7));
    let independent = chain.replace("%a4, ", "%x, ");
    let reversed = chain.replace("%a4, %q4", "%q4, %a4");
    for thin in [false, true] {
        let mut base = cfg();
        if thin {
            base.enable_thinlto();
        }
        for other in [&short, &split, &independent, &reversed] {
            assert!(base.for_module(other.as_bytes(), false).is_none());
        }
        let ir = chain.as_bytes();
        let tuned = base.for_module(ir, false).unwrap();
        assert_eq!(tuned.opt_args.last().unwrap(), "-slp-min-tree-size=8");
        assert_eq!(tuned.llc_args, base.llc_args);
        assert_ne!(object_key(&base.key(), ir), object_key(&tuned.key(), ir));
        assert!(base.native_sse().for_module(ir, false).is_none());

        let mut packed = base.clone();
        packed.tune_cpu("-Ctarget-cpu=raptorlake");
        assert_eq!(packed.key(), base.key());
        assert!(packed.for_module(short.as_bytes(), false).is_none());
        assert!(packed.native_sse().for_module(ir, false).is_none());
        let packed = packed.for_module(ir, false).unwrap();
        assert_eq!(
            packed.opt_args.last().unwrap(),
            "-slp-recursion-max-depth=32"
        );
        assert_eq!(packed.llc_args, tuned.llc_args);
        assert_ne!(object_key(&packed.key(), ir), object_key(&tuned.key(), ir));

        base.version += "  Host CPU: raptorlake\n";
        for (flags, expected) in [
            ("", false),
            ("-C\x1ftarget-cpu=native", true),
            ("--codegen=target-cpu=raptorlake", true),
            (
                "--codegen\x1ftarget-cpu=native\x1f-Ctarget-cpu=x86-64-v3",
                false,
            ),
            ("-Clink-arg=target-cpu=raptorlake", false),
        ] {
            base.tune_cpu(flags);
            let choice = base.for_module(ir, false).unwrap();
            assert_eq!(choice.opt_args == packed.opt_args, expected, "{flags}");
        }
        base.version = "  Host CPU: skylake\n".to_string();
        base.tune_cpu("-Ctarget-cpu=native");
        assert_eq!(base.for_module(ir, false).unwrap().opt_args, tuned.opt_args);
    }
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(chain.as_bytes(), false).is_none());
    }
}

#[test]
fn late_gvn_only_for_counted_streams() {
    let ir = b"  %b1_streamoffset = phi i64 [ 0, %entry ], [ %next, %step ]\n";
    for thin in [false, true] {
        let mut base = cfg();
        if thin {
            base.enable_thinlto();
        }
        let tuned = base.for_module(ir, false).unwrap();
        assert!(tuned.opt_args[0].ends_with(",gvn)"));
        assert_eq!(tuned.llc_args, base.llc_args);
        assert_ne!(object_key(&base.key(), ir), object_key(&tuned.key(), ir));
        assert!(base.for_module(b"%b1_offset = phi i64 ", false).is_none());
    }
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        let base = Config::for_target(target, "", String::new());
        assert!(base.for_module(ir, false).is_none());
    }
}

#[test]
fn late_strength_reduction_is_scoped_and_keyed() {
    let product = "  %z = mul i32 %x, %y\n";
    let sparse = product.repeat(15);
    let split = format!("{sparse}b2:\n{product}");
    let constant = format!("{sparse}  %z = mul i32 %x, 7\n");
    let dense = product.repeat(16);
    for mut base in [cfg(), cfg().native_sse()] {
        for thin in [false, true] {
            if thin {
                base.enable_thinlto();
            }
            for text in [&sparse, &split, &constant] {
                assert!(base.for_module(text.as_bytes(), false).is_none());
            }
            let tuned = base.for_module(dense.as_bytes(), false).unwrap();
            assert!(tuned.opt_args[0].ends_with(",slsr)"));
            assert_eq!(tuned.opt_args[1..], base.opt_args[1..]);
            assert_eq!(tuned.llc_args, base.llc_args);
            assert_ne!(
                object_key(&base.key(), dense.as_bytes()),
                object_key(&tuned.key(), dense.as_bytes())
            );
            let scoped = format!("{dense}br i1 %serial, label %b2_scoped, label %b2_ordered");
            let both = base.for_module(scoped.as_bytes(), false).unwrap();
            assert_eq!(both.opt_args[0], tuned.opt_args[0]);
            assert!(
                both.opt_args
                    .iter()
                    .any(|a| a == "-enable-nontrivial-unswitch")
            );
        }
    }
    for target in ["aarch64-apple-darwin", "wasm32-unknown-unknown"] {
        let other = Config::for_target(target, "", String::new());
        assert!(other.for_module(dense.as_bytes(), false).is_none());
    }
}

#[test]
fn foreign_profile_guards_filter_stale_and_mixed_predictions() {
    let module = |stem: &str, base, smc| crate::layout::LayoutModule {
        file: format!("{stem}.dll"),
        win_path: format!("C:\\{stem}.dll"),
        stem: stem.into(),
        base,
        size: 0x1000,
        exports: Default::default(),
        ordinals: Default::default(),
        imports: Vec::new(),
        smc,
    };
    let layout = crate::layout::Layout {
        modules: vec![
            module("app", 0x1000, false),
            module("plugin", 0x4000, false),
            module("mutable", 0x6000, true),
        ],
        bits: 32,
        builtins: Default::default(),
        layer: Default::default(),
    };
    let hints: std::collections::HashMap<_, _> = [
        (0x4001, vec![0x1000]),
        (0x4100, vec![0x1000]),
        (0x4200, vec![0x1001]),         // interior
        (0x4300, vec![0x1200]),         // cold
        (0x4400, vec![0x1800]),         // stale
        (0x4500, vec![0x5000]),         // no module
        (0x4600, vec![0x6000]),         // mutable code
        (0x4700, vec![0x1000, 0x1200]), // mixed predictions
        (0x4800, vec![0x1000]),         // direct CALL
        (0x6000, vec![0x1400]),         // mutable caller
        (0x9200, vec![0x1400]),         // no caller
    ]
    .into();
    let part = super::func::Partition {
        jump_targets: Default::default(),
        funcs: vec![super::func::Func {
            entry: 0x1000,
            blocks: [0x1000, 0x1002].into(),
        }],
        owner: [
            (0x1000, 0x1000),
            (0x1001, 0x1000),
            (0x1200, 0x1200),
            (0x1400, 0x1400),
        ]
        .into(),
        emitted_blocks: 0,
        split: Default::default(),
    };
    let d = std::env::temp_dir().join(format!("tc-ir-foreign-profile-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let (mut state, _) = super::tests_tcdos::instrs32(&[]);
    state.layout = Some((layout, 0));
    {
        let mut cg = super::CodeGen::new(&state, false, false, false);
        cg.call_guards = hints.clone();
        cg.cold.insert(0x1200);
        cg.finish_ir(d.to_str().unwrap(), &Default::default(), &part)
            .unwrap();
        assert!(!cg.buf.contains("tcipa_"));
        let mut ir = super::tcir::Ir::default();
        ir.regions
            .push(region(0x1000, &[0xff, 0xd0, 0x83, 0xc0, 1, 0xc3]));
        cg.finish_ir(d.to_str().unwrap(), &ir, &part).unwrap();
        assert_eq!(cg.buf.matches("fn tcipa_").count(), 1);
        assert!(cg.buf.contains("fn tcipa_1000("));
        assert!(
            cg.buf.contains(
                "target == 0x1000 && runtime::tcir::cached_leaf(st, 0x1000, f_1000) != 0"
            )
        );
        assert!(
            cg.buf.contains(
                "runtime::tcir::enter_profiled_dispatch(st, mem, target, next, tgp_1000)"
            )
        );
        assert!(cg.buf.contains("runtime::tcir::tcir_dispatch(st, target)"));
    }
    state.layout.as_mut().unwrap().1 = 1;
    let part = super::func::Partition {
        owner: Default::default(),
        ..part
    };
    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.call_guards = hints;
    let mut ir = super::tcir::Ir::default();
    ir.regions.push(region(0x4000, &[0x90, 0xff, 0xd0, 0xc3]));
    for i in 1..8 {
        ir.regions
            .push(region(0x4000 + 0x100 * i, &[0xff, 0xd0, 0xc3]));
    }
    ir.regions
        .push(region(0x4800, &[0xe8, 0xfb, 0xf7, 0xff, 0xff, 0xc3]));
    cg.finish_ir(d.to_str().unwrap(), &ir, &part).unwrap();
    for (i, pc) in [0x1000, 0x1000, 0x1001, 0x1200, 0x1800, 0, 0, 0, 0]
        .into_iter()
        .enumerate()
    {
        let caller = 0x4000 + 0x100 * i;
        let text = std::fs::read_to_string(d.join(format!("ir/t_{caller:x}.ll"))).unwrap();
        if pc == 0 {
            assert!(!text.contains("tcipa_"), "{caller:x}");
        } else {
            assert!(text.contains(&format!("call i32 @tcipa_{pc:x}(ptr %st, ptr %mem, i32 ")));
            assert!(text.contains(&format!("define weak i32 @tcipa_{pc:x}(")));
            assert!(text.contains("tail call i32 @tcir_dispatch(ptr %st, i32 %pc)"));
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
}
